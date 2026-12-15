#!/usr/bin/env python3
"""Fix artist metadata tags across an existing artist library folder.

Uses the same primary + featured artist rules as sonic-core and get-catalog:
  1. Local state.json + ytm-index.json (YTM primary + featured credits)
  2. Local yt-info disk cache (filtered via sonic-core's performer rules)
  3. Optional YTM index / member lookup ONLY when cheaper than re-downloading
  4. Safe local cleanup of unambiguous noise (legal initials, role prefixes,
     placeholders, inverted aliases, ampersand normalization, title features)

Per-track yt-dlp network lookups are never performed because they cost nearly
as much as re-downloading. Any optional lookup whose estimated cost meets or
exceeds the estimated re-download cost is automatically avoided.

Examples:
  fix_artist_tags.py "/path/to/Music/Buju Banton" --dry-run
  fix_artist_tags.py "/path/to/Music/Buju Banton"
  fix_artist_tags.py "/path/to/Music/Buju Banton" --offline --strict
"""
import argparse
import concurrent.futures
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ytm_config
import ytm_index

EXTS = {'.opus', '.flac', '.mp3', '.m4a', '.ogg', '.wav', '.webm', '.mkv'}
FFPROBE = 'ffprobe'

REDOWNLOAD_SECS_PER_TRACK = 12.0
RETAG_SECS_PER_FILE = 0.15
YTM_BUILD_BASE_SECS = 8.0
YTM_ALBUM_BROWSE_SECS = 0.5
YT_INFO_SCAN_SECS_PER_FILE = 0.0012

FEAT_RE = re.compile(
    r'[\(\[]\s*(?:feat|ft|featuring|with)\.?\s+([^\)\]]+)[\)\]]|'
    r'\b(?:feat|ft|featuring)\.?\s+(.+)$',
    re.IGNORECASE,
)
FEAT_SPLIT_RE = re.compile(r'\s*(?:,|&|\+|\band\b|\bx\b)\s*', re.IGNORECASE)
LEGAL_CREDIT_RE = re.compile(
    r"^\s*(?:[A-Za-z]\.\s+)+[A-Za-z][A-Za-z'’\-]*(?:\s+[A-Za-z][A-Za-z'’\-]*)*\s*$"
)
ROLE_LEAD_RE = re.compile(
    r'^\s*(?:producer|prod\.?|writer|written\s+by|composer|lyricist|songwriter|'
    r'mixer|mixed\s+by|engineer|mastering|remixer|arranger|arr\.?|programming|'
    r'host|narrator|dj|feat\.?|featuring|ft\.?)(?:\b|:)',
    re.IGNORECASE,
)
ROLE_TAIL_RE = re.compile(
    r'\b(?:producer|writer|composer|lyricist|songwriter|mixer|engineer|'
    r'remixer|arranger|programming|mastering|director|coordinator)\s*$',
    re.IGNORECASE,
)
CREDIT_VALUE_SPLIT_RE = re.compile(r'\s*(?:,|/|;)\s*')
EXPLICIT_PERFORMER_LABELS = {
    'main artist',
    'primary artist',
    'featured artist',
    'featured performance',
    'featured vocals',
    'artist',
}
NON_PERFORMER_KEYWORDS = (
    'producer', 'production', 'additionalproducer', 'writer', 'written',
    'composer', 'composed', 'lyricist', 'songwriter', 'author', 'adapter',
    'arranger', 'arranged', 'hornarranger', 'stringarranger', 'recordingarranger',
    'mixer', 'mixed', 'mixing', 're-mixer', 'remixer', 'mastering', 'mastered',
    'masterer', 'engineer', 'programmer', 'programming', 'drumprogrammer',
    'studio personnel', 'a&r', 'a& r', 'aandr', 'a and r', 'aand radministrator',
    'artwork', 'publisher', 'legal', 'manager', 'marketing', 'contractor',
    'orchestracontractor', 'translator', 'musician', 'instrumentation',
    'instruments', 'background vocal', 'backing vocal', 'additionalvocalist',
    'bassvocalist', 'rapvocalist', 'chorus', 'conductor', 'stringsconductor',
    'director', 'coordinator', 'technician', 'editor', 'beats', 'dj', 'host',
    'narrator', 'vocals', 'vocalist', 'drums', 'bass', 'guitar', 'keyboards',
    'piano', 'organ', 'percussion', 'strings', 'horn', 'trumpet', 'saxophone',
    'violin', 'cello', 'flute', 'harmonica', 'harp', 'synthesizer',
    'cinematography', 'color grading', 'styling', 'vfx',
)


def slug(s):
    lower = (s or '').casefold()
    ascii_slug = re.sub(r'[^a-z0-9]+', '-', lower).strip('-')
    if ascii_slug:
        return ascii_slug
    trimmed = lower.strip()
    if not trimmed:
        return 'unknown'
    h = 0xcbf29ce484222325
    for b in trimmed.encode('utf-8'):
        h = ((h ^ b) * 0x100000001b3) & 0xffffffffffffffff
    return f'artist-{h:016x}'


