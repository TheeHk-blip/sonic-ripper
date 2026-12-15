//! Native Rust folder-level artist tag fixer (`fix-artist-tags`).
//!
//! Cleans an existing artist library folder using `sonic-core`'s primary +
//! featured performer rules, cost-guarded against estimated re-download time:
//!   1. Local `state.json` + `ytm-index.json` (YTM primary + featured credits)
//!   2. Local `yt-info` disk cache (filtered via `youtube::performer_credits_with_ytm`)
//!   3. Cost-guarded YTM index + release-member refresh
//!   4. Safe local cleanup of unambiguous noise (`clean_local_artist_tag` / `reconcile_without_info`)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::catalog::{
    collect_audio_files_recursive, load_artist_state, probe_tag_value, title_from_filename,
    ArtistState,
};
use crate::download::{probe_audio_tags, retag_file};
use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::settings;
use crate::youtube::{
    artist_from_uploader, featured_from_title, info_cache_dir, is_inverted_or_alias_credit,
    is_non_performer_credit, is_placeholder_credit, performer_credits, performer_credits_with_ytm,
    push_unique_credit, role_lead_matches, YtDlpFullEntry,
};
use crate::ytm_index::{
    self, album_key, channel_browse_id, default_state_dir, normkey, read_cached_index,
    refresh_release_members, save_cached_index, slug, split_unlinked_artists, YtmClient, YtmIndex,
};

const REDOWNLOAD_SECS_PER_TRACK: f64 = 12.0;
const RETAG_SECS_PER_FILE: f64 = 0.15;
const YTM_BUILD_BASE_SECS: f64 = 8.0;
const YTM_ALBUM_BROWSE_SECS: f64 = 0.5;
const YT_INFO_SCAN_SECS_PER_FILE: f64 = 0.0012;

