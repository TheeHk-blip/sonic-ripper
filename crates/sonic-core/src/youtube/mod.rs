mod cache;
mod cookies;
mod credits;
mod matching;
mod playlist;
#[cfg(test)]
mod tests;
mod url;

use ::url::Url;
use directories::ProjectDirs;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Semaphore;

use crate::analyze::AnalyzeProgress;
use crate::host::{emit, HostRef, ProcessEvent};
use crate::logger;
use crate::models::{ScrapedTrackItem, Track};

pub(crate) use cache::info_cache_dir;
pub use cache::set_info_cache_disabled;
pub(crate) use cookies::youtube_cookie_source;
pub use cookies::{set_cookies_from_browser, set_youtube_cookies};
pub(crate) use credits::{
    featured_from_title, is_inverted_or_alias_credit, is_non_performer_credit,
    is_placeholder_credit, performer_credits, performer_credits_with_ytm, push_unique_credit,
    role_lead_matches,
};
pub use matching::find_validated_audio_match;
pub(crate) use playlist::artist_from_uploader;
pub use playlist::{
    direct_search_tracks, enrich_track, resolve_youtube_playlist, resolve_youtube_playlist_flat,
    resolve_youtube_playlist_with_credits, resolve_youtube_url, resolve_youtube_url_with_credits,
    source_video_match,
};
pub use url::{looks_like_url, looks_like_youtube_link, looks_like_youtube_playlist};

use cache::*;
use cookies::*;
use credits::*;
use matching::*;
use url::*;

const DIRECT_SEARCH_LIMIT: u32 = 10;

#[derive(Debug, Clone)]
pub struct YoutubeMatch {
    pub video_id: String,
    pub url: String,
    pub duration: Option<u32>,
    pub thumbnail: Option<String>,
    pub title: Option<String>,
    pub uploader: Option<String>,
}

