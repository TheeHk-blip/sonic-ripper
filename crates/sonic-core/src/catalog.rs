//! Native Rust artist catalog discovery & incremental batch downloader (`get-catalog`).
//!
//! Combines YouTube Music InnerTube artist indexing, Wikipedia discography
//! reference lists, local library folder detection, flat YTM duplicate
//! pruning, and `sonic-core`'s download + performer-only metadata pipeline.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::analyze::analyze_with_hints_exclusions_and_credits;
use crate::download::{download_track, probe_audio_tags, retag_file, DownloadTrackArgs};
use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::settings::{self, DEFAULT_BATCH_CONCURRENCY};
use crate::wiki::{self, WikiEntry};
use crate::ytm_index::{
    self, album_index_key, album_key, default_state_dir, is_fresh, normkey, prune_duplicate_members,
    read_cached_index, refresh_release_members, release_id_warning, resolve_channel_argument,
    save_cached_index, slug, split_unlinked_artists, YtmClient, YtmIndex,
};

const AUDIO_EXTS: &[&str] = &["opus", "flac", "mp3", "m4a", "ogg", "wav", "webm", "mkv"];

static DUB_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:dub|dubs|dubwise|dubplate|version|versions|riddim|riddims|instrumental|instrumentals|beats?)\b")
        .unwrap()
});
static REISSUE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b\d+\s*(?:st|nd|rd|th)?\s*anniversary\b|\b(?:anniversary|remaster(?:ed)?|reissue(?:d)?|re-record(?:ed|ing)?|re-recording)\b",
    )
    .unwrap()
});
static TRACK_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*\d+\s*[-–.]\s*").unwrap());
static SUFFIX_VARIANT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\((?:Explicit|Clean)\)\s*$").unwrap());
static SANITIZE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[\\/:*?"<>|]"#).unwrap());

type ActiveCatalogState = (CancellationToken, Vec<String>);
static ACTIVE_CATALOG: Lazy<Mutex<Option<ActiveCatalogState>>> = Lazy::new(|| Mutex::new(None));

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct AlbumStateRecord {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub playlist: String,
    #[serde(default)]
    pub release_key: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct SingleStateMeta {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub from_index: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct SingleStateRecord {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub meta: Option<SingleStateMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ArtistState {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub albums: HashMap<String, AlbumStateRecord>,
    #[serde(default)]
    pub singles: HashMap<String, SingleStateRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDiscoverRequest {
    pub artist: String,
    #[serde(default)]
    pub ytm_channel: Option<String>,
    #[serde(default)]
    pub artist_folder: Option<String>,
    #[serde(default)]
    pub refresh_index: bool,
    #[serde(default)]
    pub index_age_days: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub year: String,
    pub playlist_id: Option<String>,
    pub video_id: Option<String>,
    pub explicit: bool,
    pub track_count: usize,
    pub status: String,
    pub disk_location: Option<String>,
    pub wiki_matched: bool,
    pub is_dub_or_reissue: bool,
    pub recommended: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDiscoverResult {
    pub artist: String,
    pub display_artist: String,
    pub artist_folder: String,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    pub used_cached_index: bool,
    pub index_warning: Option<String>,
    pub wiki_summary: String,
    pub albums: Vec<CatalogItem>,
    pub singles: Vec<CatalogItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadRequest {
    pub artist: String,
    #[serde(default)]
    pub display_artist: Option<String>,
    pub artist_folder: String,
    #[serde(default)]
    pub selected_album_keys: Vec<String>,
    #[serde(default)]
    pub selected_single_keys: Vec<String>,
    pub format: String,
    pub bitrate: String,
    #[serde(default)]
    pub sample_rate: Option<String>,
    #[serde(default)]
    pub video_quality: Option<String>,
    #[serde(default)]
    pub embed_id3_tags: Option<bool>,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub auto_fix_year: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItemOutcome {
    pub key: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub location: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadResult {
    pub artist: String,
    pub artist_folder: String,
    pub albums_downloaded: usize,
    pub albums_skipped: usize,
    pub albums_failed: usize,
    pub singles_downloaded: usize,
    pub singles_skipped: usize,
    pub singles_failed: usize,
    pub cancelled: bool,
    pub outcomes: Vec<CatalogItemOutcome>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogProgressEvent<'a> {
    phase: &'a str,
    completed: usize,
    total: usize,
    current_key: Option<&'a str>,
    current_title: &'a str,
    item_kind: Option<&'a str>,
    item_status: Option<&'a str>,
    message: &'a str,
}

pub fn sanitize_filename(s: &str) -> String {
    let cleaned = SANITIZE_RE.replace_all(s, "_").trim().to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "_".to_string()
    } else {
        cleaned
    }
}

fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    let p = Path::new(rel);
    !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn is_audio_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

pub fn is_library_folder(folder: &Path) -> bool {
    let Some(name) = folder.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    folder.is_dir() && !name.eq_ignore_ascii_case("SINGLES") && !name.starts_with('.')
}

pub fn collect_audio_files_shallow(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let p = entry.path();
            if is_audio_path(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn collect_audio_files_recursive(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    if let Ok(canon) = std::fs::canonicalize(root) {
        visited.insert(canon);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let is_symlink = entry.file_type().map(|ft| ft.is_symlink()).unwrap_or(false);
            if p.is_dir() {
                if is_symlink || name_str.starts_with('.') {
                    continue;
                }
                if let Ok(canon) = std::fs::canonicalize(&p) {
                    if !visited.insert(canon) {
                        continue;
                    }
                }
                subdirs.push(p);
            } else if is_audio_path(&p) {
                files.push(p);
            }
        }
        subdirs.sort();
        files.sort();
        out.extend(files);
        for s in subdirs.into_iter().rev() {
            stack.push(s);
        }
    }
    out
}

pub fn title_from_filename(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let no_num = TRACK_PREFIX_RE.replace(stem, "");
    let after_dash = no_num
        .split_once(" - ")
        .map(|(_, right)| right)
        .unwrap_or(no_num.as_ref());
    SUFFIX_VARIANT_RE
        .replace(after_dash, "")
        .trim()
        .to_string()
}

pub fn probe_tag_value(tags: &[(String, String)], key: &str) -> Option<String> {
    tags.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

pub async fn load_artist_state(path: &Path) -> ArtistState {
    match tokio::fs::read_to_string(path).await {
        Ok(raw) => match serde_json::from_str(&raw) {
            Ok(state) => state,
            Err(e) => {
                crate::logger::warn(format!(
                    "[Catalog] Corrupt state file {} ({e}); backing up before resetting",
                    path.display()
                ));
                let backup = path.with_extension("json.corrupt");
                let _ = tokio::fs::rename(path, backup).await;
                ArtistState::default()
            }
        },
        Err(_) => ArtistState::default(),
    }
}

pub async fn save_artist_state(path: &Path, state: &ArtistState) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let body = serde_json::to_string_pretty(state)
        .map_err(|e| AppError::Other(format!("Failed to serialize state: {e}")))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), stamp));
    if let Err(e) = tokio::fs::write(&tmp, body).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::from(e));
    }
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::from(e));
    }
    Ok(())
}

pub fn is_dub_release(title: &str) -> bool {
    DUB_RE.is_match(title)
}

pub fn is_rerelease(title: &str) -> bool {
    REISSUE_RE.is_match(title)
}

pub async fn resolve_artist_folder(
    app: &HostRef,
    artist: &str,
    explicit_folder: Option<&str>,
    state: &ArtistState,
) -> AppResult<PathBuf> {
    if let Some(explicit) = explicit_folder.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(explicit));
    }
    if let Some(saved_root) = state.root.as_deref().filter(|s| !s.trim().is_empty()) {
        let cand = PathBuf::from(saved_root);
        if cand.is_dir() {
            return Ok(cand);
        }
    }

    let base_root = if let Ok(env_root) = std::env::var("SONIC_MUSIC_ROOT") {
        let trimmed = env_root.trim();
        if !trimmed.is_empty() {
            PathBuf::from(trimmed)
        } else {
            settings::require_download_folder(app).await?
        }
    } else {
        settings::load_settings(app)
            .await?
            .download_folder
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                directories::UserDirs::new().and_then(|u| u.audio_dir().map(PathBuf::from))
            })
            .ok_or_else(|| {
                AppError::Other(
                    "No Download Folder or artist folder is set. Choose one in Settings or pick a folder."
                        .to_string(),
                )
            })?
    };

    let want = normkey(artist, "");
    let upper_name = sanitize_filename(artist).to_uppercase();

    // Check direct child and 1-level genre directories (e.g. MUSIC/GENRE/ARTIST)
    if let Ok(mut rd) = tokio::fs::read_dir(&base_root).await {
        let mut subdirs = Vec::new();
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_dir() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if normkey(&fname, "") == want || fname == upper_name {
                    return Ok(p);
                }
                subdirs.push(p);
            }
        }
        for sub in subdirs {
            if let Ok(mut child_rd) = tokio::fs::read_dir(&sub).await {
                while let Ok(Some(child)) = child_rd.next_entry().await {
                    let cp = child.path();
                    if cp.is_dir() {
                        let fname = child.file_name().to_string_lossy().to_string();
                        if normkey(&fname, "") == want || fname == upper_name {
                            return Ok(cp);
                        }
                    }
                }
            }
        }
    }

    Ok(base_root.join(sanitize_filename(artist)))
}