def norm(s):
    return ytm_index.normkey(s)


def album_key(title, artist=''):
    plain = re.sub(r'^\s*(?:19|20)\d{2}\s*[-–_:]\s*', '', title or '')
    key = norm(plain)
    if artist:
        key = re.sub(r'\b' + re.escape(norm(artist)).replace(r'\ ', r'\s+') + r'\b',
                     ' ', key)
    return ' '.join(key.split())


def is_placeholder_credit(name):
    return (name or '').strip().casefold() in ytm_index._PLACEHOLDER_ARTISTS


def push_unique_credit(out, name):
    clean = str(name or '').strip()
    if clean and not any(v.casefold() == clean.casefold() for v in out):
        out.append(clean)


def featured_from_title(title):
    m = FEAT_RE.search(title or '')
    if not m:
        return []
    raw = m.group(1) or m.group(2) or ''
    return [
        s.strip(' .)]').strip()
        for s in FEAT_SPLIT_RE.split(raw)
        if s.strip(' .)]').strip()
    ]


def artist_from_uploader(uploader):
    name = (uploader or '').strip()
    if not name:
        return None
    low = name.casefold()
    if low in ('release - topic', 'various artists - topic'):
        return None
    if low.endswith(' - topic'):
        base = name[:-len(' - topic')].rstrip()
        return base or None
    return name


def is_topic_channel(uploader):
    return (uploader or '').strip().casefold().endswith(' - topic')


def _normalize_role_label(label):
    return ' '.join((label or '').split()).casefold()


def _is_non_performer_role_label(label):
    if label in EXPLICIT_PERFORMER_LABELS or label in ('associated performer', 'released on'):
        return False
    return any(kw in label for kw in NON_PERFORMER_KEYWORDS)


def _initials_match_credit(short, full):
    if not LEGAL_CREDIT_RE.match(short):
        return False
    short = short.strip()
    initial = short[0].casefold()
    surname = short.split()[-1].rstrip('.').casefold()
    full = full.strip().casefold()
    return len(surname) > 1 and full.startswith(initial) and full.endswith(surname)


def _is_inverted_or_alias(name, primary_candidates):
    trimmed = (name or '').strip()
    if ',' in trimmed and any(c.isalpha() for c in trimmed) and trimmed == trimmed.upper():
        return True
    if ',' in trimmed:
        last, first = trimmed.split(',', 1)
        reordered = f'{first.strip()} {last.strip()}'.strip()
        if any(p.casefold() == reordered.casefold() for p in primary_candidates):
            return True
    return False


def is_non_performer_credit(name, role_names, primary_candidates):
    trimmed = (name or '').strip()
    if not trimmed or is_placeholder_credit(trimmed):
        return True
    if ROLE_LEAD_RE.match(trimmed) or ROLE_TAIL_RE.search(trimmed):
        return True
    if LEGAL_CREDIT_RE.match(trimmed):
        return True
    if _is_inverted_or_alias(trimmed, primary_candidates):
        return True
    low = trimmed.casefold()
    return any(r.casefold() == low or _initials_match_credit(trimmed, r) for r in role_names)


def description_credits(description):
    """Return (role_names, explicit_performers) parsed from a YouTube description."""
    role_names, performers = [], []
    for line in (description or '').splitlines():
        if ':' not in line:
            continue
        raw_label, raw_value = line.strip().split(':', 1)
        label = _normalize_role_label(raw_label)
        value = raw_value.strip()
        if not value:
            continue
        if label in EXPLICIT_PERFORMER_LABELS:
            for part in CREDIT_VALUE_SPLIT_RE.split(value):
                part = part.strip()
                if part and not is_placeholder_credit(part):
                    push_unique_credit(performers, part)
        elif label == 'associated performer':
            m = FEAT_RE.search(value)
            if m:
                lead = value[:m.start()].strip()
                if lead and not is_placeholder_credit(lead):
                    push_unique_credit(performers, lead)
                for feat in featured_from_title(value):
                    if not is_placeholder_credit(feat):
                        push_unique_credit(performers, feat)
        elif _is_non_performer_role_label(label):
            push_unique_credit(role_names, value)
            for part in CREDIT_VALUE_SPLIT_RE.split(value):
                part = part.strip()
                if part:
                    push_unique_credit(role_names, part)
    return role_names, performers