static VERSION_TAG_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:remix|vip|mix|instrumental|acoustic|live|karaoke|dub|riddim|version)\b")
        .unwrap()
});
static FEAT_STRIP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+\b(?:feat|ft|featuring)\.?\s+.*$").unwrap());
static VIDEO_ID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[?&]v=([A-Za-z0-9_-]+)").unwrap());
static NON_ALNUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagsRequest {
    pub folder: String,
    #[serde(default)]
    pub artist_name: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub offline: bool,
    #[serde(default = "default_true")]
    pub refresh_index: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub force_ytm: bool,
    #[serde(default)]
    pub workers: Option<usize>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagJob {
    pub file_path: String,
    pub relative_path: String,
    pub title: String,
    pub current_artist: String,
    pub new_artist: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagsResult {
    pub folder: String,
    pub artist_name: String,
    pub scanned: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub failed: usize,
    pub avoided: bool,
    pub avoided_reason: Option<String>,
    pub dry_run: bool,
    pub elapsed_secs: f64,
    pub saved_secs: f64,
    pub jobs: Vec<FixTagJob>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TagFixProgressEvent<'a> {
    phase: &'a str,
    completed: usize,
    total: usize,
    message: &'a str,
}

fn emit_fix_progress(app: &HostRef, payload: TagFixProgressEvent<'_>) {
    if let Ok(val) = serde_json::to_value(payload) {
        app.emit("tag-fix-progress", val);
    }
}

fn exact_title_key(title: &str) -> String {
    let lower = title
        .to_lowercase()
        .replace('&', " and ")
        .replace(['\'', '’'], "");
    NON_ALNUM_RE
        .replace_all(&lower, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn version_signature(title: &str) -> Vec<String> {
    let mut tags: Vec<String> = VERSION_TAG_RE
        .find_iter(title)
        .map(|m| m.as_str().to_lowercase())
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

fn title_match_keys(title: &str, artist: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let k1 = normkey(title, artist);
    if !k1.is_empty() {
        keys.push(k1);
    }
    let stripped = FEAT_STRIP_RE.replace(title, "").trim().to_string();
    let k2 = normkey(&stripped, artist);
    if !k2.is_empty() && !keys.contains(&k2) {
        keys.push(k2);
    }
    keys
}

pub fn credited_artists_for_track(artist_value: &str, titles: &[&str]) -> String {
    let mut names = Vec::new();
    for part in split_unlinked_artists(artist_value) {
        if !is_placeholder_credit(&part) {
            push_unique_credit(&mut names, part);
        }
    }
    for title in titles {
        for feat in featured_from_title(title) {
            if !is_placeholder_credit(&feat) {
                push_unique_credit(&mut names, feat);
            }
        }
    }
    names.join(", ")
}

pub fn clean_local_artist_tag(
    current_artist: &str,
    titles: &[&str],
    primary_artist: &str,
    strict: bool,
) -> String {
    if strict && !primary_artist.trim().is_empty() {
        let mut names = Vec::new();
        push_unique_credit(&mut names, primary_artist.trim().to_string());
        for title in titles {
            for feat in featured_from_title(title) {
                if !is_placeholder_credit(&feat) {
                    push_unique_credit(&mut names, feat);
                }
            }
        }
        return names.join(", ");
    }

    let parts = split_unlinked_artists(current_artist);
    let mut candidates = Vec::new();
    if !primary_artist.trim().is_empty() {
        candidates.push(primary_artist.trim().to_string());
    } else if let Some(first) = parts.first() {
        candidates.push(first.clone());
    }

    let mut cleaned = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let part = &parts[i];
        let next = parts.get(i + 1).map(String::as_str).unwrap_or("");
        if !next.is_empty()
            && role_lead_matches(part)
            && next.chars().any(|c| c.is_alphabetic())
            && next == next.to_uppercase()
        {
            i += 2;
            continue;
        }
        if !next.is_empty() && is_inverted_or_alias_credit(&format!("{part}, {next}"), &candidates)
        {
            i += 2;
            continue;
        }
        let stripped = artist_from_uploader(part).unwrap_or_else(|| part.clone());
        if is_non_performer_credit(&stripped, &[], &candidates) {
            i += 1;
            continue;
        }
        push_unique_credit(&mut cleaned, stripped);
        i += 1;
    }

    for title in titles {
        for feat in featured_from_title(title) {
            if !is_placeholder_credit(&feat) {
                push_unique_credit(&mut cleaned, feat);
            }
        }
    }
    cleaned.join(", ")
}

pub fn reconcile_without_info(
    current_artist: &str,
    ytm_artist: &str,
    primary_artist: &str,
    titles: &[&str],
    strict: bool,
) -> String {
    let local_clean = clean_local_artist_tag(current_artist, titles, primary_artist, strict);
    if local_clean.is_empty() {
        return credited_artists_for_track(ytm_artist, titles);
    }

    let local_parts: Vec<String> = local_clean
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let ytm_parts: Vec<String> = credited_artists_for_track(ytm_artist, titles)
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if local_parts.len() >= 3 && !ytm_parts.is_empty() && ytm_parts.len() < local_parts.len() {
        let ytm_keys: HashSet<String> = ytm_parts.iter().map(|s| s.to_lowercase()).collect();
        let mut pruned: Vec<String> = local_parts
            .into_iter()
            .filter(|p| ytm_keys.contains(&p.to_lowercase()))
            .collect();
        if !pruned.is_empty() {
            for title in titles {
                for feat in featured_from_title(title) {
                    if !is_placeholder_credit(&feat) {
                        push_unique_credit(&mut pruned, feat);
                    }
                }
            }
            return pruned.join(", ");
        }
    }

    local_clean
}

fn looks_suspicious_artist(current_artist: &str, title: &str, artist_name: &str) -> bool {
    let cur = current_artist.trim();
    if cur.is_empty() || cur.contains(" & ") || cur.contains("- Topic") {
        return true;
    }
    let parts: Vec<&str> = cur
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let candidates = if artist_name.trim().is_empty() {
        Vec::new()
    } else {
        vec![artist_name.trim().to_string()]
    };
    for part in &parts {
        if is_non_performer_credit(part, &[], &candidates) {
            return true;
        }
    }
    for feat in featured_from_title(title) {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(&feat)) {
            return true;
        }
    }
    !artist_name.trim().is_empty() && parts.len() > 1
}

fn release_key_for_file(
    path: &Path,
    artist_dir: &Path,
    tags: &[(String, String)],
    state: &ArtistState,
    index: Option<&YtmIndex>,
    artist_name: &str,
) -> Option<String> {
    let rel = path.strip_prefix(artist_dir).ok()?;
    let comps: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if comps.len() < 2 || comps[0].eq_ignore_ascii_case("SINGLES") {
        return None;
    }
    let rel_folder = comps[..comps.len() - 1].join("/");
    for (title, rec) in &state.albums {
        if rec.folder == rel_folder {
            return Some(if rec.release_key.is_empty() {
                normkey(title, artist_name)
            } else {
                rec.release_key.clone()
            });
        }
    }
    let album_name = probe_tag_value(tags, "album").unwrap_or_else(|| comps[comps.len() - 2].clone());
    let want_key = album_key(&album_name, artist_name);
    let idx = index?;
    if idx.albums.contains_key(&want_key) {
        return Some(want_key);
    }
    for (k, entry) in &idx.albums {
        let entry_name = if entry.title.is_empty() { k.as_str() } else { entry.title.as_str() };
        if album_key(entry_name, artist_name) == want_key {
            return Some(k.clone());
        }
    }
    None
}

struct VideoLookupIndex {
    by_exact: HashMap<String, (String, String, String)>,
    by_norm_ver: HashMap<(String, Vec<String>), (String, String, String)>,
}

impl VideoLookupIndex {
    fn build(index: Option<&YtmIndex>, artist_name: &str) -> Option<Self> {
        let idx = index?;
        let mut by_exact = HashMap::with_capacity(idx.videos.len());
        let mut by_norm_ver = HashMap::with_capacity(idx.videos.len());
        for (vid, vrec) in &idx.videos {
            let entry = (vid.clone(), vrec.artist.clone(), vrec.title.clone());
            let ek = exact_title_key(&vrec.title);
            if !ek.is_empty() {
                by_exact.entry(ek).or_insert_with(|| entry.clone());
            }
            let nk = normkey(&vrec.title, artist_name);
            if !nk.is_empty() {
                let ver = version_signature(&vrec.title);
                by_norm_ver.entry((nk, ver)).or_insert(entry);
            }
        }
        Some(Self {
            by_exact,
            by_norm_ver,
        })
    }
}

fn lookup_video_id(
    path: &Path,
    artist_dir: &Path,
    tags: &[(String, String)],
    state: &ArtistState,
    index: Option<&YtmIndex>,
    video_lookup: Option<&VideoLookupIndex>,
    artist_name: &str,
) -> (Option<String>, String, String) {
    let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
    let exact_key = exact_title_key(&title);
    let want_ver = version_signature(&title);
    let tkeys = title_match_keys(&title, artist_name);
    let rkey = release_key_for_file(path, artist_dir, tags, state, index, artist_name);

    if let (Some(rk), Some(idx)) = (rkey, index) {
        if let Some(members) = idx.members.get(&rk) {
            for row in members {
                if exact_title_key(&row.title) == exact_key {
                    return (row.video_id.clone(), row.artist.clone(), row.title.clone());
                }
            }
            for tkey in &tkeys {
                for row in members {
                    if normkey(&row.title, artist_name) == *tkey
                        && version_signature(&row.title) == want_ver
                    {
                        return (row.video_id.clone(), row.artist.clone(), row.title.clone());
                    }
                }
            }
        }
    }

    if let (Some(idx), Some(vlookup)) = (index, video_lookup) {
        if let Some((vid, art, ttl)) = vlookup.by_exact.get(&exact_key) {
            return (Some(vid.clone()), art.clone(), ttl.clone());
        }
        for tkey in &tkeys {
            if let Some((vid, art, ttl)) = vlookup.by_norm_ver.get(&(tkey.clone(), want_ver.clone()))
            {
                return (Some(vid.clone()), art.clone(), ttl.clone());
            }
        }
        for tkey in &tkeys {
            if let Some(hit) = idx.tracks.get(tkey) {
                if version_signature(&hit.title) == want_ver {
                    let vrec = idx.videos.get(&hit.video_id);
                    let artist_val = vrec
                        .map(|v| v.artist.clone())
                        .filter(|a| !a.is_empty())
                        .unwrap_or_else(|| hit.artist.clone());
                    let title_val = vrec
                        .map(|v| v.title.clone())
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| hit.title.clone());
                    return (Some(hit.video_id.clone()), artist_val, title_val);
                }
            }
        }
    }

    for tkey in &tkeys {
        for (stitle, rec) in &state.singles {
            if normkey(stitle, artist_name) == *tkey && version_signature(stitle) == want_ver {
                let vid = rec
                    .meta
                    .as_ref()
                    .and_then(|m| m.video_id.clone())
                    .or_else(|| {
                        VIDEO_ID_RE
                            .captures(&rec.url)
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_string())
                    });
                if let Some(vid_str) = vid {
                    let vrec = index.and_then(|idx| idx.videos.get(&vid_str));
                    return (
                        Some(vid_str),
                        vrec.map(|v| v.artist.clone()).unwrap_or_default(),
                        vrec.map(|v| v.title.clone())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| stitle.clone()),
                    );
                }
            }
        }
    }

    (None, String::new(), String::new())
}