struct ExistingDiskCatalog {
    singles: Vec<(String, String)>,       // (normkey(stem), filename)
    albums: HashMap<String, String>,      // album_key -> relative folder path
}

fn scan_existing_disk_catalog(root: &Path, artist: &str) -> ExistingDiskCatalog {
    let mut singles = Vec::new();
    let singles_dir = root.join("SINGLES");
    if singles_dir.is_dir() {
        for file in collect_audio_files_shallow(&singles_dir) {
            if let (Some(stem), Some(fname)) = (
                file.file_stem().and_then(|s| s.to_str()),
                file.file_name().and_then(|n| n.to_str()),
            ) {
                let nk = normkey(stem, "");
                if !nk.is_empty() {
                    singles.push((nk, fname.to_string()));
                }
            }
        }
    }

    let mut albums = HashMap::new();
    for base in [root.to_path_buf(), root.join("EP")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !is_library_folder(&folder) || collect_audio_files_shallow(&folder).is_empty() {
                continue;
            }
            if let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
                let key = album_key(name, artist);
                if let Ok(rel) = folder.strip_prefix(root) {
                    albums
                        .entry(key)
                        .or_insert_with(|| rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }

    ExistingDiskCatalog { singles, albums }
}

fn find_existing_album(root: &Path, title: &str, artist: &str) -> Option<PathBuf> {
    let want = album_key(title, artist);
    for base in [root.to_path_buf(), root.join("EP")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !is_library_folder(&folder) || collect_audio_files_shallow(&folder).is_empty() {
                continue;
            }
            if let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
                if album_key(name, artist) == want {
                    return Some(folder);
                }
            }
        }
    }
    None
}

fn find_existing_single(root: &Path, title: &str) -> Option<PathBuf> {
    let dest = root.join("SINGLES");
    if !dest.is_dir() {
        return None;
    }
    let want = normkey(title, "");
    if want.is_empty() {
        return None;
    }
    for file in collect_audio_files_shallow(&dest) {
        if let Some(stem) = file.file_stem().and_then(|s| s.to_str()) {
            if normkey(stem, "").contains(&want) {
                return Some(file);
            }
        }
    }
    None
}