def performer_credits_from_info(info, hints=(), title=''):
    """Python mirror of sonic-core's performer_credits()."""
    raw = [str(s).strip() for s in (info.get('artists') or []) if str(s).strip()]
    if not raw:
        raw = [s.strip() for s in str(info.get('artist') or '').split(',') if s.strip()]

    role_names, explicit_performers = description_credits(info.get('description'))
    allowed = []
    for hint in hints or ():
        if not is_placeholder_credit(hint):
            push_unique_credit(allowed, hint)
    has_explicit = bool(explicit_performers)
    for name in explicit_performers:
        push_unique_credit(allowed, name)

    for raw_ch in (info.get('channel'), info.get('uploader')):
        name = artist_from_uploader(raw_ch)
        if not name or is_placeholder_credit(name):
            continue
        if (is_topic_channel(raw_ch) or not raw
                or any(r.casefold() == name.casefold() for r in raw)):
            push_unique_credit(allowed, name)

    for src in (title, info.get('track'), info.get('title')):
        for feat in featured_from_title(src):
            if not is_placeholder_credit(feat):
                push_unique_credit(allowed, feat)

    if not has_explicit:
        for name in raw:
            if (any(p.casefold() == name.casefold() for p in allowed)
                    or not is_non_performer_credit(name, role_names, allowed)):
                push_unique_credit(allowed, name)
                break

    kept = []
    for name in raw:
        if any(p.casefold() == name.casefold() for p in allowed):
            push_unique_credit(kept, name)
    for name in allowed:
        push_unique_credit(kept, name)
    return ', '.join(kept)


def credited_artists_for_track(artist_value, *titles):
    names = []
    for part in ytm_index._split_unlinked_artists(artist_value or ''):
        if not is_placeholder_credit(part):
            push_unique_credit(names, part)
    for title in titles:
        for feat in featured_from_title(title):
            if not is_placeholder_credit(feat):
                push_unique_credit(names, feat)
    return ', '.join(names)


PRODUCTION_ONLY_KEYWORDS = (
    'producer', 'production', 'additionalproducer', 'arranger', 'arranged',
    'hornarranger', 'stringarranger', 'recordingarranger', 'mixer', 'mixed',
    'mixing', 're-mixer', 'remixer', 'mastering', 'mastered', 'masterer',
    'engineer', 'programmer', 'programming', 'drumprogrammer',
    'studio personnel', 'a&r', 'a& r', 'aandr', 'a and r',
    'artwork', 'publisher', 'legal', 'manager', 'marketing', 'contractor',
    'director', 'coordinator', 'technician', 'editor', 'beats',
)


LABEL_SUFFIXES = (
    ' records', ' recordings', ' music', ' muzik', ' productions',
    ' production', ' entertainment', ' publishing', ' group',
    ' ltd', ' llc', ' inc',
)


def _strip_label_suffix(role):
    cur = (role or '').strip()
    while True:
        low = cur.casefold()
        hit = next((s for s in LABEL_SUFFIXES if low.endswith(s)), None)
        if not hit:
            return cur
        nxt = cur[:-len(hit)].strip()
        if not nxt:
            return cur
        cur = nxt


def _is_non_performer_with_labels(name, prod_roles, keep_set):
    if is_non_performer_credit(name, prod_roles, keep_set):
        return True
    low = (name or '').strip().casefold()
    return any(_strip_label_suffix(r).casefold() == low for r in prod_roles)


def filter_ytm_artists_with_info(artist_csv, info, protected=(), *titles):
    """Drop YTM-credited producers/engineers/aliases if `yt-info` confirms their role."""
    if not info:
        return artist_csv
    _all_roles, explicit_performers = description_credits(info.get('description'))
    prod_roles = []
    for line in (info.get('description') or '').splitlines():
        if ':' not in line:
            continue
        raw_label, raw_value = line.strip().split(':', 1)
        label = _normalize_role_label(raw_label)
        value = raw_value.strip()
        if (value and label not in EXPLICIT_PERFORMER_LABELS
                and label != 'associated performer'
                and any(kw in label for kw in PRODUCTION_ONLY_KEYWORDS)):
            push_unique_credit(prod_roles, value)
            for part in CREDIT_VALUE_SPLIT_RE.split(value):
                if part.strip():
                    push_unique_credit(prod_roles, part.strip())

    keep_set = [p for p in protected if p] + list(explicit_performers)
    for title in titles:
        keep_set.extend(featured_from_title(title))
    out = []
    for part in ytm_index._split_unlinked_artists(artist_csv or ''):
        if any(k.casefold() == part.casefold() for k in keep_set):
            push_unique_credit(out, part)
        elif not _is_non_performer_with_labels(part, prod_roles, keep_set):
            push_unique_credit(out, part)
    for title in titles:
        for feat in featured_from_title(title):
            if not is_placeholder_credit(feat):
                push_unique_credit(out, feat)
    return ', '.join(out) if out else artist_csv


