use super::*;

pub(super) static PAREN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^)]*\)").unwrap());
pub(super) static PART_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\b(?:pt|part)\s*\d+\b").unwrap());
pub(super) static NON_ALNUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
static EXPLICIT_MARKER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)(?:[\(\[]\s*(?:explicit|dirty|uncensored|raw)(?:\s+(?:version|edit))?\s*[\)\]]|\s[-–—]\s*(?:explicit|dirty|uncensored)(?:\s+(?:version|edit))?\s*$)",
    )
    .unwrap()
});
static CLEAN_MARKER_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)(?:[\(\[]\s*(?:clean|edited|censored|radio\s+(?:edit|version))(?:\s+(?:version|edit))?\s*[\)\]]|\s[-–—]\s*(?:clean|edited|censored|radio\s+(?:edit|version))(?:\s+(?:version|edit))?\s*$)",
    )
    .unwrap()
});
static WS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").unwrap());
pub(super) static YEAR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b(?:19|20)\d{2}\b").unwrap());
pub(super) static YEAR_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*(?:19|20)\d{2}\s*[-–_:]\s*").unwrap());
pub(super) static UC_CHANNEL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"UC[A-Za-z0-9_-]{22}").unwrap());
pub(super) static PLAYS_TAIL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+\d[\d.,]*[KMB]?\s+plays.*$").unwrap());
pub(super) static NON_ARTIST_COL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:\d[\d.,]*[KMB]?\s+plays|\d+:\d{2}(?::\d{2})?|(?:19|20)\d{2}|song|video|album|ep|single)$",
    )
    .unwrap()
});
pub(super) static RUN_SEP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(?:[,&•\s]+|(?:and|feat\.?|ft\.?|featuring))$").unwrap());
pub(super) static ARTIST_SPLIT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\s*(?:,|\s&\s|\bfeat\.?\s+|\bft\.?\s+|\bfeaturing\s+)\s*").unwrap()
});
/// Structural patterns for band/group names that contain credit separators (`&`, `+`, `,`, `and`)
/// without hardcoding individual artists. Ambiguous two-name duos (e.g. `Pete & Bas` vs
/// `Drake & Future`) are distinguished via `KNOWN_BANDS`, populated automatically from linked
/// YouTube Music artist entities and cached artist indexes.
pub(super) static BAND_PATTERN_RES: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        // "<Leader> & The <Group>", "<Leader> + The <Group>", "<Leader> and The <Group>",
        // plus His/Her/Their/Its variants (e.g. "Bob Marley & The Wailers",
        // "Florence + The Machine", "Gladys Knight & The Pips", "Prince & The Revolution").
        r"(?i)[\p{L}\p{N}][\p{L}\p{N}.'’\-]*(?:\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*){0,2}\s*(?:&|\+|and)\s+(?:the|his|her|their|its)\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*(?:\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*){0,2}",
        // "<Name>, The <Epithet>" (e.g. "Tyler, The Creator").
        r"(?i)[\p{L}\p{N}][\p{L}\p{N}.'’\-]*(?:\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*){0,1},\s+the\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*(?:\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*){0,2}",
        // "<Leader> & <Name> Band/Orchestra/Quartet/..." (e.g. "Clinton Fearon & Boogie Brown Band").
        r"(?i)[\p{L}\p{N}][\p{L}\p{N}.'’\-]*(?:\s+[\p{L}\p{N}][\p{L}\p{N}.'’\-]*){0,2}\s*(?:&|and)\s+(?:[\p{L}\p{N}][\p{L}\p{N}.'’\-]*\s+){0,2}(?:band|orchestra|quartet|quintet|trio|ensemble|choir|singers|players|collective|all[- ]stars|experience|revue|combo|sextet|septet|octet)\b",
    ]
    .into_iter()
    .map(|p| Regex::new(p).unwrap())
    .collect()
});

/// Dynamically learned single-entity artist/band names containing separator characters.
/// Populated from authoritative sources (linked YTM `navigationEndpoint` runs and cached
/// `YtmIndex::artist_name` values) so unlinked strings like `"Drake & Pete & Bas"` split
/// into `["Drake", "Pete & Bas"]` while `"Drake & Future"` splits into `["Drake", "Future"]`.
pub(super) static KNOWN_BANDS: Lazy<std::sync::RwLock<Vec<(String, Regex)>>> =
    Lazy::new(|| std::sync::RwLock::new(Vec::new()));

pub(super) fn has_artist_separator(name: &str) -> bool {
    if name.contains('&') || name.contains(',') || name.contains('+') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains(" and ")
}

pub(super) fn build_band_regex(name: &str) -> Option<Regex> {
    let normalized = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }
    let mut pat = String::with_capacity(normalized.len() + 16);
    pat.push_str("(?i)");
    let mut chars = normalized.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '&' | '+' | ',' => {
                while pat.ends_with("\\s+") {
                    pat.truncate(pat.len() - 3);
                }
                pat.push_str("\\s*");
                let mut buf = [0u8; 4];
                pat.push_str(&regex::escape(ch.encode_utf8(&mut buf)));
                pat.push_str("\\s*");
                while matches!(chars.peek(), Some(' ')) {
                    chars.next();
                }
            }
            ' ' => {
                if !pat.ends_with("\\s+") && !pat.ends_with("\\s*") {
                    pat.push_str("\\s+");
                }
            }
            _ => {
                let mut buf = [0u8; 4];
                pat.push_str(&regex::escape(ch.encode_utf8(&mut buf)));
            }
        }
    }
    Regex::new(&pat).ok()
}