async fn scan_disk_album_titles(app: &HostRef, root: &Path) -> HashSet<String> {
    let root_owned = root.to_path_buf();
    let audio_files = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for base in [root_owned.clone(), root_owned.join("EP")] {
            if let Ok(entries) = std::fs::read_dir(&base) {
                for entry in entries.flatten() {
                    let folder = entry.path();
                    if is_library_folder(&folder) {
                        out.extend(collect_audio_files_shallow(&folder));
                    }
                }
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    if audio_files.is_empty() {
        return HashSet::new();
    }

    let sem = Arc::new(Semaphore::new(8));
    let mut set = tokio::task::JoinSet::new();
    for path in audio_files {
        let app_clone = app.clone();
        let permit = sem.clone().acquire_owned().await.unwrap();
        set.spawn(async move {
            let _permit = permit;
            let title = match probe_audio_tags(&app_clone, &path).await {
                Ok(tags) => probe_tag_value(&tags, "title").unwrap_or_else(|| title_from_filename(&path)),
                Err(_) => title_from_filename(&path),
            };
            normkey(&title, "")
        });
    }
    let mut titles = HashSet::new();
    while let Some(res) = set.join_next().await {
        if let Ok(t) = res {
            if !t.is_empty() {
                titles.insert(t);
            }
        }
    }
    titles
}

fn build_member_title_map(index: &YtmIndex) -> HashMap<String, (String, String)> {
    let mut map: HashMap<String, (String, String)> = HashMap::new();
    for (rkey, rows) in &index.members {
        let Some(rel) = index.albums.get(rkey) else {
            continue;
        };
        if rel.release_type == "single" {
            continue;
        }
        let rtype = if rel.release_type.is_empty() {
            "album"
        } else {
            rel.release_type.as_str()
        };
        for row in rows {
            let tk = normkey(&row.title, "");
            if tk.is_empty() {
                continue;
            }
            let replace = map
                .get(&tk)
                .map(|(prev_t, _)| prev_t == "ep" && rtype == "album")
                .unwrap_or(true);
            if replace {
                map.insert(tk, (rtype.to_string(), rel.title.clone()));
            }
        }
    }
    map
}

fn emit_progress(app: &HostRef, payload: CatalogProgressEvent<'_>) {
    if let Ok(val) = serde_json::to_value(payload) {
        app.emit("catalog-progress", val);
    }
}

/// Discover an artist's YouTube Music catalog, cross-check against Wikipedia
/// and the user's existing local folder, and return selectable items.
pub async fn discover_artist_catalog(
    app: HostRef,
    req: CatalogDiscoverRequest,
) -> AppResult<CatalogDiscoverResult> {
    let artist = req.artist.trim().to_string();
    if artist.is_empty() {
        return Err(AppError::Other("Please enter an artist name.".to_string()));
    }
    settings::sync_persisted_youtube_cookies(&app).await;

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "discovering",
            completed: 0,
            total: 3,
            current_key: None,
            current_title: &artist,
            item_kind: None,
            item_status: None,
            message: "Loading artist index & state…",
        },
    );

    let state_dir = default_state_dir(Some(&app));
    let artist_slug = slug(&artist);
    let state_path = state_dir.join(format!("{artist_slug}.json"));
    let index_path = state_dir.join(format!("{artist_slug}-ytm-index.json"));
    let state = load_artist_state(&state_path).await;
    let artist_folder =
        resolve_artist_folder(&app, &artist, req.artist_folder.as_deref(), &state).await?;

    let max_age_secs = (req.index_age_days.unwrap_or(7) as f64) * 86400.0;
    let mut cached = read_cached_index(&index_path).await;
    if let Some(ref idx) = cached {
        if !idx.artist.eq_ignore_ascii_case(&artist) {
            cached = None;
        }
    }

    let requested_ch_raw = req
        .ytm_channel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            cached
                .as_ref()
                .and_then(|c| c.channel_browse_id.clone())
        });
    let channel_id = match requested_ch_raw.as_deref() {
        Some(raw) => resolve_channel_argument(&app, raw).await,
        None => None,
    };
    if req
        .ytm_channel
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        && channel_id.is_none()
    {
        return Err(AppError::Other(format!(
            "Could not resolve YouTube channel '{}' to a UC channel ID.",
            req.ytm_channel.as_deref().unwrap_or("")
        )));
    }

    let incomplete_keys = cached
        .as_ref()
        .map(ytm_index::missing_playlist_keys)
        .unwrap_or_default();
    let needs_rebuild = req.refresh_index
        || cached
            .as_ref()
            .map(|idx| !is_fresh(idx, max_age_secs))
            .unwrap_or(true)
        || !incomplete_keys.is_empty()
        || channel_id
            .as_deref()
            .zip(cached.as_ref().and_then(|c| c.channel_browse_id.as_deref()))
            .map(|(want, got)| want != got)
            .unwrap_or(channel_id.is_some() && cached.as_ref().and_then(|c| c.channel_browse_id.as_ref()).is_none());

    let (mut index, used_cached) = if !needs_rebuild {
        (cached.unwrap(), true)
    } else {
        emit_progress(
            &app,
            CatalogProgressEvent {
                phase: "indexing",
                completed: 1,
                total: 3,
                current_key: None,
                current_title: &artist,
                item_kind: None,
                item_status: None,
                message: "Querying YouTube Music InnerTube catalog…",
            },
        );
        let client = YtmClient::try_load(Some(&app), None).await?;
        let idx = ytm_index::build_index(&client, &artist, channel_id.as_deref()).await?;
        let _ = save_cached_index(&index_path, &idx).await;
        (idx, false)
    };

    // Prefetch release members if possible so Singles already on albums are accurately flagged
    let album_member_keys: Vec<String> = index
        .albums
        .iter()
        .filter(|(k, r)| r.release_type != "single" && !index.members.contains_key(*k))
        .map(|(k, _)| k.clone())
        .collect();
    if !album_member_keys.is_empty() {
        if let Ok(client) = YtmClient::try_load(Some(&app), None).await {
            let _ = refresh_release_members(&client, &mut index, &album_member_keys).await;
            let _ = save_cached_index(&index_path, &index).await;
        }
    }

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "wiki",
            completed: 2,
            total: 3,
            current_key: None,
            current_title: &artist,
            item_kind: None,
            item_status: None,
            message: "Checking Wikipedia reference & local artist library…",
        },
    );

    let (wiki_albums, wiki_singles, wiki_summary): (Vec<WikiEntry>, Vec<WikiEntry>, String) =
        match wiki::load_or_fetch_discography(&artist, &state_dir).await {
            Ok((wa, ws)) => {
                let sum = format!(
                    "Wikipedia reference: {} release(s), {} single(s)",
                    wa.len(),
                    ws.len()
                );
                (wa, ws, sum)
            }
            Err(e) => (
                Vec::new(),
                Vec::new(),
                format!("Wikipedia unavailable ({e}); using full YTM catalog"),
            ),
        };

    let wiki_album_keys: HashSet<String> = wiki_albums
        .iter()
        .filter(|w| !is_dub_release(&w.title) && !is_rerelease(&w.title))
        .map(|w| album_index_key(&w.title, &artist))
        .collect();
    let wiki_single_keys: HashSet<String> = wiki_singles
        .iter()
        .filter(|w| !is_dub_release(&w.title) && !is_rerelease(&w.title))
        .map(|w| normkey(&w.title, &artist))
        .collect();

    let wiki_albums_matched_any = index
        .albums
        .iter()
        .any(|(k, r)| r.release_type != "single" && !is_dub_release(&r.title) && !is_rerelease(&r.title) && wiki_album_keys.contains(k));
    let wiki_singles_matched_any = index
        .albums
        .iter()
        .any(|(k, r)| r.release_type == "single" && !is_dub_release(&r.title) && !is_rerelease(&r.title) && wiki_single_keys.contains(k));

    let disk_album_titles = if artist_folder.is_dir() {
        scan_disk_album_titles(&app, &artist_folder).await
    } else {
        HashSet::new()
    };
    let member_title_map = build_member_title_map(&index);
    let member_vid_map: HashMap<String, (String, String)> = {
        let mut m = HashMap::new();
        for (rkey, rows) in &index.members {
            if let Some(rel) = index.albums.get(rkey) {
                if rel.release_type != "single" {
                    let rt = if rel.release_type.is_empty() { "album" } else { rel.release_type.as_str() };
                    for row in rows {
                        if let Some(vid) = row.video_id.as_deref() {
                            m.entry(vid.to_string())
                                .or_insert_with(|| (rt.to_string(), rel.title.clone()));
                        }
                    }
                }
            }
        }
        m
    };

    let mut albums_out = Vec::new();
    let mut singles_out = Vec::new();

    let disk_scan_root = artist_folder.clone();
    let disk_scan_artist = artist.clone();
    let existing_disk = tokio::task::spawn_blocking(move || {
        scan_existing_disk_catalog(&disk_scan_root, &disk_scan_artist)
    })
    .await
    .unwrap_or_else(|_| ExistingDiskCatalog {
        singles: Vec::new(),
        albums: HashMap::new(),
    });

    for (key, rel) in &index.albums {
        let title = rel.title.trim().to_string();
        if title.is_empty() {
            continue;
        }
        let is_dub_re = is_dub_release(&title) || is_rerelease(&title);
        if rel.release_type == "single" {
            let wiki_matched = wiki_single_keys.contains(key);
            let st_rec = state.singles.get(&title);
            let mut status = st_rec
                .map(|r| r.status.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "pending".to_string());
            let mut disk_loc = st_rec
                .map(|r| r.file.clone())
                .filter(|f| is_safe_rel_path(f) && artist_folder.join("SINGLES").join(f).exists());
            let mut err_msg = st_rec.and_then(|r| r.error.clone());

            if status == "downloaded" && disk_loc.is_none() {
                status = "pending".to_string();
            }
            if status == "pending" || status == "failed" || status == "unresolved" {
                let vid_hit = rel
                    .video_id
                    .as_deref()
                    .and_then(|vid| member_vid_map.get(vid));
                let nk_title = normkey(&title, "");
                let title_hit = member_title_map.get(&nk_title);
                if let Some((_rt, album_title)) = vid_hit.or(title_hit) {
                    status = "album_track".to_string();
                    disk_loc = Some(format!("In {album_title}"));
                    err_msg = None;
                } else if disk_album_titles.contains(&nk_title) {
                    status = "album_track".to_string();
                    disk_loc = Some("Already in an album folder".to_string());
                    err_msg = None;
                } else if !nk_title.is_empty() {
                    if let Some((_, fname)) = existing_disk
                        .singles
                        .iter()
                        .find(|(stem_nk, _)| stem_nk.contains(&nk_title))
                    {
                        status = "on_disk".to_string();
                        disk_loc = Some(fname.clone());
                        err_msg = None;
                    }
                }
            }

            let recommended = !is_dub_re
                && (!wiki_singles_matched_any || wiki_matched)
                && matches!(status.as_str(), "pending" | "failed" | "unresolved");

            singles_out.push(CatalogItem {
                key: key.clone(),
                kind: "single".to_string(),
                title,
                year: rel.year.clone(),
                playlist_id: rel.playlist_id.clone(),
                video_id: rel.video_id.clone(),
                explicit: rel.explicit,
                track_count: 1,
                status,
                disk_location: disk_loc,
                wiki_matched,
                is_dub_or_reissue: is_dub_re,
                recommended,
                error: err_msg,
            });
        } else {
            let kind = if rel.release_type == "ep" {
                "ep".to_string()
            } else {
                "album".to_string()
            };
            let wiki_matched = wiki_album_keys.contains(key);
            let st_rec = state.albums.get(&title);
            let mut status = st_rec
                .map(|r| r.status.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "pending".to_string());
            let mut disk_loc = st_rec
                .map(|r| r.folder.clone())
                .filter(|f| is_safe_rel_path(f) && artist_folder.join(f).is_dir());
            let mut err_msg = st_rec.and_then(|r| r.error.clone());

            if status == "downloaded" && disk_loc.is_none() {
                status = "pending".to_string();
            }
            if status == "pending" || status == "failed" || status == "unresolved" {
                let want = album_key(&title, &artist);
                if let Some(rel_dir) = existing_disk.albums.get(&want) {
                    status = "on_disk".to_string();
                    disk_loc = Some(rel_dir.clone());
                    err_msg = None;
                }
            }
            let track_count = index.members.get(key).map(|v| v.len()).unwrap_or(0);
            let recommended = !is_dub_re
                && (!wiki_albums_matched_any || wiki_matched)
                && matches!(status.as_str(), "pending" | "failed" | "unresolved");

            albums_out.push(CatalogItem {
                key: key.clone(),
                kind,
                title,
                year: rel.year.clone(),
                playlist_id: rel.playlist_id.clone(),
                video_id: rel.video_id.clone(),
                explicit: rel.explicit,
                track_count,
                status,
                disk_location: disk_loc,
                wiki_matched,
                is_dub_or_reissue: is_dub_re,
                recommended,
                error: err_msg,
            });
        }
    }

    albums_out.sort_by(|a, b| a.year.cmp(&b.year).then_with(|| a.title.cmp(&b.title)));
    singles_out.sort_by(|a, b| a.year.cmp(&b.year).then_with(|| a.title.cmp(&b.title)));

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "ready",
            completed: 3,
            total: 3,
            current_key: None,
            current_title: &artist,
            item_kind: None,
            item_status: None,
            message: "Catalog ready.",
        },
    );

    let index_warning = release_id_warning(&index);
    let display_artist = if index.artist_name.is_empty() {
        artist.clone()
    } else {
        index.artist_name.clone()
    };

    Ok(CatalogDiscoverResult {
        artist,
        display_artist,
        artist_folder: artist_folder.to_string_lossy().into_owned(),
        channel_id: index.channel_browse_id,
        channel_name: index.channel_name,
        used_cached_index: used_cached,
        index_warning,
        wiki_summary,
        albums: albums_out,
        singles: singles_out,
    })
}