def reconcile_without_info(current_artist, ytm_artist, primary_artist, *titles, strict=False):
    """Reconcile an artist tag with YTM index credits when `yt-info` is absent.

    Without `yt-info` descriptions, YTM's `flexColumns[1]` can list producers
    or labels (e.g. Droptop, Notnice, Rvssian, DJ MAC). Clean unambiguous
    noise from `current_artist` and preserve title `(feat. ...)` credits, but
    avoid injecting unverified YTM co-credits onto already-clean tags or
    stripping legitimate existing co-artists.
    """
    local_clean = clean_local_artist_tag(
        current_artist,
        title=titles[0] if titles else '',
        primary_artist=primary_artist,
        strict=strict,
        extra_titles=titles[1:],
    )
    if not local_clean:
        return credited_artists_for_track(ytm_artist, *titles)

    local_parts = [p.strip() for p in local_clean.split(',') if p.strip()]
    ytm_parts = [p.strip() for p in credited_artists_for_track(ytm_artist, *titles).split(',') if p.strip()]

    # Only prune `local_parts` using `ytm_parts` when `local_parts` looks
    # bloated (3+ artists) and `ytm_parts` is a non-empty strict subset (which
    # drops legal aliases stuffed into older tags like "Kevon Douglas").
    if len(local_parts) >= 3 and len(ytm_parts) < len(local_parts):
        ytm_keys = {y.casefold() for y in ytm_parts}
        pruned = [p for p in local_parts if p.casefold() in ytm_keys]
        if pruned:
            for t in titles:
                for feat in featured_from_title(t):
                    if not is_placeholder_credit(feat):
                        push_unique_credit(pruned, feat)
            return ', '.join(pruned)

    return local_clean


def clean_local_artist_tag(current_artist, title='', primary_artist='', strict=False, extra_titles=()):
    """Best-effort 0-network cleanup when neither YTM nor yt-info has a record."""
    all_titles = (title, *extra_titles)
    if strict and primary_artist:
        names = []
        push_unique_credit(names, primary_artist)
        for t in all_titles:
            for feat in featured_from_title(t):
                if not is_placeholder_credit(feat):
                    push_unique_credit(names, feat)
        return ', '.join(names)

    parts = ytm_index._split_unlinked_artists(current_artist or '')
    cleaned = []
    candidates = [primary_artist] if primary_artist else parts[:1]
    i = 0
    while i < len(parts):
        part = parts[i]
        nxt = parts[i + 1] if i + 1 < len(parts) else ''
        # Collapse comma-split inverted aliases ("CARLOS, DON") and role+name
        # pairs ("Arr: PALMER, ROBERT") before inspecting individual tokens.
        if nxt and ROLE_LEAD_RE.match(part) and nxt.isupper():
            i += 2
            continue
        if nxt and _is_inverted_or_alias(f'{part}, {nxt}', candidates):
            i += 2
            continue
        stripped = artist_from_uploader(part) or part
        if is_non_performer_credit(stripped, (), candidates):
            i += 1
            continue
        push_unique_credit(cleaned, stripped)
        i += 1
    for t in all_titles:
        for feat in featured_from_title(t):
            if not is_placeholder_credit(feat):
                push_unique_credit(cleaned, feat)
    return ', '.join(cleaned)


def audio_files(root):
    for base, dirs, names in os.walk(root):
        dirs[:] = sorted(d for d in dirs if not d.startswith('.'))
        for name in sorted(names):
            if Path(name).suffix.lower() in EXTS:
                yield Path(base) / name


def probe_file(path):
    try:
        p = subprocess.run(
            [FFPROBE, '-v', 'error', '-select_streams', 'a:0',
             '-show_entries', 'stream_tags=title,artist,album,date:format_tags=title,artist,album,date',
             '-of', 'json', str(path)],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, timeout=30)
        data = json.loads(p.stdout or '{}')
    except Exception as exc:
        return path, None, f'probe failed: {exc}'

    tags = {}
    for stream in data.get('streams') or []:
        for k, v in (stream.get('tags') or {}).items():
            kl = str(k).casefold()
            if v and kl not in tags:
                tags[kl] = str(v)
    fmt = data.get('format') or {}
    for k, v in (fmt.get('tags') or {}).items():
        kl = str(k).casefold()
        if v and kl not in tags:
            tags[kl] = str(v)
    return path, tags, None


def info_cache_dirs():
    dirs = []
    env_dir = os.environ.get('SONIC_INFO_CACHE_DIR', '').strip()
    if env_dir:
        dirs.append(Path(env_dir).expanduser())
    xdg_cache = Path(os.environ.get('XDG_CACHE_HOME') or (Path.home() / '.cache'))
    dirs.extend([
        xdg_cache / 'sonicripper' / 'yt-info',
        xdg_cache / 'Sonic Ripper' / 'yt-info',
        Path.home() / 'Library' / 'Caches' / 'Sonic Ripper' / 'yt-info',
    ])
    out, seen = [], set()
    for d in dirs:
        key = str(d)
        if key not in seen and d.is_dir():
            seen.add(key)
            out.append(d)
    return out