/// Register an authoritative single-entity artist or band name so `split_unlinked_artists`
/// preserves it when it appears inside unlinked collaboration strings.
pub fn register_known_band(name: &str) {
    let cleaned = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() || !has_artist_separator(&cleaned) || is_placeholder_credit(&cleaned) {
        return;
    }
    let key = cleaned.to_lowercase();
    if let Ok(read) = KNOWN_BANDS.read() {
        if read.iter().any(|(k, _)| k == &key) {
            return;
        }
    }
    let Some(re) = build_band_regex(&cleaned) else {
        return;
    };
    if let Ok(mut write) = KNOWN_BANDS.write() {
        if write.iter().any(|(k, _)| k == &key) {
            return;
        }
        write.push((key, re));
        // Longest first so compound names win over shorter substrings.
        write.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    }
}

pub(super) fn is_standalone_match(text: &str, start: usize, end: usize) -> bool {
    let before_ok = text[..start]
        .chars()
        .next_back()
        .map(|c| !c.is_alphanumeric())
        .unwrap_or(true);
    let after_ok = text[end..]
        .chars()
        .next()
        .map(|c| !c.is_alphanumeric())
        .unwrap_or(true);
    before_ok && after_ok
}

pub(super) fn hold_pattern_matches(
    work: String,
    pattern: &Regex,
    prefix: &str,
    held: &mut Vec<(String, String)>,
) -> String {
    if !pattern.is_match(&work) {
        return work;
    }
    let mut out = String::with_capacity(work.len());
    let mut last = 0;
    for m in pattern.find_iter(&work) {
        if !is_standalone_match(&work, m.start(), m.end()) {
            continue;
        }
        out.push_str(&work[last..m.start()]);
        let token = format!("<<{prefix}_{}>>", held.len());
        let clean = m.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
        held.push((token.clone(), clean));
        out.push_str(&token);
        last = m.end();
    }
    if last == 0 {
        return work;
    }
    out.push_str(&work[last..]);
    out
}

pub(super) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn slug(s: &str) -> String {
    let lower = s.to_lowercase();
    let ascii = NON_ALNUM_RE
        .replace_all(&lower, "-")
        .trim_matches('-')
        .to_string();
    if !ascii.is_empty() {
        return ascii;
    }
    let trimmed = lower.trim();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        format!("artist-{:016x}", fnv1a_64(trimmed.as_bytes()))
    }
}

pub(super) fn strip_artist_prefix(work: &str, artist_lower: &str) -> String {
    let trimmed = work.trim_start();
    if let Some(after_artist) = trimmed.strip_prefix(artist_lower) {
        let after_ws = after_artist.trim_start();
        if let Some(sep_rest) = after_ws
            .strip_prefix('-')
            .or_else(|| after_ws.strip_prefix('–'))
            .or_else(|| after_ws.strip_prefix(':'))
        {
            return sep_rest.trim_start().to_string();
        }
    }
    work.to_string()
}

pub(super) fn unicode_alnum_norm(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

/// Normalize a release/track title for key lookups (matching Python `ytm_index.normkey`).
pub fn normkey(s: &str, artist: &str) -> String {
    let mut work = s.to_lowercase();
    let artist_trimmed = artist.trim().to_lowercase();
    if !artist_trimmed.is_empty() {
        work = strip_artist_prefix(&work, &artist_trimmed);
    }
    work = PAREN_RE.replace_all(&work, "").into_owned();
    work = work.replace('&', " and ").replace(['\'', '’'], "");
    work = PART_RE.replace_all(&work, "").into_owned();
    let ascii = NON_ALNUM_RE
        .replace_all(&work, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if !ascii.is_empty() {
        ascii
    } else {
        unicode_alnum_norm(&work)
    }
}

pub fn title_has_explicit_marker(title: &str) -> bool {
    EXPLICIT_MARKER_RE.is_match(title)
}

pub fn title_has_clean_marker(title: &str) -> bool {
    CLEAN_MARKER_RE.is_match(title)
}

pub fn is_explicit_variant(title: &str, badge_explicit: bool) -> bool {
    badge_explicit || (title_has_explicit_marker(title) && !title_has_clean_marker(title))
}

/// Normalize a title for pairing explicit vs. clean/radio-edit duplicates.
/// Unlike [`normkey`], this strips ONLY explicit/clean/radio-edit markers and
/// preserves musical variant qualifiers like `(Acoustic)`, `(Live)`, `(Remix)`,
/// `(Instrumental)`, `(Deluxe)`, or `(Part 2)`.
pub fn variant_base_title(title: &str) -> String {
    let stripped = EXPLICIT_MARKER_RE.replace_all(title, " ");
    let stripped = CLEAN_MARKER_RE.replace_all(&stripped, " ");
    let lower = stripped
        .to_lowercase()
        .replace('&', " and ")
        .replace(['\'', '’'], "");
    let normalized: String = lower
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '(' | ')' | '[' | ']') {
                c
            } else {
                ' '
            }
        })
        .collect();
    let compact = WS_RE.replace_all(&normalized, " ");
    compact
        .trim()
        .replace("( ", "(")
        .replace(" )", ")")
        .replace("[ ", "[")
        .replace(" ]", "]")
}