fn info_cache_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(primary) = info_cache_dir() {
        dirs.push(primary);
    }
    if let Some(base) = directories::BaseDirs::new() {
        let xdg = base.cache_dir();
        dirs.push(xdg.join("sonicripper").join("yt-info"));
        dirs.push(xdg.join("Sonic Ripper").join("yt-info"));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for d in dirs {
        if d.is_dir() && seen.insert(d.clone()) {
            out.push(d);
        }
    }
    out
}

fn build_vid_cache_map(cache_dirs: &[PathBuf]) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for d in cache_dirs {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for ent in entries.flatten() {
            let name = ent.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.ends_with(".json") {
                continue;
            }
            if let Some((vid, _)) = name_str.rsplit_once('-') {
                if !vid.is_empty() {
                    map.entry(vid.to_string()).or_insert_with(|| ent.path());
                }
            }
        }
    }
    map
}

fn load_yt_info_from_map(vid: &str, vid_map: &HashMap<String, PathBuf>) -> Option<YtDlpFullEntry> {
    let path = vid_map.get(vid)?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<YtDlpFullEntry>(&raw).ok()
}

fn words_contain_sequence(hay: &str, needle: &str) -> bool {
    let h_words: Vec<&str> = hay.split_whitespace().collect();
    let n_words: Vec<&str> = needle.split_whitespace().collect();
    if n_words.is_empty() || h_words.len() < n_words.len() {
        return false;
    }
    h_words.windows(n_words.len()).any(|w| w == n_words.as_slice())
}