def load_state_and_index(artist_dir, state_dir, artist_name):
    state, index, index_path = {}, None, None
    resolved_dir = str(Path(artist_dir).resolve())
    candidates = []
    if artist_name:
        candidates.append(slug(artist_name))
    dir_slug = slug(Path(artist_dir).name)
    if dir_slug and dir_slug not in candidates:
        candidates.append(dir_slug)

    for s in candidates:
        sp = Path(state_dir) / f'{s}.json'
        ip = Path(state_dir) / f'{s}-ytm-index.json'
        if sp.is_file() and not state:
            try:
                state = json.loads(sp.read_text(encoding='utf-8'))
            except (OSError, ValueError):
                state = {}
        if ip.is_file() and index is None:
            index = ytm_index.read(ip)
            if index is not None:
                index_path = ip

    if not state and Path(state_dir).is_dir():
        for p in sorted(Path(state_dir).glob('*.json')):
            if p.name.endswith('-ytm-index.json'):
                continue
            try:
                cand = json.loads(p.read_text(encoding='utf-8'))
            except (OSError, ValueError):
                continue
            root = cand.get('root')
            if root and str(Path(root).expanduser().resolve()) == resolved_dir:
                state = cand
                ip = p.with_name(f'{p.stem}-ytm-index.json')
                if ip.is_file() and index is None:
                    index = ytm_index.read(ip)
                    if index is not None:
                        index_path = ip
                break
    return state, index, index_path


def _title_from_filename(path):
    stem = path.stem
    stem = re.sub(r'^\d+\s*[-–.]\s*', '', stem)
    if ' - ' in stem:
        stem = stem.split(' - ', 1)[1]
    stem = re.sub(r'\s*\((?:Explicit|Clean)\)\s*$', '', stem, flags=re.I)
    return stem.strip()


def _release_key_for_file(path, artist_dir, tags, state, index, artist_name):
    rel = path.relative_to(artist_dir)
    if len(rel.parts) < 2:
        return None
    parent_parts = rel.parts[:-1]
    if parent_parts[0].upper() == 'SINGLES':
        return None
    rel_folder = '/'.join(parent_parts)
    for title, rec in (state.get('albums') or {}).items():
        if rec.get('folder') == rel_folder:
            return rec.get('release_key') or ytm_index.normkey(title, artist_name)
    album_name = tags.get('album') or parent_parts[-1]
    want_key = album_key(album_name, artist_name)
    albums = (index or {}).get('albums') or {}
    if want_key in albums:
        return want_key
    for k, entry in albums.items():
        if album_key(entry.get('title') or k, artist_name) == want_key:
            return k
    return None


_VERSION_TAG_RE = re.compile(
    r'\b(?:remix|vip|mix|instrumental|acoustic|live|karaoke|dub|riddim|version)\b',
    re.IGNORECASE,
)


def _exact_title_key(title):
    s = (title or '').casefold().replace('&', ' and ').replace("'", '').replace('’', '')
    return ' '.join(re.sub(r'[^a-z0-9]+', ' ', s).split())


def _version_signature(title):
    return tuple(sorted({m.group(0).casefold() for m in _VERSION_TAG_RE.finditer(title or '')}))


def _title_match_keys(title, artist_name):
    keys = [ytm_index.normkey(title, artist_name)]
    stripped = re.sub(r'\s+\b(?:feat|ft|featuring)\.?\s+.*$', '',
                      title or '', flags=re.IGNORECASE).strip()
    skey = ytm_index.normkey(stripped, artist_name)
    if skey and skey not in keys:
        keys.append(skey)
    return [k for k in keys if k]


def _build_video_lookup(index, artist_name):
    if not index:
        return None
    videos = index.get('videos') or {}
    by_exact = {}
    by_norm_ver = {}
    for vid, vrec in videos.items():
        title = vrec.get('title') or ''
        artist = vrec.get('artist') or ''
        entry = (vid, artist, title)
        ek = _exact_title_key(title)
        if ek and ek not in by_exact:
            by_exact[ek] = entry
        nk = ytm_index.normkey(title, artist_name)
        if nk:
            ver = _version_signature(title)
            k = (nk, ver)
            if k not in by_norm_ver:
                by_norm_ver[k] = entry
    return by_exact, by_norm_ver