pub fn cancel_artist_catalog(app: &HostRef) -> bool {
    let mut guard = ACTIVE_CATALOG.lock().unwrap();
    if let Some((ref token, ref track_ids)) = *guard {
        token.cancel();
        let registry = app.registry();
        for tid in track_ids {
            registry.cancel_track(tid);
        }
        *guard = None;
        return true;
    }
    false
}

fn register_catalog_token(token: CancellationToken) {
    *ACTIVE_CATALOG.lock().unwrap() = Some((token, Vec::new()));
}

fn register_catalog_track(track_id: &str) {
    if let Some((_, ref mut ids)) = *ACTIVE_CATALOG.lock().unwrap() {
        ids.push(track_id.to_string());
    }
}

fn clear_catalog_token() {
    *ACTIVE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

struct CatalogTokenGuard;

impl Drop for CatalogTokenGuard {
    fn drop(&mut self) {
        clear_catalog_token();
    }
}

async fn fix_album_year_and_tags(
    app: &HostRef,
    folder: PathBuf,
    year: &str,
    title: &str,
) -> PathBuf {
    if year.trim().is_empty() {
        return folder;
    }
    let clean_name = sanitize_filename(title);
    let target = folder
        .parent()
        .map(|p| p.join(format!("{year} - {clean_name}")))
        .unwrap_or_else(|| folder.clone());
    let mut current = folder;
    if current != target && !target.exists() && tokio::fs::rename(&current, &target).await.is_ok() {
        current = target;
    }
    for file in collect_audio_files_shallow(&current) {
        if let Ok(tags) = probe_audio_tags(app, &file).await {
            if probe_tag_value(&tags, "date").as_deref() != Some(year) {
                let _ = retag_file(
                    app.clone(),
                    file,
                    vec![("date".to_string(), year.to_string())],
                )
                .await;
            }
        }
    }
    current
}

/// Download selected albums, EPs, and singles for an artist catalog directly into
/// `<artist_folder>` with YTM credits, flat duplicate pruning, and incremental state.
pub async fn download_artist_catalog(
    app: HostRef,
    req: CatalogDownloadRequest,
) -> AppResult<CatalogDownloadResult> {
    settings::sync_persisted_youtube_cookies(&app).await;
    let artist = req.artist.trim().to_string();
    let root = PathBuf::from(req.artist_folder.trim());
    tokio::fs::create_dir_all(&root).await?;

    let token = CancellationToken::new();
    register_catalog_token(token.clone());
    let _catalog_guard = CatalogTokenGuard;

    let state_dir = default_state_dir(Some(&app));
    let artist_slug = slug(&artist);
    let state_path = state_dir.join(format!("{artist_slug}.json"));
    let index_path = state_dir.join(format!("{artist_slug}-ytm-index.json"));

    let mut state = load_artist_state(&state_path).await;
    state.root = Some(root.to_string_lossy().into_owned());
    let mut index = read_cached_index(&index_path)
        .await
        .ok_or_else(|| AppError::Other("YTM artist index cache missing; run Discover first.".to_string()))?;

    let display_artist = req
        .display_artist
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            (!index.artist_name.is_empty()).then_some(index.artist_name.as_str())
        })
        .unwrap_or(&artist)
        .to_string();

    // Refresh release members for selected albums and recompute flat dedupe
    let ytm_client = YtmClient::try_load(Some(&app), None).await.ok();
    if let Some(ref client) = ytm_client {
        let _ = refresh_release_members(client, &mut index, &req.selected_album_keys).await;
    }
    let _ = prune_duplicate_members(ytm_client.as_ref(), &mut index, &artist, false).await;
    let _ = save_cached_index(&index_path, &index).await;

    let disk_album_titles = scan_disk_album_titles(&app, &root).await;
    let selected_album_set: HashSet<String> = req.selected_album_keys.iter().cloned().collect();
    let member_title_map = build_member_title_map(&index);

    let concurrency = settings::resolve_batch_concurrency(&app, req.concurrency)
        .await
        .max(1)
        .min(DEFAULT_BATCH_CONCURRENCY.max(8));
    let embed_id3_tags = req.embed_id3_tags.unwrap_or(true);
    let auto_fix_year = req.auto_fix_year.unwrap_or(true);

    let total_items = req.selected_album_keys.len() + req.selected_single_keys.len();
    let mut completed_items = 0usize;
    let mut albums_downloaded = 0usize;
    let mut albums_skipped = 0usize;
    let mut albums_failed = 0usize;
    let mut singles_downloaded = 0usize;
    let mut singles_skipped = 0usize;
    let mut singles_failed = 0usize;
    let mut outcomes = Vec::new();

    // 1. Download selected Albums & EPs
    for rel_key in &req.selected_album_keys {
        if token.is_cancelled() {
            break;
        }
        let Some(rel) = index.albums.get(rel_key).cloned() else {
            continue;
        };
        let rtype = if rel.release_type == "ep" { "ep" } else { "album" };
        let album_root = if rtype == "ep" { root.join("EP") } else { root.clone() };
        let _ = tokio::fs::create_dir_all(&album_root).await;

        emit_progress(
            &app,
            CatalogProgressEvent {
                phase: "downloading",
                completed: completed_items,
                total: total_items,
                current_key: Some(rel_key),
                current_title: &rel.title,
                item_kind: Some(rtype),
                item_status: Some("downloading"),
                message: &format!("Analyzing {} '{}'…", rtype.to_uppercase(), rel.title),
            },
        );

        if let Some(existing) = find_existing_album(&root, &rel.title, &artist) {
            let final_dir = if auto_fix_year {
                fix_album_year_and_tags(&app, existing, &rel.year, &rel.title).await
            } else {
                existing
            };
            let rel_folder = final_dir
                .strip_prefix(&root)
                .unwrap_or(&final_dir)
                .to_string_lossy()
                .replace('\\', "/");
            state.albums.insert(
                rel.title.clone(),
                AlbumStateRecord {
                    status: "downloaded".into(),
                    year: rel.year.clone(),
                    release_type: rtype.into(),
                    folder: rel_folder.clone(),
                    playlist: rel.playlist_id.clone().unwrap_or_default(),
                    release_key: rel_key.clone(),
                    explicit: Some(rel.explicit),
                    error: None,
                },
            );
            let _ = save_artist_state(&state_path, &state).await;
            albums_skipped += 1;
            completed_items += 1;
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: "on_disk".into(),
                location: Some(rel_folder),
                error: None,
            });
            continue;
        }

        let mut playlist_id = rel.playlist_id.clone();
        if playlist_id.is_none() && !rel.browse_id.is_empty() {
            if let Some(ref client) = ytm_client {
                if let Some((pid, _, _)) = ytm_index::album_playlist(client, &rel.browse_id).await {
                    playlist_id = Some(pid);
                }
            }
        }
        let Some(pid) = playlist_id else {
            albums_failed += 1;
            completed_items += 1;
            let msg = "No playlist ID found for release".to_string();
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: "failed".into(),
                location: None,
                error: Some(msg),
            });
            continue;
        };

        // Compute flat duplicate exclusions + credits for this album
        let mut exclude_vids: Vec<String> = Vec::new();
        if let Some(excluded_rows) = index.excluded_members.get(rel_key) {
            for val in excluded_rows {
                let row_opt = val
                    .get("row")
                    .and_then(|r| serde_json::from_value::<ytm_index::YtmMemberRow>(r.clone()).ok())
                    .or_else(|| serde_json::from_value::<ytm_index::YtmMemberRow>(val.clone()).ok());
                if let Some(row) = row_opt {
                    let owner_key = row
                        .owner_key
                        .as_deref()
                        .and_then(|ok| index.track_owners.get(ok))
                        .map(|o| o.key.as_str());
                    let on_disk = disk_album_titles.contains(&normkey(&row.title, ""));
                    if owner_key.map(|k| selected_album_set.contains(k)).unwrap_or(false) || on_disk {
                        if let Some(vid) = row.video_id {
                            if !exclude_vids.contains(&vid) {
                                exclude_vids.push(vid);
                            }
                        }
                    }
                }
            }
        }
        let members = index.members.get(rel_key).cloned().unwrap_or_default();
        for m in &members {
            if disk_album_titles.contains(&normkey(&m.title, "")) {
                if let Some(ref vid) = m.video_id {
                    if !exclude_vids.contains(vid) {
                        exclude_vids.push(vid.clone());
                    }
                }
            }
        }

        let exclude_set: HashSet<&str> = exclude_vids.iter().map(String::as_str).collect();
        let mut ytm_credits: Vec<String> = Vec::new();
        let mut track_tags: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for m in &members {
            let vid_str = m.video_id.as_deref().unwrap_or("");
            if !vid_str.is_empty() && exclude_set.contains(vid_str) {
                continue;
            }
            let key = if !vid_str.is_empty() { vid_str } else { m.title.as_str() };
            if !key.is_empty() {
                track_tags.insert(
                    key.to_string(),
                    vec![
                        ("explicit".into(), if m.explicit { "1" } else { "0" }.into()),
                        ("itunesadvisory".into(), if m.explicit { "1" } else { "0" }.into()),
                    ],
                );
            }
            let member_artist = if !m.artist.is_empty() {
                m.artist.as_str()
            } else {
                index
                    .videos
                    .get(vid_str)
                    .map(|v| v.artist.as_str())
                    .unwrap_or("")
            };
            for part in split_unlinked_artists(member_artist) {
                if !ytm_credits.iter().any(|c| c.eq_ignore_ascii_case(&part)) {
                    ytm_credits.push(part);
                }
            }
        }

        let hints = vec![display_artist.clone(), artist.clone()];
        let pl_url = format!("https://music.youtube.com/playlist?list={pid}");
        let analysis = match analyze_with_hints_exclusions_and_credits(
            app.clone(),
            pl_url,
            &hints,
            &exclude_vids,
            &ytm_credits,
        )
        .await
        {
            Ok(a) => a,
            Err(e) => {
                albums_failed += 1;
                completed_items += 1;
                let msg = e.to_string();
                state.albums.insert(
                    rel.title.clone(),
                    AlbumStateRecord {
                        status: "failed".into(),
                        year: rel.year.clone(),
                        release_type: rtype.into(),
                        playlist: pid.clone(),
                        release_key: rel_key.clone(),
                        error: Some(msg.clone()),
                        ..Default::default()
                    },
                );
                let _ = save_artist_state(&state_path, &state).await;
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "failed".into(),
                    location: None,
                    error: Some(msg),
                });
                continue;
            }
        };

        let mut tracks = match analysis {
            crate::AnalyzeResult::Playlist { tracks, .. } => tracks,
            crate::AnalyzeResult::Track { track } => vec![track],
        };
        if tracks.is_empty() {
            albums_skipped += 1;
            completed_items += 1;
            continue;
        }
        for t in &mut tracks {
            register_catalog_track(&t.id);
        }

        let mut extra_tags = vec![
            ("release_type".to_string(), rtype.to_string()),
            ("musicbrainz_albumtype".to_string(), rtype.to_string()),
            ("explicit".to_string(), if rel.explicit { "1" } else { "0" }.to_string()),
            ("itunesadvisory".to_string(), if rel.explicit { "1" } else { "0" }.to_string()),
        ];
        if !rel.year.is_empty() {
            extra_tags.push(("date".to_string(), rel.year.clone()));
        }

        let folder_label = if rel.year.is_empty() {
            sanitize_filename(&rel.title)
        } else {
            format!("{} - {}", rel.year, sanitize_filename(&rel.title))
        };
        let target_dir = album_root.join(&folder_label);
        let work_dir = match tempfile::Builder::new()
            .prefix(".download-")
            .tempdir_in(&album_root)
        {
            Ok(d) => d,
            Err(e) => {
                albums_failed += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "failed".into(),
                    location: None,
                    error: Some(e.to_string()),
                });
                continue;
            }
        };

        let sem = Arc::new(Semaphore::new(concurrency));
        let mut join_set = tokio::task::JoinSet::new();
        let total_tracks = tracks.len();
        let worker_share = concurrency.min(total_tracks.max(1)).max(1);
        for track in tracks {
            let app_c = app.clone();
            let permit = sem.clone().acquire_owned().await.unwrap();
            let opts = DownloadTrackArgs {
                format: req.format.clone(),
                bitrate: req.bitrate.clone(),
                sample_rate: req.sample_rate.clone(),
                video_quality: req.video_quality.clone(),
                ytdlp_clients: Some("web_music".to_string()),
                naming_pattern: "number_title".to_string(),
                embed_id3_tags,
                album_folder: None,
                folder_naming_pattern: None,
                is_album: true,
                album_name: Some(rel.title.clone()),
                extra_tags: extra_tags.clone(),
                track_tags: track_tags.clone(),
                output_dir_override: Some(work_dir.path().to_path_buf()),
                worker_share: Some(worker_share),
            };
            let tok_c = token.clone();
            join_set.spawn(async move {
                let _permit = permit;
                if tok_c.is_cancelled() {
                    return Err(AppError::Cancelled);
                }
                download_track(app_c, track, opts).await
            });
        }

        let mut ok_count = 0usize;
        let mut last_err: Option<String> = None;
        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(_)) => ok_count += 1,
                Ok(Err(e)) => last_err = Some(e.to_string()),
                Err(e) => last_err = Some(e.to_string()),
            }
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some("downloading"),
                    message: &format!(
                        "{}: {ok_count}/{total_tracks} track(s) done",
                        rel.title
                    ),
                },
            );
        }

        let downloaded_files = collect_audio_files_shallow(work_dir.path());
        if !token.is_cancelled() && !downloaded_files.is_empty() {
            if target_dir.exists() || tokio::fs::rename(work_dir.path(), &target_dir).await.is_err() {
                let _ = tokio::fs::create_dir_all(&target_dir).await;
                for f in downloaded_files {
                    if let Some(name) = f.file_name() {
                        let dest = target_dir.join(name);
                        if !dest.exists() {
                            let _ = tokio::fs::rename(&f, &dest).await;
                        }
                    }
                }
            }
            let final_dir = if auto_fix_year {
                fix_album_year_and_tags(&app, target_dir.clone(), &rel.year, &rel.title).await
            } else {
                target_dir.clone()
            };
            let rel_folder = final_dir
                .strip_prefix(&root)
                .unwrap_or(&final_dir)
                .to_string_lossy()
                .replace('\\', "/");
            if ok_count == total_tracks {
                state.albums.insert(
                    rel.title.clone(),
                    AlbumStateRecord {
                        status: "downloaded".into(),
                        year: rel.year.clone(),
                        release_type: rtype.into(),
                        folder: rel_folder.clone(),
                        playlist: pid,
                        release_key: rel_key.clone(),
                        explicit: Some(rel.explicit),
                        error: None,
                    },
                );
                let _ = save_artist_state(&state_path, &state).await;
                albums_downloaded += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "downloaded".into(),
                    location: Some(rel_folder),
                    error: None,
                });
            } else {
                let failed_count = total_tracks.saturating_sub(ok_count);
                let err_str = format!(
                    "Partial download ({failed_count}/{total_tracks} track(s) failed){}",
                    last_err
                        .as_deref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                );
                state.albums.insert(
                    rel.title.clone(),
                    AlbumStateRecord {
                        status: "failed".into(),
                        year: rel.year.clone(),
                        release_type: rtype.into(),
                        folder: rel_folder.clone(),
                        playlist: pid,
                        release_key: rel_key.clone(),
                        explicit: Some(rel.explicit),
                        error: Some(err_str.clone()),
                    },
                );
                let _ = save_artist_state(&state_path, &state).await;
                albums_failed += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "failed".into(),
                    location: Some(rel_folder),
                    error: Some(err_str),
                });
            }
        } else {
            albums_failed += 1;
            completed_items += 1;
            let err_str = last_err.unwrap_or_else(|| "Download failed".to_string());
            state.albums.insert(
                rel.title.clone(),
                AlbumStateRecord {
                    status: if token.is_cancelled() { "cancelled" } else { "failed" }.into(),
                    year: rel.year.clone(),
                    release_type: rtype.into(),
                    playlist: pid,
                    release_key: rel_key.clone(),
                    error: Some(err_str.clone()),
                    ..Default::default()
                },
            );
            let _ = save_artist_state(&state_path, &state).await;
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: if token.is_cancelled() { "cancelled" } else { "failed" }.into(),
                location: None,
                error: Some(err_str),
            });
        }
    }

    // 2. Download selected Singles (filtering duplicates that belong to albums)
    if !token.is_cancelled() && !req.selected_single_keys.is_empty() {
        let singles_dir = root.join("SINGLES");
        let _ = tokio::fs::create_dir_all(&singles_dir).await;
        let updated_disk_titles = scan_disk_album_titles(&app, &root).await;

        let sem = Arc::new(Semaphore::new(concurrency));
        let mut single_tasks = tokio::task::JoinSet::new();

        for single_key in &req.selected_single_keys {
            if token.is_cancelled() {
                break;
            }
            let Some(rel) = index.albums.get(single_key).cloned() else {
                continue;
            };
            let title = rel.title.clone();

            // Skip singles already belonging to an album
            if member_title_map.contains_key(&normkey(&title, ""))
                || updated_disk_titles.contains(&normkey(&title, ""))
            {
                singles_skipped += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "album_track".into(),
                    location: None,
                    error: None,
                });
                continue;
            }
            if let Some(existing) = find_existing_single(&root, &title) {
                let fname = existing
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                singles_skipped += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "on_disk".into(),
                    location: Some(fname),
                    error: None,
                });
                continue;
            }

            let Some(vid) = rel
                .video_id
                .clone()
                .or_else(|| index.tracks.get(single_key).map(|t| t.video_id.clone()))
            else {
                singles_failed += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "unresolved".into(),
                    location: None,
                    error: Some("No video ID in index".into()),
                });
                continue;
            };

            let raw_credit = index
                .videos
                .get(&vid)
                .map(|v| v.artist.clone())
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| display_artist.clone());
            let mut ytm_credits = split_unlinked_artists(&raw_credit);
            for feat in crate::youtube::featured_from_title(&title) {
                crate::youtube::push_unique_credit(&mut ytm_credits, feat);
            }

            let app_c = app.clone();
            let tok_c = token.clone();
            let permit = sem.clone().acquire_owned().await.unwrap();
            let s_key = single_key.clone();
            let disp_art = display_artist.clone();
            let art_c = artist.clone();
            let req_c = req.clone();
            let singles_dir_c = singles_dir.clone();

            single_tasks.spawn(async move {
                let _permit = permit;
                if tok_c.is_cancelled() {
                    return (s_key, title, rel.explicit, Err(AppError::Cancelled));
                }
                let url = format!("https://music.youtube.com/watch?v={vid}");
                let hints = vec![disp_art.clone(), art_c];
                let analysis = match analyze_with_hints_exclusions_and_credits(
                    app_c.clone(),
                    url.clone(),
                    &hints,
                    &[],
                    &ytm_credits,
                )
                .await
                {
                    Ok(a) => a,
                    Err(e) => return (s_key, title, rel.explicit, Err(e)),
                };
                let track = match analysis {
                    crate::AnalyzeResult::Track { track } => track,
                    crate::AnalyzeResult::Playlist { mut tracks, .. } => {
                        if tracks.is_empty() {
                            return (
                                s_key,
                                title,
                                rel.explicit,
                                Err(AppError::Other("Empty result".into())),
                            );
                        }
                        tracks.remove(0)
                    }
                };
                if tok_c.is_cancelled() {
                    return (s_key, title, rel.explicit, Err(AppError::Cancelled));
                }
                register_catalog_track(&track.id);
                if tok_c.is_cancelled() {
                    return (s_key, title, rel.explicit, Err(AppError::Cancelled));
                }
                let work = match tempfile::Builder::new()
                    .prefix(".download-")
                    .tempdir_in(&singles_dir_c)
                {
                    Ok(w) => w,
                    Err(e) => return (s_key, title, rel.explicit, Err(AppError::from(e))),
                };
                let extra_tags = vec![
                    ("release_type".into(), "single".into()),
                    ("musicbrainz_albumtype".into(), "single".into()),
                    ("album".into(), title.clone()),
                    ("explicit".into(), if rel.explicit { "1" } else { "0" }.into()),
                    ("itunesadvisory".into(), if rel.explicit { "1" } else { "0" }.into()),
                ];
                let opts = DownloadTrackArgs {
                    format: req_c.format.clone(),
                    bitrate: req_c.bitrate.clone(),
                    sample_rate: req_c.sample_rate.clone(),
                    video_quality: req_c.video_quality.clone(),
                    ytdlp_clients: Some("web_music".into()),
                    naming_pattern: "artist_title".into(),
                    embed_id3_tags: req_c.embed_id3_tags.unwrap_or(true),
                    album_folder: None,
                    folder_naming_pattern: None,
                    is_album: false,
                    album_name: None,
                    extra_tags,
                    track_tags: HashMap::new(),
                    output_dir_override: Some(work.path().to_path_buf()),
                    worker_share: Some(concurrency),
                };
                match download_track(app_c.clone(), track.clone(), opts).await {
                    Ok(out_path) => {
                        let p = PathBuf::from(&out_path);
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or(&req_c.format);
                        let tagged_artist = probe_audio_tags(&app_c, &p)
                            .await
                            .ok()
                            .and_then(|tags| probe_tag_value(&tags, "artist"))
                            .unwrap_or(disp_art);
                        let suffix = if rel.explicit { " (Explicit)" } else { "" };
                        let final_name = format!(
                            "{} - {}{}.{}",
                            sanitize_filename(&tagged_artist),
                            sanitize_filename(&title),
                            suffix,
                            ext
                        );
                        let dest_file = singles_dir_c.join(&final_name);
                        if !dest_file.exists() {
                            if let Err(e) = tokio::fs::rename(&p, &dest_file).await {
                                return (s_key, title, rel.explicit, Err(AppError::from(e)));
                            }
                        }
                        (s_key, title, rel.explicit, Ok((url, vid, final_name)))
                    }
                    Err(e) => (s_key, title, rel.explicit, Err(e)),
                }
            });
        }

        while let Some(res) = single_tasks.join_next().await {
            if let Ok((s_key, title, explicit, outcome)) = res {
                completed_items += 1;
                let item_status_label = match &outcome {
                    Ok(_) => "downloaded",
                    Err(_) if token.is_cancelled() => "cancelled",
                    Err(_) => "failed",
                };
                match outcome {
                    Ok((url, vid, final_name)) => {
                        singles_downloaded += 1;
                        state.singles.insert(
                            title.clone(),
                            SingleStateRecord {
                                status: "downloaded".into(),
                                file: final_name.clone(),
                                url,
                                release_type: "single".into(),
                                explicit: Some(explicit),
                                meta: Some(SingleStateMeta {
                                    video_id: Some(vid),
                                    explicit: Some(explicit),
                                    from_index: Some(true),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            },
                        );
                        let _ = save_artist_state(&state_path, &state).await;
                        outcomes.push(CatalogItemOutcome {
                            key: s_key.clone(),
                            title: title.clone(),
                            kind: "single".into(),
                            status: "downloaded".into(),
                            location: Some(final_name),
                            error: None,
                        });
                    }
                    Err(e) => {
                        singles_failed += 1;
                        let err_msg = e.to_string();
                        state.singles.insert(
                            title.clone(),
                            SingleStateRecord {
                                status: if token.is_cancelled() { "cancelled" } else { "failed" }.into(),
                                error: Some(err_msg.clone()),
                                ..Default::default()
                            },
                        );
                        let _ = save_artist_state(&state_path, &state).await;
                        outcomes.push(CatalogItemOutcome {
                            key: s_key.clone(),
                            title: title.clone(),
                            kind: "single".into(),
                            status: if token.is_cancelled() { "cancelled" } else { "failed" }.into(),
                            location: None,
                            error: Some(err_msg),
                        });
                    }
                }
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(&s_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some(item_status_label),
                        message: &format!("Singles progress: {completed_items}/{total_items}"),
                    },
                );
            }
        }
    }

    let cancelled = token.is_cancelled();
    clear_catalog_token();

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: if cancelled { "cancelled" } else { "done" },
            completed: total_items,
            total: total_items,
            current_key: None,
            current_title: &display_artist,
            item_kind: None,
            item_status: None,
            message: if cancelled {
                "Catalog download cancelled."
            } else {
                "Catalog download complete."
            },
        },
    );

    Ok(CatalogDownloadResult {
        artist,
        artist_folder: root.to_string_lossy().into_owned(),
        albums_downloaded,
        albums_skipped,
        albums_failed,
        singles_downloaded,
        singles_skipped,
        singles_failed,
        cancelled,
        outcomes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_filename_blocks_dot_segments_and_empty() {
        assert_eq!(sanitize_filename("."), "_");
        assert_eq!(sanitize_filename(".."), "_");
        assert_eq!(sanitize_filename("   "), "_");
        assert_eq!(sanitize_filename("A/B:C"), "A_B_C");
    }

    #[test]
    fn non_ascii_slug_and_normkey_do_not_collide_empty() {
        let s1 = slug("宇多田ヒカル");
        let s2 = slug("Анна");
        assert!(!s1.is_empty());
        assert!(!s2.is_empty());
        assert_ne!(s1, s2);
        assert!(!normkey("宇多田ヒカル", "").is_empty());
        assert_eq!(album_key("Artist - My Album (Deluxe)", "Artist"), "my album");
    }

    #[cfg(unix)]
    #[test]
    fn collect_audio_files_recursive_breaks_symlink_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let track = sub.join("song.opus");
        std::fs::write(&track, b"opus").unwrap();
        std::os::unix::fs::symlink(dir.path(), sub.join("loop")).unwrap();

        let found = collect_audio_files_recursive(dir.path());
        assert_eq!(found, vec![track]);
    }
}