fn build_yt_info_title_index(
    cache_dirs: &[PathBuf],
    artist_name: &str,
) -> HashMap<String, YtDlpFullEntry> {
    let mut by_key = HashMap::new();
    let artist_key = normkey(artist_name, "");
    for d in cache_dirs {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else {
                continue;
            };
            let Ok(info) = serde_json::from_str::<YtDlpFullEntry>(&raw) else {
                continue;
            };
            let title = info
                .track
                .as_deref()
                .or(info.title.as_deref())
                .unwrap_or("");
            let tkey = normkey(title, "");
            if tkey.is_empty() {
                continue;
            }
            if !artist_key.is_empty() {
                let mut matched = false;
                if let Some(ch) = info.channel.as_deref() {
                    if words_contain_sequence(&normkey(ch, ""), &artist_key) {
                        matched = true;
                    }
                }
                if !matched {
                    if let Some(up) = info.uploader.as_deref() {
                        if words_contain_sequence(&normkey(up, ""), &artist_key) {
                            matched = true;
                        }
                    }
                }
                if !matched {
                    if let Some(artists) = info.artists.as_ref() {
                        matched = artists.iter().any(|a| normkey(a, "") == artist_key);
                    }
                }
                if !matched {
                    continue;
                }
            }
            by_key.entry(tkey).or_insert(info);
        }
    }
    by_key
}