pub fn album_key(title: &str, artist: &str) -> String {
    let plain = YEAR_PREFIX_RE.replace(title, "");
    let key = normkey(&plain, "");
    let norm_artist = normkey(artist, "");
    if norm_artist.is_empty() {
        return key;
    }
    let key_words: Vec<&str> = key.split_whitespace().collect();
    let art_words: Vec<&str> = norm_artist.split_whitespace().collect();
    if art_words.is_empty() || key_words.len() < art_words.len() {
        return key;
    }
    let mut out = Vec::with_capacity(key_words.len());
    let mut i = 0;
    while i < key_words.len() {
        if i + art_words.len() <= key_words.len()
            && key_words[i..i + art_words.len()] == art_words[..]
        {
            i += art_words.len();
        } else {
            out.push(key_words[i]);
            i += 1;
        }
    }
    out.join(" ")
}

pub fn album_index_key(title: &str, artist: &str) -> String {
    let plain = YEAR_PREFIX_RE.replace(title, "");
    normkey(&plain, artist)
}

/// Key for a *distinct* release or song. Unlike [`normkey`] this keeps
/// parenthetical text and part numbers, so "Song", "Song (Raw)", "Song (Clean)",
/// "Song (Deluxe Edition)" and "Song Pt. 2" each get their own key.
pub fn release_key(title: &str, artist: &str) -> String {
    let mut work = title.to_lowercase();
    let artist_trimmed = artist.trim().to_lowercase();
    if !artist_trimmed.is_empty() {
        work = strip_artist_prefix(&work, &artist_trimmed);
    }
    work = work.replace('&', " and ").replace(['\'', '’'], "");
    unicode_alnum_norm(&work)
}

/// Look a release up by title. Tries the exact full-title key first, then falls
/// back to the old loose [`normkey`] match (parentheticals/parts ignored).
pub fn find_release<'a>(
    index: &'a YtmIndex,
    title: &str,
    artist: &str,
) -> Option<(&'a String, &'a YtmReleaseEntry)> {
    let plain = YEAR_PREFIX_RE.replace(title, "");
    if let Some(hit) = index.albums.get_key_value(&release_key(&plain, artist)) {
        return Some(hit);
    }
    let loose = normkey(&plain, artist);
    index
        .albums
        .iter()
        .find(|(_, r)| normkey(&r.title, artist) == loose)
}

pub fn channel_browse_id(value: &str) -> Option<String> {
    UC_CHANNEL_RE.find(value).map(|m| m.as_str().to_string())
}

/// Split an unlinked artist credit string while preserving known bands and structural band names.
pub fn split_unlinked_artists(raw: &str) -> Vec<String> {
    let mut value = raw.trim().to_string();
    if value.is_empty() {
        return Vec::new();
    }
    if let Some((before, _)) = value.split_once('•') {
        value = before.trim().to_string();
    }
    value = PLAYS_TAIL_RE.replace(&value, "").trim().to_string();
    if value.is_empty() || NON_ARTIST_COL_RE.is_match(&value) {
        return Vec::new();
    }

    let mut held: Vec<(String, String)> = Vec::new();
    let mut work = value;
    // 1. Registered single-entity bands learned from YTM linked runs / cached indexes.
    if let Ok(known) = KNOWN_BANDS.read() {
        for (idx, (_, pattern)) in known.iter().enumerate() {
            let prefix = format!("KNOWN_{idx}");
            work = hold_pattern_matches(work, pattern, &prefix, &mut held);
        }
    }
    // 2. General structural band patterns (e.g. "X & The Y", "X, The Y", "X & Y Band").
    for (idx, pattern) in BAND_PATTERN_RES.iter().enumerate() {
        let prefix = format!("BAND_{idx}");
        work = hold_pattern_matches(work, pattern, &prefix, &mut held);
    }

    let mut out = Vec::new();
    for part in ARTIST_SPLIT_RE.split(&work) {
        let mut restored = part.to_string();
        for (token, orig) in &held {
            restored = restored.replace(token, orig);
        }
        let cleaned = restored
            .trim_matches(|c: char| c == ' ' || c == ',' || c == '&')
            .trim();
        if !cleaned.is_empty() && !is_placeholder_credit(cleaned) {
            out.push(cleaned.to_string());
        }
    }
    out
}

pub fn dedupe_artists(names: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for name in names {
        if !is_placeholder_credit(&name) {
            push_unique_credit(&mut out, name);
        }
    }
    out
}