// Metadata lookups must use the same bundled Deno sidecar as downloads, not
// whatever runtime happens to be first on PATH.
pub(super) fn js_runtime_args(app: &HostRef) -> Vec<String> {
    match app.resolve_binary("sonic-deno") {
        Some(path) => vec![
            "--js-runtimes".to_string(),
            format!("deno:{}", path.to_string_lossy()),
        ],
        None => Vec::new(),
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub(crate) struct YtDlpFlatEntry {
    pub(crate) id: Option<String>,
    pub(crate) webpage_url: Option<String>,
    pub(crate) duration: Option<f64>,
    pub(crate) thumbnail: Option<String>,
    pub(crate) thumbnails: Option<Vec<YtThumb>>,
    pub(crate) title: Option<String>,
    pub(crate) uploader: Option<String>,
    pub(crate) playlist_title: Option<String>,
    pub(crate) playlist_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct YtThumb {
    pub(crate) url: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
}

pub(super) fn pick_best_thumbnail(
    thumbnails: &Option<Vec<YtThumb>>,
    fallback: &Option<String>,
) -> Option<String> {
    thumbnails
        .as_ref()
        .and_then(|thumbs| {
            thumbs
                .iter()
                // Largest first; at equal size prefer a non-WebP URL: YouTube
                // lists the same maxres frame as both .jpg and .webp, and WebP
                // does not embed in Opus (see download.rs [FIX #17]).
                .max_by_key(|t| {
                    (
                        t.width.unwrap_or(0) as u64 * t.height.unwrap_or(0) as u64,
                        !t.url.to_ascii_lowercase().contains("webp"),
                    )
                })
        })
        .map(|t| t.url.clone())
        .or_else(|| fallback.clone())
}

pub(super) fn best_thumbnail(entry: &YtDlpFlatEntry) -> Option<String> {
    pick_best_thumbnail(&entry.thumbnails, &entry.thumbnail)
}

pub(super) fn entry_to_match(entry: YtDlpFlatEntry) -> Option<YoutubeMatch> {
    let video_id = entry.id.clone()?;
    let url = entry
        .webpage_url
        .clone()
        .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={video_id}"));
    Some(YoutubeMatch {
        video_id,
        url,
        duration: entry.duration.map(|d| d.round() as u32),
        thumbnail: best_thumbnail(&entry),
        title: entry.title.clone(),
        uploader: entry.uploader.clone(),
    })
}

pub(super) async fn run_yt_dlp_search(
    app: &HostRef,
    engine: &str,
    query: &str,
    limit: u32,
) -> Vec<YtDlpFlatEntry> {
    let search_spec = format!("{engine}{limit}:{query}");

    let mut args = vec![
        "--flat-playlist".to_string(),
        "--dump-json".to_string(),
        "--no-warnings".to_string(),
    ];
    args.extend(cookie_args());
    args.push(search_spec);

    let output = match app.run_output("sonic-yt-dlp", args).await {
        Ok(o) => o,
        Err(e) => {
            logger::warn(format!("[YouTube] Failed to spawn yt-dlp sidecar: {e}"));
            return Vec::new();
        }
    };

    if !output.success {
        logger::warn(format!(
            "[YouTube] yt-dlp search exited non-zero for \"{query}\": {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<YtDlpFlatEntry>(line).ok())
        .collect()
}

pub(super) fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name).ok().is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

pub(super) fn innertube_enabled() -> bool {
    !env_flag_enabled("SONIC_DISABLE_INNERTUBE")
}

pub(super) fn innertube_parity_enabled() -> bool {
    env_flag_enabled("SONIC_INNERTUBE_PARITY")
}

pub(super) fn log_innertube_search_parity(
    query: &str,
    it_entries: &[YtDlpFlatEntry],
    yt_entries: &[YtDlpFlatEntry],
) {
    let it_ids: HashSet<&str> = it_entries
        .iter()
        .filter_map(|e| e.id.as_deref())
        .filter(|id| is_youtube_video_id(id))
        .collect();
    let yt_vids: Vec<&str> = yt_entries
        .iter()
        .filter_map(|e| e.id.as_deref())
        .filter(|id| is_youtube_video_id(id))
        .collect();
    let yt_ids: HashSet<&str> = yt_vids.iter().copied().collect();
    let overlap = it_ids.intersection(&yt_ids).count();
    let yt_top = yt_vids.first().copied().unwrap_or("-");
    let it_top = it_entries
        .first()
        .and_then(|e| e.id.as_deref())
        .unwrap_or("-");
    let yt_top_in_it = yt_vids.first().is_some_and(|id| it_ids.contains(id));
    logger::info(format!(
        "[InnerTube Parity] Search \"{query}\": it={} yt_vids={} (raw={}) overlap={} yt_top={yt_top} it_top={it_top} yt_top_in_it={yt_top_in_it}",
        it_entries.len(),
        yt_vids.len(),
        yt_entries.len(),
        overlap
    ));
}

pub(super) fn log_innertube_info_parity(
    video_id: &str,
    it: Option<&YtDlpFullEntry>,
    yt: Option<&YtDlpFullEntry>,
) {
    match (it, yt) {
        (Some(it), Some(yt)) => {
            let norm = |s: &Option<String>| s.as_deref().unwrap_or("").trim().to_ascii_lowercase();
            let title_match = norm(&it.title) == norm(&yt.title);
            let uploader_match = norm(&it.uploader) == norm(&yt.uploader);
            let album_match = norm(&it.album) == norm(&yt.album);
            let dur_diff = match (it.duration, yt.duration) {
                (Some(a), Some(b)) => Some((a - b).abs()),
                _ => None,
            };
            let dur_ok = dur_diff.is_some_and(|d| d <= 2.0);
            let year_match = it.release_year == yt.release_year;
            let status = if title_match && dur_ok && album_match {
                "MATCH"
            } else {
                "DIFF"
            };
            logger::info(format!(
                "[InnerTube Parity] Info {video_id} [{status}]: title={title_match} ({:?} vs {:?}) uploader={uploader_match} ({:?} vs {:?}) dur_diff={dur_diff:?} ({:?} vs {:?}) album={album_match} ({:?} vs {:?}) year={year_match} ({:?} vs {:?})",
                it.title, yt.title,
                it.uploader, yt.uploader,
                it.duration, yt.duration,
                it.album, yt.album,
                it.release_year, yt.release_year,
            ));
        }
        (None, Some(_)) => {
            logger::warn(format!(
                "[InnerTube Parity] Info {video_id} [IT_NONE]: InnerTube returned None, yt-dlp succeeded"
            ));
        }
        (Some(_), None) => {
            logger::info(format!(
                "[InnerTube Parity] Info {video_id} [YT_NONE]: InnerTube succeeded, yt-dlp returned None"
            ));
        }
        (None, None) => {
            logger::info(format!(
                "[InnerTube Parity] Info {video_id} [BOTH_NONE]: both failed"
            ));
        }
    }
}

pub(super) async fn run_yt_dlp_music_search_raw(
    app: &HostRef,
    query: &str,
    limit: u32,
) -> Vec<YtDlpFlatEntry> {
    let mut search_url = Url::parse("https://music.youtube.com/search")
        .expect("static YouTube Music search URL is always valid");
    search_url.query_pairs_mut().append_pair("q", query);
    let search_url = search_url.to_string();

    let mut args = vec![
        "--flat-playlist".to_string(),
        "--dump-json".to_string(),
        "--no-warnings".to_string(),
        "--playlist-end".to_string(),
        limit.to_string(),
    ];
    args.extend(cookie_args());
    args.push(search_url);

    let output = match app.run_output("sonic-yt-dlp", args).await {
        Ok(o) => o,
        Err(e) => {
            logger::warn(format!("[YouTube] Failed to spawn yt-dlp sidecar: {e}"));
            return Vec::new();
        }
    };

    if !output.success {
        logger::warn(format!(
            "[YouTube] yt-dlp music search exited non-zero for \"{query}\": {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<YtDlpFlatEntry>(line).ok())
        .collect()
}

pub(super) async fn run_yt_dlp_music_search(
    app: &HostRef,
    query: &str,
    limit: u32,
) -> Vec<YtDlpFlatEntry> {
    if innertube_enabled() {
        let client = crate::ytm_index::cached_matcher_client(Some(app)).await;
        if innertube_parity_enabled() {
            let (it_res, yt_entries) = tokio::join!(
                crate::ytm_index::search_music_innertube(&client, query, limit),
                run_yt_dlp_music_search_raw(app, query, limit),
            );
            let it_entries = it_res.unwrap_or_default();
            log_innertube_search_parity(query, &it_entries, &yt_entries);
            return yt_entries;
        }
        match crate::ytm_index::search_music_innertube(&client, query, limit).await {
            Ok(entries) if !entries.is_empty() => {
                logger::info(format!(
                    "[InnerTube] Music search \"{query}\" returned {} candidates",
                    entries.len()
                ));
                return entries;
            }
            Ok(_) => {
                logger::info(format!(
                    "[InnerTube] Music search \"{query}\" returned 0 candidates — falling back to yt-dlp"
                ));
            }
            Err(e) => {
                logger::warn(format!(
                    "[InnerTube] Music search \"{query}\" failed ({e}) — falling back to yt-dlp"
                ));
            }
        }
    }
    run_yt_dlp_music_search_raw(app, query, limit).await
}

pub(super) async fn run_yt_dlp_direct(app: &HostRef, video_url: &str) -> Vec<YtDlpFlatEntry> {
    let mut args = vec![
        "--flat-playlist".to_string(),
        "--dump-json".to_string(),
        "--no-warnings".to_string(),
    ];
    args.extend(cookie_args());
    args.push(video_url.to_string());

    let output = match app.run_output("sonic-yt-dlp", args).await {
        Ok(o) => o,
        Err(e) => {
            logger::warn(format!("[YouTube] Failed to spawn yt-dlp sidecar: {e}"));
            return Vec::new();
        }
    };

    if !output.success {
        logger::warn(format!(
            "[YouTube] yt-dlp direct resolve exited non-zero for \"{video_url}\": {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<YtDlpFlatEntry>(line).ok())
        .collect()
}

pub(super) async fn run_yt_dlp_streaming(
    app: &HostRef,
    mut args: Vec<String>,
    fallback_total: Option<u32>,
    has_second_phase: bool,
) -> Vec<YtDlpFlatEntry> {
    // Cookies inserted here (rather than by each caller) so both
    // `run_yt_dlp_search_streaming` and `run_yt_dlp_direct_streaming` get
    // them for free. Inserted before the trailing search-spec/URL
    // positional rather than appended after it, to stay well clear of any
    // argument-parsing ambiguity between options and positionals.
    let insert_at = args.len().saturating_sub(1);
    for (offset, arg) in cookie_args().into_iter().enumerate() {
        args.insert(insert_at + offset, arg);
    }

    let process = match app.spawn_stream("sonic-yt-dlp", args) {
        Ok(p) => p,
        Err(e) => {
            logger::warn(format!("[YouTube] Failed to spawn yt-dlp sidecar: {e}"));
            return Vec::new();
        }
    };
    let mut rx = process.events;
    let _child = process.child;

    let mut entries: Vec<YtDlpFlatEntry> = Vec::new();
    let mut total = fallback_total;
    let mut stderr_buf = String::new();
    let phase_multiplier = if has_second_phase { 2 } else { 1 };

    while let Some(event) = rx.recv().await {
        match event {
            ProcessEvent::Stdout(bytes) => {
                let line = String::from_utf8_lossy(&bytes);
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(entry) = serde_json::from_str::<YtDlpFlatEntry>(line) {
                    if let Some(count) = entry.playlist_count {
                        total = Some(count);
                    }
                    entries.push(entry);
                    let completed = entries.len() as u32;
                    let display_total = total.unwrap_or(completed).max(completed);
                    emit(
                        app,
                        "analyze-progress",
                        AnalyzeProgress {
                            completed,
                            total: display_total * phase_multiplier,
                        },
                    );
                }
            }
            ProcessEvent::Stderr(bytes) => {
                stderr_buf.push_str(&String::from_utf8_lossy(&bytes));
                stderr_buf.push('\n');
                const MAX_STREAM_STDERR: usize = 128 * 1024;
                if stderr_buf.len() > MAX_STREAM_STDERR {
                    let mut cut = stderr_buf.len() - MAX_STREAM_STDERR;
                    while cut < stderr_buf.len() && !stderr_buf.is_char_boundary(cut) {
                        cut += 1;
                    }
                    stderr_buf.drain(..cut);
                }
            }
            ProcessEvent::Error(e) => {
                logger::warn(format!("[YouTube] yt-dlp process error: {e}"));
            }
            ProcessEvent::Terminated(code) => {
                if code != Some(0) {
                    logger::warn(format!(
                        "[YouTube] yt-dlp exited with code {code:?}: {stderr_buf}"
                    ));
                }
                break;
            }
        }
    }

    entries
}

pub(super) async fn run_yt_dlp_search_streaming(
    app: &HostRef,
    query: &str,
    limit: u32,
) -> Vec<YtDlpFlatEntry> {
    let search_spec = format!("ytsearch{limit}:{query}");
    run_yt_dlp_streaming(
        app,
        vec![
            "--flat-playlist".to_string(),
            "--dump-json".to_string(),
            "--no-warnings".to_string(),
            search_spec,
        ],
        Some(limit),
        false, // no enrichment follows a disposable search
    )
    .await
}

pub(super) async fn run_yt_dlp_direct_streaming(
    app: &HostRef,
    video_url: &str,
) -> Vec<YtDlpFlatEntry> {
    run_yt_dlp_streaming(
        app,
        vec![
            "--flat-playlist".to_string(),
            "--dump-json".to_string(),
            "--no-warnings".to_string(),
            video_url.to_string(),
        ],
        None,
        true, // resolve_youtube_playlist always runs enrichment next
    )
    .await
}

// Fetch up to `limit` YouTube matches for a free-text query.
pub(super) async fn search_youtube_many(
    app: &HostRef,
    query: &str,
    limit: u32,
) -> Vec<YoutubeMatch> {
    run_yt_dlp_search(app, "ytsearch", query, limit)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect()
}

// Single best match (cached). Used by Spotify track enrichment.
pub(super) async fn search_youtube_raw(app: &HostRef, query: &str) -> Option<YoutubeMatch> {
    let cache_key = query.trim().to_lowercase();

    {
        let cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get(&cache_key) {
            let ttl = if entry.value.is_some() {
                CACHE_TTL
            } else {
                NEGATIVE_CACHE_TTL
            };
            if entry.inserted_at.elapsed() < ttl {
                return entry.value.clone();
            }
        }
    }

    let matched = search_youtube_many(app, query, 1).await.into_iter().next();

    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.len() >= SEARCH_CACHE_MAX_ENTRIES {
        cache.retain(|_, entry| {
            let ttl = if entry.value.is_some() {
                CACHE_TTL
            } else {
                NEGATIVE_CACHE_TTL
            };
            entry.inserted_at.elapsed() < ttl
        });
        if cache.len() >= SEARCH_CACHE_MAX_ENTRIES {
            cache.clear();
        }
    }
    cache.insert(
        cache_key,
        CacheEntry {
            value: matched.clone(),
            inserted_at: Instant::now(),
        },
    );

    matched
}

pub async fn search_youtube(app: &HostRef, title: &str, artist: &str) -> Option<YoutubeMatch> {
    search_youtube_raw(app, &format!("{title} {artist}")).await
}

pub(super) const FALLBACK_COVER: &str = "";

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub(crate) struct YtDlpFullEntry {
    pub(crate) release_year: Option<i64>,
    pub(crate) release_date: Option<String>,
    pub(crate) album: Option<String>,
    pub(crate) artist: Option<String>,
    pub(crate) artists: Option<Vec<String>>,
    pub(crate) track: Option<String>,
    pub(crate) thumbnail: Option<String>,
    pub(crate) thumbnails: Option<Vec<YtThumb>>,
    pub(crate) duration: Option<f64>,
    pub(crate) title: Option<String>,
    pub(crate) uploader: Option<String>,
    pub(crate) channel: Option<String>,
    pub(crate) description: Option<String>,
}

pub(super) async fn fetch_full_video_info(
    app: &HostRef,
    video_id: &str,
    label: &str,
) -> Option<YtDlpFullEntry> {
    let no_cache = info_cache_disabled();
    let entry_key = info_cache_entry_key(app, video_id);
    if !no_cache {
        let mem_cached = INFO_CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&entry_key)
            .cloned();
        let cached = match mem_cached {
            Some(raw) => Some(raw),
            None => {
                let key_c = entry_key.clone();
                tokio::task::spawn_blocking(move || read_info_disk_cache(&key_c))
                    .await
                    .ok()
                    .flatten()
            }
        };
        if let Some(raw) = cached {
            if let Ok(entry) = serde_json::from_str::<YtDlpFullEntry>(&raw) {
                INFO_CACHE
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(entry_key, raw);
                logger::info(format!(
                    "[YouTube] Found track \"{label}\" ({video_id}) (cached lookup)"
                ));
                return Some(entry);
            }
        }
    }

    let cell = {
        let mut inflight = IN_FLIGHT_INFO
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inflight
            .entry(entry_key.clone())
            .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new()))
            .clone()
    };
    let _inflight_guard = InFlightInfoGuard {
        key: entry_key.clone(),
        cell: cell.clone(),
    };

    let raw_opt = cell
        .get_or_init(|| async {
            let fetch_yt_dlp = async || -> Option<String> {
                let _permit = INFO_LOOKUP_PERMITS.acquire().await.ok();
                let url = format!("https://www.youtube.com/watch?v={video_id}");
                let mut args = vec![
                    "--dump-json".to_string(),
                    "--no-warnings".to_string(),
                    "--extractor-args".to_string(),
                    "youtube:player_client=web_music".to_string(),
                ];
                args.extend(js_runtime_args(app));
                args.extend(cookie_args());
                args.push(url);

                let output = match app.run_output("sonic-yt-dlp", args).await {
                    Ok(o) => o,
                    Err(_) => return None,
                };
                if !output.success {
                    logger::warn(format!(
                        "[YouTube] Fetching full video info failed for \"{label}\" ({video_id}): {}",
                        String::from_utf8_lossy(&output.stderr)
                    ));
                    return None;
                }

                let stdout = String::from_utf8_lossy(&output.stdout);
                stdout
                    .lines()
                    .find(|line| serde_json::from_str::<YtDlpFullEntry>(line).is_ok())
                    .map(String::from)
            };

            let raw_line = if innertube_enabled() {
                let client = crate::ytm_index::cached_matcher_client(Some(app)).await;
                if innertube_parity_enabled() {
                    let (it_entry, yt_raw) = tokio::join!(
                        crate::ytm_index::fetch_video_info_innertube(&client, video_id),
                        fetch_yt_dlp(),
                    );
                    let yt_entry = yt_raw
                        .as_deref()
                        .and_then(|r| serde_json::from_str::<YtDlpFullEntry>(r).ok());
                    log_innertube_info_parity(video_id, it_entry.as_ref(), yt_entry.as_ref());
                    yt_raw
                } else {
                    match crate::ytm_index::fetch_video_info_innertube(&client, video_id).await {
                        Some(entry) => {
                            logger::info(format!(
                                "[InnerTube] Info lookup \"{label}\" ({video_id}) succeeded (album={:?})",
                                entry.album
                            ));
                            serde_json::to_string(&entry).ok()
                        }
                        None => {
                            logger::info(format!(
                                "[InnerTube] Info lookup \"{label}\" ({video_id}) incomplete/failed — falling back to yt-dlp"
                            ));
                            fetch_yt_dlp().await
                        }
                    }
                }
            } else {
                fetch_yt_dlp().await
            };

            raw_line.inspect(|raw| {
                if !no_cache {
                    {
                        let mut cache = INFO_CACHE
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if cache.len() >= INFO_CACHE_MAX_ENTRIES {
                            cache.clear();
                        }
                        cache.insert(entry_key.clone(), raw.clone());
                    }
                    let key_c = entry_key.clone();
                    let raw_c = raw.clone();
                    tokio::task::spawn_blocking(move || write_info_disk_cache(&key_c, &raw_c));
                }
            })
        })
        .await
        .clone();

    let entry = raw_opt.and_then(|raw| serde_json::from_str::<YtDlpFullEntry>(&raw).ok());

    if let Some(entry) = &entry {
        match &entry.title {
            Some(t) if t != label => {
                logger::info(format!(
                    "[YouTube] Found track \"{label}\" ({video_id}) as \"{t}\""
                ));
            }
            _ => {
                logger::info(format!("[YouTube] Found track \"{label}\" ({video_id})"));
            }
        }
    }

    entry
}

pub struct MusicMetadata {
    pub cover_url: Option<String>,
    pub year: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
}

pub async fn fetch_music_metadata(
    app: &HostRef,
    video_id: &str,
    title: &str,
) -> Option<MusicMetadata> {
    let entry = fetch_full_video_info(app, video_id, title).await?;
    Some(MusicMetadata {
        cover_url: pick_best_thumbnail(&entry.thumbnails, &entry.thumbnail),
        year: year_from_full_entry(&entry),
        album: entry.album.clone(),
        album_artist: full_entry_artist(&entry),
    })
}