async fn load_state_and_index(
    artist_dir: &Path,
    state_dir: &Path,
    artist_name: &str,
) -> (ArtistState, Option<YtmIndex>, Option<PathBuf>) {
    let resolved = std::fs::canonicalize(artist_dir).unwrap_or_else(|_| artist_dir.to_path_buf());
    let mut candidates = Vec::new();
    if !artist_name.trim().is_empty() {
        candidates.push(slug(artist_name));
    }
    if let Some(folder_name) = artist_dir.file_name().and_then(|n| n.to_str()) {
        let dir_slug = slug(folder_name);
        if !dir_slug.is_empty() && !candidates.contains(&dir_slug) {
            candidates.push(dir_slug);
        }
    }

    let mut state = ArtistState::default();
    let mut has_state = false;
    let mut index: Option<YtmIndex> = None;
    let mut index_path: Option<PathBuf> = None;

    for s in candidates {
        let sp = state_dir.join(format!("{s}.json"));
        let ip = state_dir.join(format!("{s}-ytm-index.json"));
        if sp.is_file() && !has_state {
            state = load_artist_state(&sp).await;
            has_state = !state.albums.is_empty() || !state.singles.is_empty() || state.root.is_some();
        }
        if ip.is_file() && index.is_none() {
            if let Some(idx) = read_cached_index(&ip).await {
                index = Some(idx);
                index_path = Some(ip);
            }
        }
    }

    if !has_state && state_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(state_dir) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().and_then(|e| e.to_str()) == Some("json")
                        && !p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.ends_with("-ytm-index.json"))
                            .unwrap_or(false)
                })
                .collect();
            paths.sort();
            for p in paths {
                let cand = load_artist_state(&p).await;
                if let Some(ref r) = cand.root {
                    let cand_root = std::fs::canonicalize(r).unwrap_or_else(|_| PathBuf::from(r));
                    if cand_root == resolved {
                        state = cand;
                        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                            let ip = p.with_file_name(format!("{stem}-ytm-index.json"));
                            if ip.is_file() && index.is_none() {
                                if let Some(idx) = read_cached_index(&ip).await {
                                    index = Some(idx);
                                    index_path = Some(ip);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
    }

    (state, index, index_path)
}

/// Scan an existing artist folder, compute primary + featured artist tag fixes
/// (cost-guarded against re-downloading), and optionally rewrite files.
pub async fn fix_artist_folder(app: HostRef, req: FixTagsRequest) -> AppResult<FixTagsResult> {
    settings::sync_persisted_youtube_cookies(&app).await;
    let root_raw = PathBuf::from(req.folder.trim());
    let root = std::fs::canonicalize(&root_raw).unwrap_or(root_raw);
    if !root.is_dir() {
        return Err(AppError::Other(format!(
            "Not a directory: {}",
            root.display()
        )));
    }

    let artist_name = req
        .artist_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            root.file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let workers = req.workers.unwrap_or(8).clamp(1, 16);
    let root_for_scan = root.clone();
    let files = tokio::task::spawn_blocking(move || collect_audio_files_recursive(&root_for_scan))
        .await
        .map_err(|e| AppError::Other(format!("File scan task failed: {e}")))?;
    if files.is_empty() {
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name,
            scanned: 0,
            updated: 0,
            unchanged: 0,
            failed: 0,
            avoided: false,
            avoided_reason: None,
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs: Vec::new(),
            errors: Vec::new(),
        });
    }

    emit_fix_progress(
        &app,
        TagFixProgressEvent {
            phase: "scanning",
            completed: 0,
            total: files.len(),
            message: &format!("Probing {} audio file(s)…", files.len()),
        },
    );

    let sem = Arc::new(Semaphore::new(workers));
    let mut set = tokio::task::JoinSet::new();
    for (idx_pos, path) in files.iter().cloned().enumerate() {
        let app_c = app.clone();
        let permit = sem.clone().acquire_owned().await.unwrap();
        set.spawn(async move {
            let _permit = permit;
            let res = probe_audio_tags(&app_c, &path).await;
            (idx_pos, path, res)
        });
    }

    type ProbedOk = (usize, PathBuf, Vec<(String, String)>);
    let mut probed_ok: Vec<ProbedOk> = Vec::new();
    let mut probe_errors: Vec<(PathBuf, String)> = Vec::new();
    let mut probed_done = 0usize;
    while let Some(joined) = set.join_next().await {
        probed_done += 1;
        match joined {
            Ok((pos, path, Ok(tags))) => probed_ok.push((pos, path, tags)),
            Ok((_, path, Err(e))) => probe_errors.push((path, e.to_string())),
            Err(e) => probe_errors.push((PathBuf::from("<probe task>"), e.to_string())),
        }
        if probed_done.is_multiple_of(10) || probed_done == files.len() {
            emit_fix_progress(
                &app,
                TagFixProgressEvent {
                    phase: "scanning",
                    completed: probed_done,
                    total: files.len(),
                    message: &format!("Probed {probed_done}/{} file(s)…", files.len()),
                },
            );
        }
    }
    probed_ok.sort_by_key(|(pos, _, _)| *pos);
    let records: Vec<(PathBuf, Vec<(String, String)>)> =
        probed_ok.into_iter().map(|(_, p, t)| (p, t)).collect();

    let state_dir = default_state_dir(Some(&app));
    let (state, mut index, mut index_path) =
        load_state_and_index(&root, &state_dir, &artist_name).await;
    let mut display_artist = index
        .as_ref()
        .map(|i| i.artist_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| artist_name.clone());
    let pinned_channel = index
        .as_ref()
        .and_then(|i| i.channel_browse_id.as_deref())
        .and_then(channel_browse_id);

    let disk_album_folders: HashSet<String> = records
        .iter()
        .filter_map(|(path, _)| {
            let rel = path.strip_prefix(&root).ok()?;
            let comps: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if comps.len() >= 2 && !comps[0].eq_ignore_ascii_case("SINGLES") {
                Some(comps[..comps.len() - 1].join("/"))
            } else {
                None
            }
        })
        .collect();

    if !req.offline && !records.is_empty() {
        if let Ok(client) = YtmClient::try_load(Some(&app), None).await {
            let need_build = req.refresh_index || index.is_none();
            let est_ytm = if need_build { YTM_BUILD_BASE_SECS } else { 0.0 }
                + (disk_album_folders.len() as f64) * YTM_ALBUM_BROWSE_SECS;
            let redownload_est = (records.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
            if req.force_ytm || est_ytm < redownload_est {
                emit_fix_progress(
                    &app,
                    TagFixProgressEvent {
                        phase: "refreshing",
                        completed: 0,
                        total: 1,
                        message: &format!("Refreshing YTM index for {display_artist}…"),
                    },
                );
                if need_build {
                    match ytm_index::build_index(
                        &client,
                        &display_artist,
                        pinned_channel.as_deref(),
                    )
                    .await
                    {
                        Ok(mut new_idx) => {
                            if let Some(prev_idx) = index.take() {
                                for (k, rows) in prev_idx.members {
                                    if new_idx.albums.contains_key(&k) {
                                        new_idx.members.entry(k).or_insert(rows);
                                    }
                                }
                                for (k, rows) in prev_idx.excluded_members {
                                    if new_idx.albums.contains_key(&k) {
                                        new_idx.excluded_members.entry(k).or_insert(rows);
                                    }
                                }
                                if !prev_idx.track_owners.is_empty() {
                                    new_idx.track_owners = prev_idx.track_owners;
                                    new_idx.flat_dedupe = prev_idx.flat_dedupe;
                                }
                            }
                            if !new_idx.artist_name.is_empty() {
                                display_artist = new_idx.artist_name.clone();
                            }
                            if index_path.is_none() {
                                index_path = Some(
                                    state_dir.join(format!("{}-ytm-index.json", slug(&display_artist))),
                                );
                            }
                            index = Some(new_idx);
                        }
                        Err(e) => {
                            logger::warn(format!("[FixTags] YTM index build skipped: {e}"));
                        }
                    }
                }
                if let Some(ref mut idx) = index {
                    let disk_keys: Vec<String> = {
                        let mut set_keys: HashSet<String> = HashSet::new();
                        for (path, tags) in &records {
                            if let Some(rk) = release_key_for_file(
                                path,
                                &root,
                                tags,
                                &state,
                                Some(idx),
                                &display_artist,
                            ) {
                                if idx.albums.contains_key(&rk) {
                                    set_keys.insert(rk);
                                }
                            }
                        }
                        let mut sorted: Vec<String> = set_keys.into_iter().collect();
                        sorted.sort();
                        sorted
                    };
                    if !disk_keys.is_empty() {
                        let _ = refresh_release_members(&client, idx, &disk_keys).await;
                    }
                    if let Some(ref ip) = index_path {
                        let _ = save_cached_index(ip, idx).await;
                    }
                }
            } else {
                logger::info(format!(
                    "[FixTags] Avoiding YTM index refresh: est ~{est_ytm:.1}s >= re-download ~{redownload_est:.0}s"
                ));
            }
        }
    }

    let (cache_dirs, vid_cache_map) = tokio::task::spawn_blocking(|| {
        let dirs = info_cache_dirs();
        let map = build_vid_cache_map(&dirs);
        (dirs, map)
    })
    .await
    .unwrap_or_default();
    let video_lookup = VideoLookupIndex::build(index.as_ref(), &display_artist);
    let mut resolved: BTreeMap<usize, (String, String)> = BTreeMap::new();
    let mut unresolved_suspicious: Vec<(usize, String, String)> = Vec::new();
    let hints = vec![display_artist.clone()];

    for (idx_pos, (path, tags)) in records.iter().enumerate() {
        let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
        let current_artist = probe_tag_value(tags, "artist").unwrap_or_default();
        let (vid, ytm_artist, ytm_title) = lookup_video_id(
            path,
            &root,
            tags,
            &state,
            index.as_ref(),
            video_lookup.as_ref(),
            &display_artist,
        );
        let info = vid
            .as_deref()
            .and_then(|v| load_yt_info_from_map(v, &vid_cache_map));
        if let Some(ref full_info) = info {
            if !ytm_artist.is_empty() {
                let merged = credited_artists_for_track(&ytm_artist, &[&title, &ytm_title]);
                let ytm_parts = split_unlinked_artists(&merged);
                let mut clean = performer_credits_with_ytm(full_info, &hints, &ytm_parts, &title);
                if !ytm_title.is_empty() && ytm_title != title {
                    clean = performer_credits_with_ytm(
                        full_info,
                        &hints,
                        &split_unlinked_artists(&clean),
                        &ytm_title,
                    );
                }
                resolved.insert(idx_pos, (clean, "ytm+yt-info".to_string()));
            } else {
                resolved.insert(
                    idx_pos,
                    (performer_credits(full_info, &hints, &title), "yt-info".to_string()),
                );
            }
            continue;
        }
        if !ytm_artist.is_empty() {
            let titles_arr: Vec<&str> = if ytm_title.is_empty() {
                vec![&title]
            } else {
                vec![&title, &ytm_title]
            };
            let reconciled = reconcile_without_info(
                &current_artist,
                &ytm_artist,
                &display_artist,
                &titles_arr,
                req.strict,
            );
            resolved.insert(idx_pos, (reconciled, "ytm-index".to_string()));
            continue;
        }
        if looks_suspicious_artist(&current_artist, &title, &display_artist) {
            unresolved_suspicious.push((idx_pos, title, current_artist));
        }
    }

    let mut title_info_map: HashMap<String, YtDlpFullEntry> = HashMap::new();
    if !unresolved_suspicious.is_empty() && !cache_dirs.is_empty() {
        let cache_count = vid_cache_map.len();
        let est_scan = (cache_count as f64) * YT_INFO_SCAN_SECS_PER_FILE;
        let redownload_est = (unresolved_suspicious.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
        if est_scan < redownload_est {
            let dirs_clone = cache_dirs.clone();
            let art_clone = display_artist.clone();
            title_info_map = tokio::task::spawn_blocking(move || {
                build_yt_info_title_index(&dirs_clone, &art_clone)
            })
            .await
            .unwrap_or_default();
        }
    }

    for (idx_pos, title, current_artist) in unresolved_suspicious {
        if let Some(info) = title_info_map.get(&normkey(&title, "")) {
            resolved.insert(
                idx_pos,
                (performer_credits(info, &hints, &title), "yt-info".to_string()),
            );
        } else {
            let cleaned =
                clean_local_artist_tag(&current_artist, &[&title], &display_artist, req.strict);
            resolved.insert(
                idx_pos,
                (
                    cleaned,
                    if req.strict { "local-strict" } else { "local-clean" }.to_string(),
                ),
            );
        }
    }

    let mut jobs = Vec::new();
    let mut unchanged = 0usize;
    for (idx_pos, (path, tags)) in records.iter().enumerate() {
        let current_artist = probe_tag_value(tags, "artist").unwrap_or_default();
        let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
        let (wanted, source) = match resolved.get(&idx_pos) {
            Some((w, s)) => (w.clone(), s.clone()),
            None => (
                clean_local_artist_tag(&current_artist, &[&title], &display_artist, false),
                "local-clean".to_string(),
            ),
        };
        if !wanted.is_empty() && !wanted.eq_ignore_ascii_case(&current_artist) {
            let cur_set: HashSet<String> = current_artist
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            let want_set: HashSet<String> = wanted
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if cur_set == want_set && !current_artist.contains(" & ") {
                unchanged += 1;
            } else {
                let rel_path = path
                    .strip_prefix(&root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                jobs.push(FixTagJob {
                    file_path: path.to_string_lossy().into_owned(),
                    relative_path: rel_path,
                    title,
                    current_artist,
                    new_artist: wanted,
                    source,
                });
            }
        } else {
            unchanged += 1;
        }
    }

    let est_retag = (jobs.len() as f64 / workers as f64) * RETAG_SECS_PER_FILE;
    let est_redownload = (jobs.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
    let mut errors: Vec<String> = probe_errors
        .iter()
        .map(|(p, e)| format!("{}: {e}", p.display()))
        .collect();

    if !jobs.is_empty() && est_retag >= est_redownload {
        let reason = format!(
            "Estimated retag time (~{est_retag:.1}s) >= estimated re-download time (~{est_redownload:.0}s)"
        );
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name: display_artist,
            scanned: records.len(),
            updated: 0,
            unchanged,
            failed: probe_errors.len(),
            avoided: true,
            avoided_reason: Some(reason),
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs,
            errors,
        });
    }

    if req.dry_run || jobs.is_empty() {
        emit_fix_progress(
            &app,
            TagFixProgressEvent {
                phase: "done",
                completed: records.len(),
                total: records.len(),
                message: if req.dry_run {
                    "Preview complete."
                } else {
                    "All files are already clean."
                },
            },
        );
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name: display_artist,
            scanned: records.len(),
            updated: 0,
            unchanged,
            failed: probe_errors.len(),
            avoided: false,
            avoided_reason: None,
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs,
            errors,
        });
    }

    let total_jobs = jobs.len();
    let t0 = Instant::now();
    let sem = Arc::new(Semaphore::new(workers));
    let mut retag_set = tokio::task::JoinSet::new();

    for job in &jobs {
        let app_c = app.clone();
        let path = PathBuf::from(&job.file_path);
        let new_artist = job.new_artist.clone();
        let rel_path = job.relative_path.clone();
        let permit = sem.clone().acquire_owned().await.unwrap();
        retag_set.spawn(async move {
            let _permit = permit;
            let res = retag_file(app_c, path, vec![("artist".to_string(), new_artist)]).await;
            (rel_path, res)
        });
    }

    let mut updated = 0usize;
    let mut failed = probe_errors.len();
    let mut finished = 0usize;
    while let Some(joined) = retag_set.join_next().await {
        finished += 1;
        match joined {
            Ok((_rel_path, Ok(()))) => updated += 1,
            Ok((rel_path, Err(e))) => {
                failed += 1;
                errors.push(format!("{rel_path}: {e}"));
            }
            Err(e) => {
                failed += 1;
                errors.push(format!("Retag task panicked: {e}"));
            }
        }
        emit_fix_progress(
            &app,
            TagFixProgressEvent {
                phase: "retagging",
                completed: finished,
                total: total_jobs,
                message: &format!("Retagged {finished}/{total_jobs} file(s)…"),
            },
        );
    }

    let elapsed = t0.elapsed().as_secs_f64();
    emit_fix_progress(
        &app,
        TagFixProgressEvent {
            phase: "done",
            completed: total_jobs,
            total: total_jobs,
            message: &format!("Updated {updated}, unchanged {unchanged}, failed {failed}"),
        },
    );

    Ok(FixTagsResult {
        folder: root.to_string_lossy().into_owned(),
        artist_name: display_artist,
        scanned: records.len(),
        updated,
        unchanged,
        failed,
        avoided: false,
        avoided_reason: None,
        dry_run: false,
        elapsed_secs: elapsed,
        saved_secs: (est_redownload - elapsed).max(0.0),
        jobs,
        errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_preserves_clean_coartists_and_drops_bloated_aliases() {
        assert_eq!(
            reconcile_without_info("Skeng, Shane O", "Skeng", "Skeng", &["Hasta Lavista"], false),
            "Skeng, Shane O"
        );
        assert_eq!(
            reconcile_without_info(
                "Skeng, 9MR, Big Hitz, Kevon Douglas",
                "Skeng, 9MR",
                "Skeng",
                &["Easy Duppy"],
                false
            ),
            "Skeng, 9MR"
        );
        assert_eq!(
            reconcile_without_info("Skeng", "Skeng", "Skeng", &["Target (feat. Tyga)"], false),
            "Skeng, Tyga"
        );
    }

    #[test]
    fn exact_title_and_version_signature_prevent_remix_collisions() {
        assert_ne!(
            version_signature("Likkle Miss (THE FINE NINE Remix)"),
            version_signature("Likkle Miss")
        );
        assert_eq!(
            exact_title_key("Likkle Miss (THE FINE NINE Remix)"),
            "likkle miss the fine nine remix"
        );
    }
}