def _lookup_video_id(path, artist_dir, tags, state, index, artist_name, video_lookup=None):
    title = tags.get('title') or _title_from_filename(path)
    exact_key = _exact_title_key(title)
    want_ver = _version_signature(title)
    tkeys = _title_match_keys(title, artist_name)
    rkey = _release_key_for_file(path, artist_dir, tags, state, index, artist_name)
    if rkey and index:
        members = (index.get('members') or {}).get(rkey, [])
        for row in members:
            if _exact_title_key(row.get('title')) == exact_key:
                return row.get('videoId'), row.get('artist') or '', row.get('title') or ''
        for tkey in tkeys:
            for row in members:
                if (ytm_index.normkey(row.get('title'), artist_name) == tkey
                        and _version_signature(row.get('title')) == want_ver):
                    return row.get('videoId'), row.get('artist') or '', row.get('title') or ''
    if index:
        videos = index.get('videos') or {}
        if video_lookup is None:
            video_lookup = _build_video_lookup(index, artist_name)
        by_exact, by_norm_ver = video_lookup
        if exact_key in by_exact:
            return by_exact[exact_key]
        for tkey in tkeys:
            hit = by_norm_ver.get((tkey, want_ver))
            if hit is not None:
                return hit
        for tkey in tkeys:
            hit = (index.get('tracks') or {}).get(tkey)
            if hit and _version_signature(hit.get('title')) == want_ver:
                vid = hit.get('videoId')
                vrec = videos.get(vid or '') or {}
                return (
                    vid,
                    vrec.get('artist') or hit.get('artist') or '',
                    vrec.get('title') or hit.get('title') or '',
                )
    for tkey in tkeys:
        for stitle, rec in (state.get('singles') or {}).items():
            if (ytm_index.normkey(stitle, artist_name) == tkey
                    and _version_signature(stitle) == want_ver):
                vid = (rec.get('meta') or {}).get('video_id')
                if not vid:
                    m = re.search(r'[?&]v=([A-Za-z0-9_-]+)', rec.get('url') or '')
                    vid = m.group(1) if m else None
                if vid:
                    vrec = (index or {}).get('videos', {}).get(vid) or {}
                    return vid, vrec.get('artist') or '', vrec.get('title') or stitle
    return None, '', ''


def _build_vid_cache_map(cache_dirs):
    vid_map = {}
    for d in cache_dirs:
        try:
            with os.scandir(d) as it:
                for ent in it:
                    if ent.name.endswith('.json') and '-' in ent.name:
                        vid = ent.name.rsplit('-', 1)[0]
                        if vid and vid not in vid_map:
                            vid_map[vid] = Path(ent.path)
        except OSError:
            continue
    return vid_map


def _load_yt_info_by_vid(vid, cache_dirs, vid_map=None):
    if not vid:
        return None
    if vid_map is not None:
        p = vid_map.get(vid)
        if p is None:
            return None
        try:
            return json.loads(p.read_text(encoding='utf-8'))
        except (OSError, ValueError):
            return None
    for d in cache_dirs:
        for p in d.glob(f'{vid}-*.json'):
            try:
                return json.loads(p.read_text(encoding='utf-8'))
            except (OSError, ValueError):
                continue
    return None


def _build_yt_info_title_index(cache_dirs, artist_name):
    by_key = {}
    artist_key = norm(artist_name)
    for d in cache_dirs:
        try:
            entries = list(os.scandir(d))
        except OSError:
            continue
        for ent in entries:
            if not ent.name.endswith('.json'):
                continue
            try:
                info = json.loads(Path(ent.path).read_text(encoding='utf-8'))
            except (OSError, ValueError):
                continue
            title = info.get('track') or info.get('title') or ''
            tkey = norm(title)
            if not tkey:
                continue
            hay = ' '.join(
                [str(info.get('channel') or ''), str(info.get('uploader') or ''),
                 ' '.join(str(a) for a in (info.get('artists') or []))]
            )
            if artist_key and artist_key not in norm(hay):
                continue
            by_key.setdefault(tkey, info)
    return by_key


def _looks_suspicious_artist(current_artist, title, artist_name):
    cur = (current_artist or '').strip()
    if not cur:
        return True
    if ' & ' in cur or '- Topic' in cur:
        return True
    parts = [p.strip() for p in cur.split(',') if p.strip()]
    for part in parts:
        if is_non_performer_credit(part, (), [artist_name] if artist_name else ()):
            return True
    for feat in featured_from_title(title):
        if not any(p.casefold() == feat.casefold() for p in parts):
            return True
    if artist_name and len(parts) > 1:
        return True
    return False


def retag_one(cli_path, path, new_artist, config_dir=None):
    cmd = [str(cli_path)]
    if config_dir:
        cmd += ['--config-dir', str(config_dir)]
    cmd += ['--tag-file', str(path), f'--tag=artist={new_artist}']
    try:
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=(os.name != 'nt'),
            text=True,
        )
    except OSError as exc:
        return path, False, str(exc)
    try:
        stdout, stderr = proc.communicate(timeout=180)
    except subprocess.TimeoutExpired:
        if os.name != 'nt':
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except OSError:
                proc.kill()
        else:
            proc.kill()
        proc.communicate()
        return path, False, 'timeout after 180s'
    if proc.returncode != 0:
        err = (stderr or stdout or '').strip()[-200:]
        return path, False, err
    return path, True, None


def fix_artist_folder(
    artist_dir,
    *,
    artist_name=None,
    dry_run=False,
    offline=False,
    refresh_index=True,
    strict=False,
    force_ytm=False,
    workers=8,
    cli_path=None,
    state_dir=None,
    cache_dirs=None,
    cookies_file=None,
    config_dir=None,
    log=print,
):
    root = Path(artist_dir).expanduser().resolve()
    if not root.is_dir():
        raise SystemExit(f'not a directory: {root}')

    artist_name = artist_name or root.name
    state_dir = Path(state_dir) if state_dir else ytm_config.STATE_DIR
    cli_path = Path(cli_path) if cli_path else ytm_config.CLI
    cache_dirs = list(cache_dirs) if cache_dirs is not None else info_cache_dirs()
    cookies_file = Path(cookies_file) if cookies_file else ytm_config.COOKIES

    files = list(audio_files(root))
    if not files:
        log(f'no audio files found in {root}')
        return {'scanned': 0, 'updated': 0, 'unchanged': 0, 'failed': 0, 'jobs': []}

    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        probed = list(pool.map(probe_file, files))

    probe_errors = [(p, err) for p, tags, err in probed if err]
    records = [(p, tags) for p, tags, err in probed if tags is not None]

    state, index, index_path = load_state_and_index(root, state_dir, artist_name)
    display_artist = (index or {}).get('artistName') or artist_name
    pinned_channel = ytm_index.channel_browse_id((index or {}).get('channelBrowseId') or '')

    # Refresh the YTM index up front (cost-guarded against re-download cost)
    # so tagging never relies on stale cached data or missing album credits.
    disk_album_folders = {
        '/'.join(path.relative_to(root).parts[:-1])
        for path, _tags in records
        if len(path.relative_to(root).parts) >= 2
        and path.relative_to(root).parts[0].upper() != 'SINGLES'
    }
    if not offline and records:
        has_cookies = False
        try:
            ytm_index.require_authenticated_cookies(cookies_file)
            has_cookies = True
        except ytm_index.YtmError:
            has_cookies = False

        need_build = refresh_index or index is None
        est_ytm = ((YTM_BUILD_BASE_SECS if need_build else 0.0)
                   + len(disk_album_folders) * YTM_ALBUM_BROWSE_SECS)
        redownload_est = len(records) * REDOWNLOAD_SECS_PER_TRACK
        if has_cookies and (force_ytm or est_ytm < redownload_est):
            try:
                if need_build:
                    log(f'refreshing YTM index for {display_artist} '
                        f'(est ~{est_ytm:.1f}s < re-download ~{redownload_est:.0f}s)...')
                    index = ytm_index.build(
                        display_artist, note=log, channel=pinned_channel)
                    display_artist = index.get('artistName') or display_artist
                    if not index_path:
                        index_path = state_dir / f'{slug(display_artist)}-ytm-index.json'
                disk_keys = {
                    rkey for path, tags in records
                    if (rkey := _release_key_for_file(
                        path, root, tags, state, index, display_artist))
                    and rkey in ((index or {}).get('albums') or {})
                }
                if disk_keys:
                    ytm_index.refresh_release_members(index, sorted(disk_keys), note=log)
                if index_path and index is not None:
                    ytm_index.save(index_path, index)
            except Exception as exc:
                log(f'YTM index refresh skipped ({exc}); using local cache/rules')
        elif has_cookies and not force_ytm:
            log(f'avoiding YTM index refresh: est ~{est_ytm:.1f}s >= '
                f're-download ~{redownload_est:.0f}s for {len(records)} track(s)')

    unresolved_suspicious = []
    resolved = {}
    vid_map = _build_vid_cache_map(cache_dirs)
    video_lookup = _build_video_lookup(index, display_artist)

    for path, tags in records:
        title = tags.get('title') or _title_from_filename(path)
        current_artist = tags.get('artist', '')
        vid, ytm_artist, ytm_title = _lookup_video_id(
            path, root, tags, state, index, display_artist, video_lookup=video_lookup)
        info = _load_yt_info_by_vid(vid, cache_dirs, vid_map=vid_map) if vid else None
        if info:
            if ytm_artist:
                merged = credited_artists_for_track(ytm_artist, title, ytm_title)
                merged = filter_ytm_artists_with_info(
                    merged, info, [display_artist], title, ytm_title)
                resolved[path] = (merged, 'ytm+yt-info')
            else:
                resolved[path] = (
                    performer_credits_from_info(info, [display_artist], title),
                    'yt-info',
                )
            continue
        if ytm_artist:
            resolved[path] = (
                reconcile_without_info(
                    current_artist, ytm_artist, display_artist,
                    title, ytm_title, strict=strict),
                'ytm-index',
            )
            continue
        if _looks_suspicious_artist(current_artist, title, display_artist):
            unresolved_suspicious.append((path, tags, title, current_artist))

    # Cost-guarded yt-info directory scan if unresolved dirty tracks remain.
    title_info_map = {}
    if unresolved_suspicious and cache_dirs:
        cache_count = 0
        for d in cache_dirs:
            try:
                cache_count += sum(1 for e in os.scandir(d) if e.name.endswith('.json'))
            except OSError:
                pass
        est_scan = cache_count * YT_INFO_SCAN_SECS_PER_FILE
        redownload_est = len(unresolved_suspicious) * REDOWNLOAD_SECS_PER_TRACK
        if est_scan < redownload_est:
            title_info_map = _build_yt_info_title_index(cache_dirs, display_artist)
        else:
            log(f'avoiding full yt-info scan ({cache_count} files, '
                f'est ~{est_scan:.1f}s >= re-download ~{redownload_est:.0f}s)')

    for path, tags, title, current_artist in unresolved_suspicious:
        info = title_info_map.get(norm(title))
        if info:
            resolved[path] = (
                performer_credits_from_info(info, [display_artist], title),
                'yt-info',
            )
        else:
            resolved[path] = (
                clean_local_artist_tag(
                    current_artist, title=title,
                    primary_artist=display_artist, strict=strict),
                'local-strict' if strict else 'local-clean',
            )

    jobs = []
    unchanged = 0
    for path, tags in records:
        current_artist = tags.get('artist', '')
        title = tags.get('title') or _title_from_filename(path)
        if path in resolved:
            wanted, source = resolved[path]
        else:
            wanted = clean_local_artist_tag(
                current_artist, title=title,
                primary_artist=display_artist, strict=False)
            source = 'local-clean'
        if wanted and wanted.casefold() != current_artist.casefold():
            cur_set = {p.strip().casefold() for p in current_artist.split(',') if p.strip()}
            want_set = {p.strip().casefold() for p in wanted.split(',') if p.strip()}
            if cur_set == want_set and ' & ' not in current_artist:
                unchanged += 1
            else:
                jobs.append((path, current_artist, wanted, source))
        else:
            unchanged += 1

    est_retag = (len(jobs) / max(1, workers)) * RETAG_SECS_PER_FILE
    est_redownload = len(jobs) * REDOWNLOAD_SECS_PER_TRACK
    if jobs and est_retag >= est_redownload:
        log(f'avoiding retag: est ~{est_retag:.1f}s >= re-download ~{est_redownload:.0f}s')
        return {
            'scanned': len(records),
            'updated': 0,
            'unchanged': unchanged,
            'failed': len(probe_errors),
            'avoided': True,
            'jobs': jobs,
        }

    for path, err in probe_errors:
        log(f'  skip {path.name}: {err}')
    for path, cur, want, src in jobs:
        rel = path.relative_to(root)
        log(f'  [{src}] {rel}: {cur!r} -> {want!r}')

    if dry_run or not jobs:
        mode = 'dry-run: ' if dry_run else ''
        log(f'{mode}scanned {len(records)} file(s): {len(jobs)} to fix, '
            f'{unchanged} already clean')
        return {
            'scanned': len(records),
            'updated': 0,
            'unchanged': unchanged,
            'failed': len(probe_errors),
            'jobs': jobs,
        }

    updated = 0
    failed = len(probe_errors)
    t0 = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        futs = [
            pool.submit(retag_one, cli_path, path, want, config_dir)
            for path, _cur, want, _src in jobs
        ]
        for fut in concurrent.futures.as_completed(futs):
            path, ok, err = fut.result()
            if ok:
                updated += 1
            else:
                failed += 1
                log(f'  retag failed: {path.name}: {err}')

    elapsed = time.monotonic() - t0
    log(f'done in {elapsed:.1f}s: updated {updated}, unchanged {unchanged}, '
        f'failed {failed} (saved ~{est_redownload:.0f}s vs re-downloading)')
    return {
        'scanned': len(records),
        'updated': updated,
        'unchanged': unchanged,
        'failed': failed,
        'jobs': jobs,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('folder', help='Artist library folder to fix')
    ap.add_argument('--artist', help='Override artist name (default: folder name)')
    ap.add_argument('--dry-run', action='store_true',
                    help='Show planned artist tag changes without rewriting files')
    ap.add_argument('--offline', action='store_true',
                    help='Use local caches/rules only (no YouTube Music lookups)')
    ap.add_argument('--no-refresh-index', action='store_true',
                    help='Reuse cached ytm-index.json without refreshing from YTM')
    ap.add_argument('--strict', action='store_true',
                    help='For uncached multi-artist tags, keep only primary + title (feat. ...)')
    ap.add_argument('--force-ytm', action='store_true',
                    help='Run YTM index refresh even if the cost guard would skip it')
    ap.add_argument('--workers', type=int, default=8,
                    help='Parallel ffprobe/retag workers (default: 8)')
    ap.add_argument('--cli', default=str(ytm_config.CLI), help='Path to sonic-cli')
    ap.add_argument('--state-dir', default=str(ytm_config.STATE_DIR),
                    help='State/index directory')
    ap.add_argument('--cookies', default=str(ytm_config.COOKIES),
                    help='Netscape cookies file for YTM')
    ap.add_argument('--config-dir', help='sonic-cli config dir')
    args = ap.parse_args()

    fix_artist_folder(
        args.folder,
        artist_name=args.artist,
        dry_run=args.dry_run,
        offline=args.offline,
        refresh_index=not args.no_refresh_index,
        strict=args.strict,
        force_ytm=args.force_ytm,
        workers=args.workers,
        cli_path=args.cli,
        state_dir=args.state_dir,
        cookies_file=args.cookies,
        config_dir=args.config_dir,
    )


if __name__ == '__main__':
    main()
