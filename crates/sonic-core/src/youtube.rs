use directories::ProjectDirs;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Semaphore;
use url::Url;

use crate::analyze::AnalyzeProgress;
use crate::host::{emit, HostRef, ProcessEvent};
use crate::logger;
use crate::models::{ScrapedTrackItem, Track};

const CACHE_TTL: Duration = Duration::from_secs(60 * 60);
const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
const SEARCH_CACHE_MAX_ENTRIES: usize = 512;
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

struct CacheEntry {
    value: Option<YoutubeMatch>,
    inserted_at: Instant,
}

static CACHE: Lazy<Mutex<HashMap<String, CacheEntry>>> = Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Default)]
struct YoutubeCookieState {
    cookies_path: Option<String>,
    cookies_raw: Option<String>,
    cookies_from_browser: Option<String>,
}

static YOUTUBE_COOKIES: Lazy<Mutex<YoutubeCookieState>> =
    Lazy::new(|| Mutex::new(YoutubeCookieState::default()));

fn write_private_file(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".sonic-cookies-{}-{}.tmp",
        std::process::id(),
        stamp
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let write_res = opts
        .open(&tmp)
        .and_then(|mut f| f.write_all(contents.as_bytes()));
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn set_youtube_cookies(raw_cookies: Option<String>) {
    let mut state = YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = std::env::temp_dir().join(format!("sonic-youtube-cookies-{}.txt", std::process::id()));
    let normalized = raw_cookies.filter(|s| !s.trim().is_empty());
    if state.cookies_raw == normalized
        && normalized
            .as_ref()
            .is_none_or(|_| state.cookies_path.as_deref().is_some_and(|p| std::path::Path::new(p).exists()))
    {
        return;
    }
    match normalized {
        Some(raw) => match write_private_file(&path, &raw) {
            Ok(()) => {
                state.cookies_path = Some(path.to_string_lossy().into_owned());
                state.cookies_raw = Some(raw);
            }
            Err(e) => {
                logger::warn(format!("[YouTube] failed to write cookies file: {e}"));
                state.cookies_path = None;
                state.cookies_raw = None;
            }
        },
        None => {
            let _ = std::fs::remove_file(&path);
            state.cookies_path = None;
            state.cookies_raw = None;
        }
    }
}

pub fn set_cookies_from_browser(browser: Option<String>) {
    YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .cookies_from_browser = browser.filter(|s| !s.trim().is_empty());
}

pub(crate) fn youtube_cookie_source() -> (Option<String>, Option<String>) {
    let state = YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (state.cookies_path.clone(), state.cookies_from_browser.clone())
}

// The `--cookies`/`--cookies-from-browser` args to append to every sidecar
// invocation in this module, given whatever was last set via
// `set_youtube_cookies`/`set_cookies_from_browser`. Empty if neither is set
// (the previous, cookie-less behavior).
fn cookie_args() -> Vec<String> {
    let state = YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut args = Vec::new();
    if let Some(path) = &state.cookies_path {
        args.push("--cookies".to_string());
        args.push(path.clone());
    } else if let Some(browser) = &state.cookies_from_browser {
        args.push("--cookies-from-browser".to_string());
        args.push(browser.clone());
    }
    args
}

// Metadata lookups must use the same bundled Deno sidecar as downloads, not
// whatever runtime happens to be first on PATH.
fn js_runtime_args(app: &HostRef) -> Vec<String> {
    match app.resolve_binary("sonic-deno") {
        Some(path) => vec![
            "--js-runtimes".to_string(),
            format!("deno:{}", path.to_string_lossy()),
        ],
        None => Vec::new(),
    }
}

#[derive(Deserialize)]
struct YtDlpFlatEntry {
    id: Option<String>,
    webpage_url: Option<String>,
    duration: Option<f64>,
    thumbnail: Option<String>,
    thumbnails: Option<Vec<YtThumb>>,
    title: Option<String>,
    uploader: Option<String>,
    playlist_title: Option<String>,
    playlist_count: Option<u32>,
}

#[derive(Deserialize)]
pub(crate) struct YtThumb {
    pub(crate) url: String,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
}

fn pick_best_thumbnail(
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

fn best_thumbnail(entry: &YtDlpFlatEntry) -> Option<String> {
    pick_best_thumbnail(&entry.thumbnails, &entry.thumbnail)
}

fn entry_to_match(entry: YtDlpFlatEntry) -> Option<YoutubeMatch> {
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

pub fn looks_like_youtube_link(input: &str) -> bool {
    extract_youtube_id(input).is_some()
}

pub fn looks_like_url(input: &str) -> bool {
    match Url::parse(input.trim()) {
        Ok(u) => u.scheme() == "http" || u.scheme() == "https",
        Err(_) => false,
    }
}

fn extract_youtube_playlist_id(input: &str) -> Option<String> {
    let parsed = Url::parse(input.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .trim_start_matches("m.");

    match host {
        "youtube.com" | "music.youtube.com" => {
            if parsed.path() == "/playlist" {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "list")
                    .map(|(_, v)| v.into_owned())
                    .filter(|id| !id.is_empty())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn looks_like_youtube_playlist(input: &str) -> bool {
    extract_youtube_playlist_id(input).is_some()
}

fn extract_youtube_id(input: &str) -> Option<String> {
    let parsed = Url::parse(input.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .trim_start_matches("m.");

    match host {
        "youtu.be" => parsed
            .path_segments()?
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
        "youtube.com" | "music.youtube.com" => {
            if parsed.path() == "/watch" {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "v")
                    .map(|(_, v)| v.into_owned())
                    .filter(|id| !id.is_empty())
            } else if parsed.path().starts_with("/shorts/") || parsed.path().starts_with("/embed/")
            {
                parsed
                    .path_segments()?
                    .nth(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

async fn run_yt_dlp_search(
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

async fn run_yt_dlp_music_search(app: &HostRef, query: &str, limit: u32) -> Vec<YtDlpFlatEntry> {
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

async fn run_yt_dlp_direct(app: &HostRef, video_url: &str) -> Vec<YtDlpFlatEntry> {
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

async fn run_yt_dlp_streaming(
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

async fn run_yt_dlp_search_streaming(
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

async fn run_yt_dlp_direct_streaming(app: &HostRef, video_url: &str) -> Vec<YtDlpFlatEntry> {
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
async fn search_youtube_many(app: &HostRef, query: &str, limit: u32) -> Vec<YoutubeMatch> {
    run_yt_dlp_search(app, "ytsearch", query, limit)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect()
}

// Single best match (cached). Used by Spotify track enrichment.
async fn search_youtube_raw(app: &HostRef, query: &str) -> Option<YoutubeMatch> {
    let cache_key = query.trim().to_lowercase();

    {
        let cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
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

    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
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

fn fold_letterlike_unicode(c: char) -> char {
    let cp = c as u32;

    // Fullwidth Latin letters/digits (Ａ-Ｚ, ａ-ｚ, ０-９) — fixed offset.
    if (0xFF21..=0xFF3A).contains(&cp) {
        return char::from_u32(cp - 0xFF21 + 'A' as u32).unwrap_or(c);
    }
    if (0xFF41..=0xFF5A).contains(&cp) {
        return char::from_u32(cp - 0xFF41 + 'a' as u32).unwrap_or(c);
    }
    if (0xFF10..=0xFF19).contains(&cp) {
        return char::from_u32(cp - 0xFF10 + '0' as u32).unwrap_or(c);
    }

    // The Mathematical Alphanumeric Symbols block has a few historical
    // "holes" — letters that reuse pre-existing Letterlike Symbols
    // codepoints (e.g. ℎ for italic h, ℂ/ℍ/ℕ/ℙ/ℚ/ℝ/ℤ for double-struck)
    // instead of following the block's regular grid below.
    let hole = match c {
        'ℎ' => Some('h'),
        'ℬ' => Some('B'),
        'ℰ' => Some('E'),
        'ℱ' => Some('F'),
        'ℋ' => Some('H'),
        'ℐ' => Some('I'),
        'ℒ' => Some('L'),
        'ℳ' => Some('M'),
        'ℛ' => Some('R'),
        'ℯ' => Some('e'),
        'ℊ' => Some('g'),
        'ℴ' => Some('o'),
        'ℭ' => Some('C'),
        'ℌ' => Some('H'),
        'ℑ' => Some('I'),
        'ℜ' => Some('R'),
        'ℨ' => Some('Z'),
        'ℂ' => Some('C'),
        'ℍ' => Some('H'),
        'ℕ' => Some('N'),
        'ℙ' => Some('P'),
        'ℚ' => Some('Q'),
        'ℝ' => Some('R'),
        'ℤ' => Some('Z'),
        _ => None,
    };
    if let Some(h) = hole {
        return h;
    }

    // Cyrillic/Greek letters that render pixel-for-pixel identical (or
    // near enough) to a Latin letter in essentially every font
    let homoglyph = match c {
        // Cyrillic lowercase
        'а' => Some('a'),
        'в' => Some('b'),
        'е' => Some('e'),
        'к' => Some('k'),
        'м' => Some('m'),
        'н' => Some('h'),
        'о' => Some('o'),
        'р' => Some('p'),
        'с' => Some('c'),
        'т' => Some('t'),
        'у' => Some('y'),
        'х' => Some('x'),
        'ѕ' => Some('s'),
        'і' => Some('i'),
        'ј' => Some('j'),
        // Cyrillic uppercase
        'А' => Some('A'),
        'В' => Some('B'),
        'Е' => Some('E'),
        'К' => Some('K'),
        'М' => Some('M'),
        'Н' => Some('H'),
        'О' => Some('O'),
        'Р' => Some('P'),
        'С' => Some('C'),
        'Т' => Some('T'),
        'У' => Some('Y'),
        'Х' => Some('X'),
        // Greek
        'ο' => Some('o'),
        'ρ' => Some('p'),
        'υ' => Some('y'),
        'Α' => Some('A'),
        'Β' => Some('B'),
        'Ε' => Some('E'),
        'Ζ' => Some('Z'),
        'Η' => Some('H'),
        'Ι' => Some('I'),
        'Κ' => Some('K'),
        'Μ' => Some('M'),
        'Ν' => Some('N'),
        'Ο' => Some('O'),
        'Ρ' => Some('P'),
        'Τ' => Some('T'),
        'Υ' => Some('Y'),
        'Χ' => Some('X'),
        _ => None,
    };
    if let Some(h) = homoglyph {
        return h;
    }

    // Mathematical Alphanumeric Symbols letters (U+1D400-U+1D6A3): 13
    // style groups of 52 codepoints each — 26 uppercase then 26 lowercase —
    // mapping back to ASCII by position within the group.
    if (0x1D400..=0x1D6A3).contains(&cp) {
        let offset = (cp - 0x1D400) % 52;
        return if offset < 26 {
            char::from_u32('A' as u32 + offset).unwrap_or(c)
        } else {
            char::from_u32('a' as u32 + (offset - 26)).unwrap_or(c)
        };
    }
    // Mathematical digits (bold, double-struck, sans-serif, sans-serif
    // bold, monospace): 5 groups of 10.
    if (0x1D7CE..=0x1D7FF).contains(&cp) {
        let offset = (cp - 0x1D7CE) % 10;
        return char::from_u32('0' as u32 + offset).unwrap_or(c);
    }

    c
}

// Lowercases, strips punctuation, and drops common upload-noise tokens
// ("official video", "lyrics", "ft.", "remaster", ...) so title strings
// from very differently-formatted sources can be compared on their
// actual words rather than incidental formatting.
fn normalize_for_match(s: &str) -> Vec<String> {
    // NOTE: deliberately does NOT strip "lyric"/"lyrics"/"clean" — those are
    // handled as altered-version *signals* below (see
    // `ALTERED_VERSION_SIGNAL_WORDS`), not as noise. Stripping them here
    // used to make them invisible to that check entirely (the check
    // inspects the same normalized word list this function produces), which
    // silently let lyric-video and censored "Clean" edits sail through
    // title/artist scoring unflagged. "explicit" stays noise: it marks the
    // uncensored original, i.e. the version we *want*, not an altered one.
    const NOISE: &[&str] = &[
        "official",
        "video",
        "audio",
        "remaster",
        "remastered",
        "hd",
        "hq",
        "ft",
        "feat",
        "featuring",
        "explicit",
        "visualizer",
        "topic",
        "provided",
        "to",
        "by",
    ];
    s.chars()
        .map(fold_letterlike_unicode)
        .collect::<String>()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .filter(|w| !NOISE.contains(&w.as_str()))
        .collect()
}

// Words that show up in a cover, tribute-act, karaoke backing track,
// instrumental, live-performance, reaction, remix, or otherwise-altered-
// edit video's title/channel name but essentially never in an original
// studio release's — checked as its own reject, independent of the
// title/artist scoring below. That scoring alone doesn't catch these: an
// altered version keeps the original song's title words (so `title_score`
// scores high), can be close enough in length to pass the duration check
// (a live cut, remix, or instrumental is often only a matter of seconds
// off, and very often names the original artist right in its own title or channel
// as attribution enough to satisfy the `artist_hit` check too.
//
// `normalize_for_match` already lowercases/strips punctuation into single tokens, so this
// reuses it rather than re-implementing that on top of a fresh haystack.
const ALTERED_VERSION_SIGNAL_WORDS: &[&str] = &[
    "cover",
    "covers",
    "tribute",
    "karaoke",
    "acapella",
    "cappella",
    "originally",
    "reaction",
    "parody",
    "instrumental",
    "instrumentals",
    "live",
    "performance",
    "remix",
    "rmx",
    "mix",
    "mashup",
    "megamix",
    "slowed",
    "sped",
    "reverb",
    "nightcore",
    "chopped",
    "screwed",
    "extended",
    "without",
    "lyric",
    "lyrics",
    "radio",
    "edit",
    "club",
    "cut",
    "clean",
    "beat",
    "beats",
    "mp4",
    "mp3",
    "wav",
    "webm",
    "mkv",
    "mov",
    "avi",
    "dubplate",
    "plate",
    "raw",
    "acoustic",
    "unplugged",
    "freestyle",
    "cypher",
    "demo",
    "leak",
    "leaked",
    "unreleased",
    "snippet",
    "bootleg",
    "fanmade",
    "trailer",
    "preview",
    "diss",
    "reversed",
    "chipmunk",
    "8d",
    "boosted",
    "vip",
    "flip",
    "ai",
    "zilizopendwa",
    "challenge",
    "choir",
    "zumba",
    "fast",
    "loop",
    "vs",
    "versus",
    "b2b",
    "back2back",
    "medley",
    "blend",
];

// True when a candidate's channel name matches YouTube's auto-generated
// "<Artist> - Topic" format used for Content ID-ingested official audio.
// These channels are generated algorithmically from the rights holder's
// own catalog, not uploaded by a random user, so a hit from one of them is
// about as close to a guaranteed original master as a plain-text search
// can get. Used only as a tie-breaking bonus below, never a requirement —
// plenty of legitimately official audio (Vevo, an artist's own channel)
// isn't a Topic channel at all.
// Major record labels that upload official audio/video directly under
// their own branded channel name rather than an artist-Topic or Vevo
// channel — e.g. "Atlantic Records" for Estelle's "Come Over". Checked as
// a substring match, case-insensitive. Missing this let a random-named
// uploader's re-recording ("Estelle-Come Over (feat. Sean Paul)",
// uploader "Abby Dallas" — actually an acoustic cover, not the original,
// despite an exact-matching duration) narrowly outscore the genuine
// Atlantic Records official upload on tie-break alone.
//
// Organized by parent group so a missing label is easy to spot and slot
// in under the right one. Deliberately only full label names, never a
// bare generic word like "records" or a short acronym prone to appearing
// inside an unrelated channel name — a false negative here just means no
// bonus (harmless), but a false positive would hand the tie-break bonus
// to a channel that isn't actually a major label.
const MAJOR_LABEL_CHANNEL_MARKERS: &[&str] = &[
    // Universal Music Group
    "universal music",
    "umg",
    "republic records",
    "interscope",
    "geffen",
    "a&m records",
    "def jam",
    "island records",
    "motown records",
    "capitol records",
    "capitol music group",
    "virgin records",
    "emi records",
    "polydor",
    "decca records",
    "verve records",
    "mercury records",
    "casablanca records",
    "deutsche grammophon",
    "universal music latino",
    "universal music latin",
    "fonovisa",
    "disa records",
    "machete music",
    "aftermath entertainment",
    "shady records",
    "top dawg entertainment",
    "quality control music",
    "big machine records",
    "cash money records",
    "young money",
    "ovo sound",
    "astralwerks",
    "ingrooves",
    "big loud records",
    "mercury nashville",
    "mca nashville",
    "verve label group",
    "polydor records",
    "spinnin' records",
    "spinnin records",
    // Sony Music Entertainment
    "sony music",
    "columbia records",
    "rca records",
    "epic records",
    "arista records",
    "sony music latin",
    "sony classical",
    "legacy recordings",
    "the orchard",
    "ultra music",
    "so so def",
    "laface records",
    "jive records",
    "zomba",
    "syco music",
    "rca inspiration",
    "provident label group",
    "sony masterworks",
    "rca records nashville",
    "arista nashville",
    "monument records",
    // Warner Music Group
    "warner records",
    "warner music",
    "atlantic records",
    "elektra records",
    "elektra music group",
    "parlophone",
    "asylum records",
    "reprise records",
    "rhino entertainment",
    "300 entertainment",
    "fueled by ramen",
    "roadrunner records",
    "nonesuch records",
    "east west records",
    "warner chappell",
    "warner records nashville",
    "big beat records",
    "canvasback music",
    "ffrr",
    // Major independents / hip-hop & pop labels
    "roc nation",
    "empire",
    "dreamville",
    "concord records",
    "xl recordings",
    "rough trade records",
    "ninja tune",
    "sub pop",
    "domino recording",
    "mad decent",
    "rostrum records",
    "quality control",
    "epitaph records",
    "fearless records",
    "hopeless records",
    "glassnote records",
    "secretly canadian",
    "matador records",
    "merge records",
    "because music",
    "kobalt music",
    "aware records",
    "maybach music group",
    "grand hustle",
    "1017 records",
    "alamo records",
    "generation now",
    // K-pop / other global majors
    "sm entertainment",
    "yg entertainment",
    "jyp entertainment",
    "hybe labels",
    "big hit music",
    "jype",
    "starship entertainment",
    "pledis entertainment",
    "cube entertainment",
    "avex trax",
    //Reggae / dancehall labels
    "vp records",
    "greensleeves records",
    "mixpak records",
    "chimney records",
    "head concussion records",
    "necessary mayhem",
    "penthouse records",
    "jammys records",
    "shocking vibes",
    "kingston stone entertainment",
    "notnice records",
];

// True when `uploader` is a genuine Vevo channel for one of the credited
// artists — i.e. exactly `<ArtistName>VEVO`, matching Vevo's real
// channel-naming convention, with nothing else before the suffix.
// Deliberately stricter than a bare "vevo" substring check: that also
// matched fan channels like "RihannaForVEVO" or "AlexAraujoVEVO" — neither
// an actual Vevo channel, just a name with the word tacked on to look
// official. Both would've collected the same trust bonus as the real
// "RihannaVEVO" under a substring check.
fn is_vevo_channel(uploader: &str, artist: &str) -> bool {
    let u = uploader.trim().to_lowercase();
    let Some(prefix) = u.strip_suffix("vevo") else {
        return false;
    };
    let prefix: String = prefix.chars().filter(|c| c.is_alphanumeric()).collect();
    if prefix.is_empty() {
        return false;
    }
    split_credited_artists(artist).any(|single_artist| {
        let artist_compact: String = single_artist
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect();
        !artist_compact.is_empty() && artist_compact == prefix
    })
}

// Splits a track's credited-artist string into individual artist names.
// Handles both comma-separated lists ("Popcaan, Drake") and the natural-
// language "X and Y" join some sources use for exactly two artists
// instead of a comma. Splitting only on comma
// left "and" as a literal, un-splittable part of the single "artist"
// string, and every downstream check here requires *all* of that
// string's words to appear in the candidate — including the word "and"
// itself, which of course never appears in a real video's title or
// uploader name. That silently rejected an otherwise perfect match
// (identical title, matching duration, real uploader) purely because the
// credited-artist string happened to use "and" instead of a comma.
fn split_credited_artists(artist: &str) -> impl Iterator<Item = &str> {
    artist
        .split(',')
        .flat_map(|part| part.split(" and "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// Flat set of every credited artist's normalized words, pooled across all
// artists on the track (unlike `artist_hit`'s per-artist check, this
// doesn't need to know which *whole* artist a word belongs to — it's only
// used to decide whether a candidate word is "accounted for" at all, e.g.
// treating "dave" as expected for artist string "Central Cee, Dave").
fn credited_artist_words(artist: &str) -> HashSet<String> {
    split_credited_artists(artist)
        .flat_map(normalize_for_match)
        .collect()
}

// How many extra floor words trigger the compilation/mashup reject in
// `has_unrelated_padding`, and how much that floor scales with a longer
// expected title — see that function's doc comment for the reasoning and
// the worked examples that picked these numbers.
const UNACCOUNTED_WORDS_FLOOR: usize = 4;
const UNACCOUNTED_WORDS_MULTIPLIER: usize = 2;

// True when a candidate's title carries a large amount of content that
// belongs to neither the expected title nor any credited artist — the
// signature of a second, unrelated song bolted onto this one, e.g. a
// mashup/combo upload titled "Gangbiz X Aim For The Moon (ft. Pop Smoke)"
// for an expected title of just "Gangbiz" by "Central Cee" (unaccounted:
// "x", "aim", "for", "the", "moon", "pop", "smoke" — 7 words hanging off a
// single-word expected title).
//
// `conciseness_penalty` in `match_score` already nudges scoring away from
// padded titles as a tie-breaker, but it's deliberately tiny (capped at
// 0.05) so it can never outweigh a short title's perfect `title_score`,
// exactly the gap that let the Gangbiz mashup through as the only
// candidate that survived scoring at all. This is a hard reject instead,
// for the case where the padding is too large to be explained by normal
// channel branding.
//
// Deliberately does NOT fire on a bare joiner word alone a real
// "Central Cee x Dave - Sprinter" collab single only adds one unaccounted
// word ("x", since "dave" is credited) and stays well under the floor.
// The floor and multiplier were picked against this file's own real
// candidate pool: legitimate branding tags (e.g. an album name folded
// into the title, "Wild West" alongside a 2-3 word expected title) sit at
// 1-3 unaccounted words and must keep passing; an unrelated second title
// or a wholly different video (an interview, a "type beat" upload) runs
// well past double digits and must not.
fn has_unrelated_padding(
    candidate_words: &[String],
    expected_words: &[String],
    artist_words: &HashSet<String>,
) -> bool {
    let unaccounted = candidate_words
        .iter()
        .filter(|w| !expected_words.contains(w) && !artist_words.contains(w.as_str()))
        .count();
    unaccounted >= UNACCOUNTED_WORDS_FLOOR
        && unaccounted > expected_words.len() * UNACCOUNTED_WORDS_MULTIPLIER
}

fn is_topic_channel(uploader: &str) -> bool {
    uploader.trim().to_lowercase().ends_with("- topic")
}

// True when the channel looks like an official Topic / major-label
// upload — everything except the Vevo case, which needs the artist name
// to verify (see `is_vevo_channel`) and so is checked separately at the
// call site. Used as a smaller tie-breaking bonus alongside Topic/Vevo.
fn is_official_channel(uploader: &str) -> bool {
    let u = uploader.trim().to_lowercase();
    u.ends_with(" - topic")
        || u.ends_with("- topic")
        || MAJOR_LABEL_CHANNEL_MARKERS
            .iter()
            .any(|marker| u.contains(marker))
}

const SEQUEL_MARKER_WORDS: &[&str] = &[
    "part", "pt", "vol", "volume", "disc", "cd", "ii", "iii", "iv", "reprise", "reloaded",
];

fn has_sequel_marker(candidate_words: &[String], expected_words: &[String]) -> bool {
    candidate_words.iter().any(|w| {
        (SEQUEL_MARKER_WORDS.contains(&w.as_str()) || matches!(w.as_str(), "2" | "3" | "4"))
            && !expected_words.contains(w)
    })
}

const PLACEHOLDER_TOPIC_NAMES: &[&str] = &["release", "various artists", "unknown artist"];

fn is_placeholder_topic_channel(uploader: &str) -> bool {
    is_topic_channel(uploader)
        && PLACEHOLDER_TOPIC_NAMES.contains(&normalize_for_match(uploader).join(" ").as_str())
}

// A channel whose name need not contain the artist's name yet routinely
// hosts the artist's genuine uploads: placeholder Topic channels, label
// channels, and "<Artist-ish> TV" channels (e.g. "StarBoy TV" for Wizkid).
// Such a candidate may pass WITHOUT artist evidence, but only as a weak match
// (see `TitleVerdict::Weak`): it needs an exact title, ranks below any
// candidate that does credit the artist, and a plain-YouTube pick that credits
// the artist beats a weak Music-tier pick.
fn is_neutral_channel(uploader: &str) -> bool {
    if is_topic_channel(uploader) {
        return is_placeholder_topic_channel(uploader);
    }
    is_official_channel(uploader)
        || normalize_for_match(uploader)
            .last()
            .is_some_and(|w| w.as_str() == "tv")
}

// True when the words of a channel name cover ALL words of at least one
// credited artist. Whole-name matching (not "any word") for the same reason
// as `artist_hit` in `match_score`: a lone shared fragment like "lil" must
// never stand in for a full artist name.
fn words_cover_credited_artist(words: &[String], artist: &str) -> bool {
    split_credited_artists(artist).any(|single_artist| {
        let artist_words = normalize_for_match(single_artist);
        !artist_words.is_empty() && artist_words.iter().all(|w| words.contains(w))
    })
}

// True when a "<Name> - Topic" channel is the Topic channel of a CREDITED
// artist. Topic channels are named after the primary artist of the release
// they host, so a Topic channel for anyone else is that someone else's
// release — a remix, re-edit or cover that name-drops the original artist
// in its title. Without this check any Topic channel earned the full bonus
fn topic_channel_credits_artist(uploader: &str, artist: &str) -> bool {
    let mut words = normalize_for_match(uploader);
    if words.last().is_some_and(|w| w.as_str() == "topic") {
        words.pop();
    }
    words_cover_credited_artist(&words, artist)
}

// True when `uploader` is a channel we'd vouch for on its own: a Topic
// channel of a credited artist, the artist's Vevo, a major label, or a
// channel named after a credited artist. A fan/lyric/aggregator channel
// (even with a matching duration) is not trusted.
fn is_trusted_uploader(uploader: &str, artist: &str) -> bool {
    if uploader.trim().is_empty() {
        return false;
    }
    if is_topic_channel(uploader) {
        return topic_channel_credits_artist(uploader, artist);
    }
    is_vevo_channel(uploader, artist)
        || is_official_channel(uploader)
        || words_cover_credited_artist(&normalize_for_match(uploader), artist)
}

// Real-world duration can drift a bit between platforms so both the initial flat-data
// filter in `match_score` and the authoritative real-duration recheck in
// `best_scored_match` allow this much slack before a duration mismatch is
// treated as a sign of a genuinely different track.
const DURATION_TOLERANCE_SECS: u32 = 30;

// How well a YouTube Music candidate actually matches the track we
// searched for. Word overlap on the title (candidate must contain most
// of the *expected* title's words — not just any words in common, since
// two songs by the same artist often share a stray word) combined with
// duration closeness when both durations are known. Higher is better;
// `None` means "don't trust this candidate at all".
// Multiple hashtags baked directly into a video's TITLE (as opposed to its
// description, where they're normal) is close to a perfect tell for reuploads
// Checked on the raw title (not the normalized word list, which strips
// punctuation and would lose the `#` entirely).
const HASHTAG_SPAM_THRESHOLD: usize = 2;

fn looks_like_hashtag_spam(title: &str) -> bool {
    title
        .split_whitespace()
        .filter(|w| w.starts_with('#'))
        .count()
        >= HASHTAG_SPAM_THRESHOLD
}

fn is_regional_indicator(c: char) -> bool {
    let cp = c as u32;
    (0x1F1E6..=0x1F1FF).contains(&cp)
}

fn looks_like_flag_emoji_remake(title: &str) -> bool {
    let chars: Vec<char> = title.chars().collect();
    chars
        .windows(2)
        .any(|w| is_regional_indicator(w[0]) && is_regional_indicator(w[1]))
}

// Featured-artist credit markers that show up baked into a track's own
// title text (as opposed to the separate, dedicated `artist` field) —
// "feat.", "ft.", "featuring", "with". Used by `strip_featured_artist_clause`.
const FEATURED_ARTIST_MARKERS: &[&str] = &["feat", "ft", "featuring", "with"];

// Strips a "(feat. X)" / "[ft. X]" / "featuring X" clause out of a track's
// title before it's used for title-*word* matching. Necessary because
// Spotify (and similar sources) bake the featured artist's name directly
// into the title string — e.g. "Gata (feat. Young Miko)" — and without
// this, that featured artist's name silently becomes part of "the song's
// own title words" for overlap scoring.
//
// Confirmed: this is exactly what let a completely unrelated solo "Young
// Miko" video (no relation whatsoever to "Gata") pass the title-overlap
// threshold in both `match_score` and `real_title_confirms` — 2 of the 3
// tokenized "expected words" ("gata", "young", "miko") matched purely by
// virtue of the candidate being *some* Young Miko video, without "gata"
// appearing in it anywhere. For a short/single-word title like this one,
// that's the difference between a 1-of-1 (100%) and a 2-of-3 (67%)
// title score — both clear the same 0.6 gate, so the actual song title
// effectively didn't need to appear at all. The featured artist is still
// correctly checked via the separate `artist` field and `artist_hit` /
// `has_unrelated_padding`'s `artist_words` — this only concerns what
// counts as the song's *own* title.
//
// Two forms are handled:
// - Bracketed: "Title (feat. X)" / "Title [ft. X]" — the whole bracketed
//   clause is dropped when it *opens* with one of the markers (checked
//   against all four markers, since "(with X)" as a bracket-opener is an
//   unambiguous collab credit, not a real title using the word "with").
// - Bare, unbracketed: "Title feat. X" — truncated from the marker
//   onward, checked as a whole word so this never fires mid-word. Only
//   "feat"/"ft"/"featuring" trigger this form (not "with"), since "with"
//   is common enough in genuine, non-collab titles ("Stuck with U") that
//   truncating on it outside of an explicit bracket would be too
//   aggressive.
fn strip_featured_artist_clause(title: &str) -> String {
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(start) = title.find(open) {
            if let Some(rel_end) = title[start..].find(close) {
                let end = start + rel_end;
                let inner = &title[start + 1..end];
                let first_word = inner
                    .split(|c: char| !c.is_alphanumeric())
                    .find(|w| !w.is_empty())
                    .unwrap_or("")
                    .to_lowercase();
                if FEATURED_ARTIST_MARKERS.contains(&first_word.as_str()) {
                    let mut out = String::with_capacity(title.len());
                    out.push_str(&title[..start]);
                    out.push_str(&title[end + 1..]);
                    return out;
                }
            }
        }
    }

    let bytes = title.as_bytes();
    for (pos, ch) in title.char_indices() {
        if !matches!(ch, 'f' | 'F') {
            continue;
        }
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        if !before_ok {
            continue;
        }
        for marker in ["featuring", "feat", "ft"] {
            let after = pos + marker.len();
            if after <= bytes.len()
                && title
                    .get(pos..after)
                    .is_some_and(|slice| slice.eq_ignore_ascii_case(marker))
            {
                let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphanumeric();
                if after_ok {
                    return title[..pos].to_string();
                }
            }
        }
    }

    title.to_string()
}

// Counts how many of `expected`'s words are satisfied by `candidate`'s
// words, respecting multiplicity: each candidate word instance can only
// satisfy one expected occurrence of that word, rather than a plain
// "is this word present anywhere in candidate" check.
//
// The bug this fixes: `expected_words.iter().filter(|w|
// candidate_words.contains(w)).count()` treats `.contains()` as a
// presence test, so a repeated word in the expected title is "matched"
// once per occurrence even when the candidate only says it once. A track
// genuinely titled "Na Na Na" (normalizes to `["na","na","na"]`) scored a
// full 3-of-3 (100%) `title_score` against *any* candidate containing the
// single word "na" even once — e.g. an unrelated video whose title is
// just "NA" — because each of the three expected "na" tokens was
// independently satisfied by the same one candidate token. That's
// strictly easier to pass than the two-of-three overlap a real but
// non-repeating title would need, for exactly the short/repetitive
// titles ("Na Na Na", "Hey Hey Hey", "Come On Come On") already flagged
// elsewhere in this file as the riskiest case for word-overlap scoring.
// Consuming each candidate word as it's matched closes that gap without
// changing anything for the (overwhelmingly common) non-repeating case.
fn multiset_overlap(expected: &[String], candidate: &[String]) -> usize {
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    for w in candidate {
        *remaining.entry(w.as_str()).or_insert(0) += 1;
    }
    let mut overlap = 0;
    for w in expected {
        if let Some(count) = remaining.get_mut(w.as_str()) {
            if *count > 0 {
                *count -= 1;
                overlap += 1;
            }
        }
    }
    overlap
}

fn match_score(
    candidate: &YoutubeMatch,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
) -> Option<f64> {
    let expected_words = normalize_for_match(&strip_featured_artist_clause(title));
    if expected_words.is_empty() {
        return None;
    }
    let candidate_title = candidate.title.clone().unwrap_or_default();
    let candidate_uploader = candidate.uploader.clone().unwrap_or_default();
    let candidate_words = normalize_for_match(&candidate_title);

    if looks_like_hashtag_spam(&candidate_title) {
        return None;
    }
    if looks_like_flag_emoji_remake(&candidate_title) {
        return None;
    }

    let candidate_uploader_words = normalize_for_match(&candidate_uploader);
    let is_altered_version_signal = candidate_words
        .iter()
        .chain(candidate_uploader_words.iter())
        .any(|w| ALTERED_VERSION_SIGNAL_WORDS.contains(&w.as_str()) && !expected_words.contains(w));
    if is_altered_version_signal || has_sequel_marker(&candidate_words, &expected_words) {
        return None;
    }

    let overlap = multiset_overlap(&expected_words, &candidate_words);
    let title_score = overlap as f64 / expected_words.len() as f64;

    // Require most of the expected title's words to actually show up —
    // this is what stops a different, more-popular song by the same
    // artist from being accepted just because the artist name matches.
    if title_score < 0.6 {
        return None;
    }

    // Require the *whole* name of at least one credited artist to appear —
    // not just a single word matched anywhere across the combined artist
    // string. The old check (`any single word` from the whole pool of
    // artist words) let a short, common name fragment stand in for an
    // entire artist: "Lil Baby" normalizes to ["lil", "baby"], and "any"
    // matching meant a completely unrelated "Lil Yachty" upload passed
    // this check purely on sharing the word "lil" — nothing else about the
    // two artists has anything in common. `artist` can credit several
    // artists comma-separated (e.g. "Mustard, Roddy Ricch"), so split on
    // that first and require ALL of at least one individual artist's words
    // to be present — a candidate crediting only one of several featured
    // artists still passes, but a lone generic word fragment can no longer
    // substitute for a full name.
    //
    // Checked against tokenized words (`candidate_words` /
    // `candidate_uploader_words`, both already computed above), not a raw
    // substring search on the lowercased title+uploader string. A prior
    // version used `haystack.contains(w.as_str())` on the raw string — an
    // unanchored substring check, not word-boundary matching — which let a
    // short artist-name fragment match against random letters inside an
    // unrelated word. (This is exactly how an "Intro" by "Digga" was
    // resolved to "01 Rah Digga Intro": "digga" is a genuine standalone
    // word in "Rah Digga" too, so tokenizing alone wouldn't have caught
    // that specific collision — but the same raw-substring bug meant an
    // artist credited as e.g. "Digga D" would have matched as soon as any
    // letter 'd' appeared anywhere in the haystack, which is close to
    // guaranteed, silently defeating this whole check for any artist name
    // containing a short word — a middle initial, "Jr", "Lil", "MC", and
    // so on.) The `channel_bonus` tie-break a few lines below already did
    // this the right way, against `candidate_uploader_words`; this just
    // brings the primary accept/reject gate up to the same standard.
    let artist_hit = split_credited_artists(artist).any(|single_artist| {
        let words = normalize_for_match(single_artist);
        !words.is_empty()
            && words
                .iter()
                .all(|w| candidate_words.contains(w) || candidate_uploader_words.contains(w))
    });
    // Only treat a miss here as a real signal when there was uploader data
    // to check it against. YouTube Music's `--flat-playlist` search results
    // never populate `uploader` at all (see `best_scored_match`'s doc
    // comment) — so on that tier this check silently degrades from "the
    // artist appears in the title OR the channel name" to just "... in the
    // title", even though a genuine official Topic-channel upload is
    // routinely titled with nothing but the bare song name ("DC10", not
    // "Central Cee - DC10") precisely because the artist lives in the
    // channel name instead. Hard-rejecting those here meant the exact
    // clean official audio this tier exists to surface got screened out
    // before it was ever scored, silently forcing every such track down to
    // the noisier plain-YouTube fallback. This doesn't weaken the actual
    // guarantee: a candidate let through here on title_score/altered-
    // version/padding checks alone still has to clear `real_title_confirms`
    // against the REAL, resolved uploader in `best_scored_match` before it
    // can become a final pick — this only stops blocking it from reaching
    // that authoritative check in the first place.
    // No artist evidence is tolerated only for a neutral channel (placeholder
    // Topic, label, "<name> TV") carrying the exact title; it is then a weak
    // match and is scored down below.
    let weak_artist = !artist_hit
        && !candidate_uploader.trim().is_empty()
        && title_score >= 1.0
        && is_neutral_channel(&candidate_uploader);
    if !artist_hit && !candidate_uploader.trim().is_empty() && !weak_artist {
        return None;
    }
    // A Topic channel for a different artist is a different artist's release
    // even when the title name-drops ours (see `topic_channel_credits_artist`).
    // Rejected outright rather than just denied the bonus, because the only
    // reason it reached this point is the artist name inside its title.
    // Placeholder channels ("Release - Topic") belong to no artist, so they
    // are exempt.
    if is_topic_channel(&candidate_uploader)
        && !is_placeholder_topic_channel(&candidate_uploader)
        && !topic_channel_credits_artist(&candidate_uploader, artist)
    {
        return None;
    }

    // Reject a candidate whose title is mostly content that belongs to
    // neither the expected title nor the credited artist(s) — a second,
    // unrelated song mashed/combined into this upload. See
    // `has_unrelated_padding` for why this is a hard reject rather than
    // folding into `conciseness_penalty` below.
    let artist_words = credited_artist_words(artist);
    if has_unrelated_padding(&candidate_words, &expected_words, &artist_words) {
        return None;
    }

    let duration_score = match (candidate.duration, expected_duration) {
        (Some(c), Some(e)) => {
            let diff = (c as i64 - e as i64).unsigned_abs();
            // Big enough gap is a strong signal it's the wrong track
            // (different edit, remix, or just a different song entirely).
            // See `DURATION_TOLERANCE_SECS` for why the cutoff sits where
            // it does. This is still only ever checked against flat-search
            // data here — YouTube Music's flat results never populate
            // `duration` at all, so this branch simply never fires for
            // that tier; the authoritative recheck against real duration
            // happens later, in `best_scored_match`.
            if diff > DURATION_TOLERANCE_SECS as u64 {
                return None;
            }
            1.0 - (diff as f64 / DURATION_TOLERANCE_SECS as f64)
        }
        // Duration unknown on one side — don't penalize, but don't reward either.
        _ => 0.5,
    };

    // Small tie-breaking nudge toward Topic / Vevo / official-looking
    // channels when available — see `is_topic_channel` / `is_official_channel`.
    // Doesn't reject anything on its own; only matters when deciding between
    // two candidates that both already cleared every check above.
    let channel_bonus =
        if is_topic_channel(&candidate_uploader) || is_vevo_channel(&candidate_uploader, artist) {
            0.15
        } else if is_official_channel(&candidate_uploader) {
            0.10
    } else if !candidate_uploader.trim().is_empty()
        && words_cover_credited_artist(&candidate_uploader_words, artist)
    {
        // Not a Topic/Vevo channel, but the uploader's own name IS (all of)
        // one of the credited artists — e.g. uploader "Takeoff" for a
        // Takeoff track. A much weaker signal than a Topic channel (any fan
        // channel could name itself after the artist), but still a
        // reasonable nudge over an unrelated lyric/reaction channel when
        // everything else ties. Confirmed useful: "Casper (Lyrics)"
        // (uploader "Cold World") and "Casper" (uploader "Takeoff") scored
        // identically on title/duration alone, with only search-rank order
        // deciding between them.
        0.05
    } else {
        0.0
    };

    // Small penalty for candidate titles padded with words the expected
    // title doesn't have — "Casper" over "Casper (Lyrics)", "Money Trees
    // (feat. Jay Rock)" over "Money Trees ft. Jay Rock - Kendrick Lamar
    // (good kid m.A.A.d city Deluxe)". `title_score` alone can't see this:
    // it only rewards expected words that show up, and is blind to extra
    // words tacked on. Deliberately tiny and capped so it only ever
    // matters as a tie-breaker among candidates that already scored nearly
    // identically on everything else — never enough to override a real
    // title/duration/album difference.
    let extra_words = candidate_words.len().saturating_sub(expected_words.len());
    let conciseness_penalty = (extra_words as f64 * 0.01).min(0.05);

    // No artist evidence (see `weak_artist`): rank below credited candidates.
    let weak_penalty = if weak_artist { 0.10 } else { 0.0 };

    Some(
        title_score * 0.7 + duration_score * 0.3 + channel_bonus
            - conciseness_penalty
            - weak_penalty,
    )
}

// How many of the top-scoring, already-validated candidates get a real,
// non-flat `fetch_full_video_info` lookup — for the real-title recheck,
// the real-duration re-check, and the album check below. Kept small since
// each is a full extra yt-dlp call per candidate, but wide enough that a
// top-ranked candidate rejected by the real-title/duration recheck still
// leaves a few genuine alternatives to fall through to before giving up on
// this tier entirely.
const ALBUM_CHECK_TOP_N: usize = 4;

// How two album names relate (names compared as tokens, so punctuation,
// case, "&" vs "and" and bracket styles never matter: "Rave & Roses (Ultra)"
// is "Rave and Roses Ultra").
//
// - `Same`: identical, or one is the other plus only benign catalog suffixes
//   (Deluxe, Version, Edition, Remastered, ...) or bare numbers.
// - `Sibling`: one is the other plus a part/volume/disc marker — a different
//   piece of a multi-part release ("Gangsteritus" vs "Gangsteritus Part 2"),
//   i.e. two releases that can tie on title and duration. Treated as a hard
//   mismatch by the matcher.
// - `Different`: anything else (another album, a compilation, a single, a
//   remix release). Common and often harmless — Spotify and YouTube file the
//   same recording under different releases — so the matcher only ranks such
//   a candidate lower instead of discarding it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AlbumRelation {
    Same,
    Sibling,
    Different,
}

fn album_relation(a: &str, b: &str) -> AlbumRelation {
    // Deliberately NOT benign: part/pt/vol/volume/disc/cd (see `Sibling`) and
    // altered-version words (tribute, remix, karaoke, ...).
    const BENIGN_SUFFIX_WORDS: &[&str] = &[
        "deluxe",
        "expanded",
        "remaster",
        "remastered",
        "anniversary",
        "edition",
        "version",
        "explicit",
        "clean",
        "bonus",
        "tracks",
        "track",
    ];

    let tokens = |name: &str| -> Vec<String> {
        normalize_for_match(name)
            .into_iter()
            .filter(|w| w != "and")
            .collect()
    };
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.is_empty() || tb.is_empty() {
        return AlbumRelation::Different;
    }
    if ta == tb {
        return AlbumRelation::Same;
    }

    let (short, long) = if ta.len() <= tb.len() {
        (&ta, &tb)
    } else {
        (&tb, &ta)
    };
    // The shorter name must appear as a contiguous run inside the longer one.
    let Some(start) = long
        .windows(short.len())
        .position(|window| window == short.as_slice())
    else {
        return AlbumRelation::Different;
    };
    let extras: Vec<&String> = long
        .iter()
        .enumerate()
        .filter(|(i, _)| *i < start || *i >= start + short.len())
        .map(|(_, w)| w)
        .collect();

    if extras
        .iter()
        .all(|w| BENIGN_SUFFIX_WORDS.contains(&w.as_str()) || w.chars().all(|c| c.is_ascii_digit()))
    {
        AlbumRelation::Same
    } else if extras
        .iter()
        .any(|w| SEQUEL_MARKER_WORDS.contains(&w.as_str()))
    {
        AlbumRelation::Sibling
    } else {
        AlbumRelation::Different
    }
}

#[allow(dead_code)]
fn albums_match(a: &str, b: &str) -> bool {
    album_relation(a, b) == AlbumRelation::Same
}

// Outcome of `real_title_confirms`. `Weak` = title, padding and altered-version
// checks all passed but nothing ties the upload to the credited artist except
// a neutral channel (see `is_neutral_channel`): it can still be chosen, but
// never over a `Confirmed` candidate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TitleVerdict {
    Reject,
    Confirmed,
    Weak,
}

// Re-validates title/artist against a candidate's REAL, non-flat title and
// uploader — i.e. against what `candidate.video_id` actually resolves to,
// not what the flat search entry claimed it was. Mirrors `match_score`'s
// title/artist/altered-version gates, without the duration/channel-bonus
// scoring, since this runs as a pass/fail check on a candidate that
// already cleared `match_score` on (possibly mismatched) flat data.
//
// `Reject` when the real data actively disagrees with what the flat entry
// claimed (wrong song, a sequel/altered-version signal that wasn't visible
// in the flat title, a different artist's Topic channel) — this is what
// catches a flat-playlist id/metadata mismatch that would otherwise sail
// through on a coincidentally-in-tolerance duration. `Confirmed` when there's
// nothing to check against (real title missing) or the real data agrees;
// `Weak` as described on `TitleVerdict`. The duration/album checks remain the
// other gates either way.
fn real_title_confirms(
    real_title: Option<&str>,
    real_uploader: Option<&str>,
    expected_title: &str,
    artist: &str,
) -> TitleVerdict {
    let Some(real_title) = real_title else {
        return TitleVerdict::Confirmed;
    };
    if looks_like_hashtag_spam(real_title) || looks_like_flag_emoji_remake(real_title) {
        return TitleVerdict::Reject;
    }
    let expected_words = normalize_for_match(&strip_featured_artist_clause(expected_title));
    if expected_words.is_empty() {
        return TitleVerdict::Confirmed;
    }
    let real_words = normalize_for_match(real_title);
    let real_uploader = real_uploader.unwrap_or_default();
    let real_uploader_words = normalize_for_match(real_uploader);

    let is_altered_version_signal = real_words
        .iter()
        .chain(real_uploader_words.iter())
        .any(|w| ALTERED_VERSION_SIGNAL_WORDS.contains(&w.as_str()) && !expected_words.contains(w));
    if is_altered_version_signal || has_sequel_marker(&real_words, &expected_words) {
        return TitleVerdict::Reject;
    }

    let overlap = multiset_overlap(&expected_words, &real_words);
    let title_score = overlap as f64 / expected_words.len() as f64;
    if title_score < 0.6 {
        return TitleVerdict::Reject;
    }

    // Same whole-name, tokenized artist gate as `match_score` (see the
    // comment there), run against the real resolved title/uploader.
    let artist_hit = split_credited_artists(artist).any(|single_artist| {
        let words = normalize_for_match(single_artist);
        !words.is_empty()
            && words
                .iter()
                .all(|w| real_words.contains(w) || real_uploader_words.contains(w))
    });
    let verdict = if artist_hit {
        TitleVerdict::Confirmed
    } else if !real_uploader.trim().is_empty()
        && title_score >= 1.0
        && is_neutral_channel(real_uploader)
    {
        TitleVerdict::Weak
    } else {
        return TitleVerdict::Reject;
    };
    // Same foreign-Topic-channel reject as `match_score`, against the real
    // resolved uploader (the flat entry can lack one, e.g. YouTube Music).
    if is_topic_channel(real_uploader)
        && !is_placeholder_topic_channel(real_uploader)
        && !topic_channel_credits_artist(real_uploader, artist)
    {
        return TitleVerdict::Reject;
    }

    // Same mashup/compilation reject as `match_score` (see
    // `has_unrelated_padding`), run here against the real, resolved title —
    // catches a flat entry that looked clean but actually resolves to a
    // padded/combined video, not just the reverse.
    let artist_words = credited_artist_words(artist);
    if has_unrelated_padding(&real_words, &expected_words, &artist_words) {
        TitleVerdict::Reject
    } else {
        verdict
    }
}

// Scores every candidate against the expected title/artist/duration (see
// `match_score`) and returns the best survivor, or `None` if nothing clears
// the bar. Every lookup tier shares this, so each applies identical
// validation instead of trusting raw search order.
//
// The top `ALBUM_CHECK_TOP_N` candidates then get a real (non-flat)
// `fetch_full_video_info` lookup, since flat search data can't support:
//
// - Real title/uploader (`real_title_confirms`): a flat entry can describe a
//   different video than the id actually resolves to.
// - Real duration: `match_score`'s duration cutoff only sees the flat
//   duration, which YouTube Music never populates, so on that tier it never
//   fires. A miss against the real duration drops the candidate.
// - Album, when `expected_album` is known (see `album_relation`): a match
//   short-circuits with `album_confirmed`; a `Sibling` release ("... Part 2")
//   is discarded; any other mismatch only RANKS the candidate lower, because
//   Spotify and YouTube routinely file the same recording under different
//   releases (single vs album, compilation, deluxe). Treating that as fatal
//   threw away correct tracks and pushed them to noisier uploads.
//
// The lookups run concurrently (bounded globally inside
// `fetch_full_video_info`) and are then judged in score order, so a track
// costs about one lookup of wall time instead of up to `ALBUM_CHECK_TOP_N`.
//
// Surviving candidates are ranked by (artist evidence, album agreement,
// score order): a candidate that credits the artist beats a `Weak` one, and
// one whose album is merely unknown beats one with a different album.
//
// If every verified candidate is rejected the result is `None` (the caller
// moves on to the next tier) rather than a guess from flat-rank order.
//
// The result of `best_scored_match`. `album_confirmed` is true only when the
// candidate's real album positively matched `expected_album` — the one
// independent corroboration strong enough to trust a pick on its own. Every
// other path (best verified candidate, flat-rank fallback, nothing to
// check) is only title+duration agreement, which can't tell a different
// recording under a copied title from the original; see
// `find_validated_audio_match`'s cross-check. `weak` marks a pick with no
// artist evidence (`TitleVerdict::Weak`).
struct ScoredMatch {
    result: YoutubeMatch,
    album_confirmed: bool,
    weak: bool,
}

async fn best_scored_match(
    app: &HostRef,
    candidates: Vec<YoutubeMatch>,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    let mut scored: Vec<(f64, YoutubeMatch)> = candidates
        .into_iter()
        .filter_map(|m| {
            let score = match_score(&m, title, artist, expected_duration)?;
            Some((score, m))
        })
        .collect();
    scored.sort_by(|(a, _), (b, _)| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));

    logger::info(format!(
        "[Match] \"{title}\" by \"{artist}\" — expected duration {:?}s, expected album {:?}",
        expected_duration, expected_album
    ));
    if scored.is_empty() {
        logger::info("[Match]   No candidates cleared title/artist/duration scoring".to_string());
    }
    for (score, m) in &scored {
        logger::info(format!(
            "[Match]   Score {:.3} | title=\"{}\" uploader=\"{}\" duration={:?}s | {}",
            score,
            m.title.as_deref().unwrap_or("?"),
            m.uploader.as_deref().unwrap_or("?"),
            m.duration,
            m.url
        ));
    }

    let expected_album = expected_album.map(str::trim).filter(|a| !a.is_empty());

    if expected_duration.is_none() && expected_album.is_none() {
        return scored.into_iter().next().map(|(_, m)| ScoredMatch {
            result: m,
            album_confirmed: false,
            weak: false,
        });
    }

    // Start every real lookup now; they overlap instead of queueing.
    let lookups: Vec<_> = scored
        .iter()
        .take(ALBUM_CHECK_TOP_N)
        .map(|(_, candidate)| {
            let app = app.clone();
            let id = candidate.video_id.clone();
            let label = candidate.title.clone().unwrap_or_else(|| id.clone());
            tokio::spawn(async move { fetch_full_video_info(&app, &id, &label).await })
        })
        .collect();

    // (weak, album differs, score rank) — smaller is better.
    let mut best: Option<((bool, bool, usize), YoutubeMatch)> = None;
    let mut any_lookup_succeeded = false;

    for (rank, lookup) in lookups.into_iter().enumerate() {
        let (score, candidate) = &scored[rank];
        let flat_title = candidate.title.as_deref().unwrap_or("?");
        let info = lookup.await.ok().flatten();
        any_lookup_succeeded |= info.is_some();
        let real_title = info.as_ref().and_then(|i| i.title.as_deref());
        let real_uploader = info.as_ref().and_then(|i| i.uploader.as_deref());

        // Wrong video regardless of how close its duration happens to be.
        let verdict = real_title_confirms(real_title, real_uploader, title, artist);
        if verdict == TitleVerdict::Reject {
            logger::info(format!(
                "[Match]   Real-title check (score {score:.3}) \"{flat_title}\": resolved video is actually \"{}\" ({}) — rejecting, flat listing didn't match the id",
                real_title.unwrap_or("?"),
                real_uploader.unwrap_or("?"),
            ));
            continue;
        }
        let weak = verdict == TitleVerdict::Weak;

        if let Some(expected) = expected_duration {
            let real_duration = info
                .as_ref()
                .and_then(|i| i.duration)
                .map(|d| d.round() as u32);
            match real_duration {
                Some(real) if real.abs_diff(expected) <= DURATION_TOLERANCE_SECS => {}
                Some(real) => {
                    logger::info(format!(
                        "[Match]   Duration check (score {score:.3}) \"{flat_title}\": real duration {real}s vs expected {expected}s (diff {}s) — rejecting",
                        real.abs_diff(expected)
                    ));
                    continue;
                }
                None => {
                    logger::info(format!(
                        "[Match]   Duration check (score {score:.3}) \"{flat_title}\": real duration unavailable (lookup failed) — cannot confirm, rejecting"
                    ));
                    continue;
                }
            }
        }

        let mut album_differs = false;
        if let Some(expected_album) = expected_album {
            match info.as_ref().and_then(|i| i.album.as_deref()) {
                Some(album) => match album_relation(album, expected_album) {
                    AlbumRelation::Same => {
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} matches {expected_album:?}, selecting this candidate"
                        ));
                        return Some(ScoredMatch {
                            result: candidate.clone(),
                            album_confirmed: true,
                            weak,
                        });
                    }
                    AlbumRelation::Sibling => {
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} is a different part/volume of {expected_album:?} — disqualifying"
                        ));
                        continue;
                    }
                    AlbumRelation::Different => {
                        album_differs = true;
                        logger::info(format!(
                            "[Match]   Album check (score {score:.3}) \"{flat_title}\": album {album:?} != expected {expected_album:?} — ranking lower"
                        ));
                    }
                },
                None => logger::info(format!(
                    "[Match]   Album check (score {score:.3}) \"{flat_title}\": no album info (lookup failed or field empty)"
                )),
            }
        }

        let key = (weak, album_differs, rank);
        if best.as_ref().is_none_or(|(best_key, _)| key < *best_key) {
            best = Some((key, candidate.clone()));
        }
    }

    if let Some(((weak, _, _), m)) = best {
        logger::info(
            "[Match]   No album match among top candidates, falling back to best verified candidate"
                .to_string(),
        );
        return Some(ScoredMatch {
            result: m,
            album_confirmed: false,
            weak,
        });
    }
    if any_lookup_succeeded {
        logger::info(
            "[Match]   Every verified top-N candidate failed real-data checks — rejecting"
                .to_string(),
        );
        return None;
    }
    // No real data for any top-N candidate, so nothing disproved the
    // flat-data rank. Trusting it beats returning nothing outright.
    scored.into_iter().next().map(|(_, m)| ScoredMatch {
        result: m,
        album_confirmed: false,
        weak: false,
    })
}

// Looks up a track via a YouTube Music search (see `run_yt_dlp_music_search`)
// instead of plain YouTube search. Not used during analyze/enrich —
// `search_youtube` above still picks the general-purpose match every
// track gets shown with. This is the first of the two lookups tried by
// `find_validated_audio_match` right before an *audio* download starts
// (see `download.rs::run_audio_pipeline`), because plain YouTube search
// can land on a live version, a reaction video, or a video-only re-upload
// with intro chatter or extra processing baked into the audio — whereas
// YouTube Music's index skews heavily toward the official "Provided to
// YouTube by ..." / Topic-channel upload for a track, generally the
// cleanest audio source available.
//
// Pulls several candidates rather than trusting Music's #1 result
// outright — for an artist with one much more popular song, that song
// can outrank the actual query match. Each candidate is scored against
// the expected title/artist/duration (see `match_score`) and only a
// good match is used. Returns `None` — rather than a possibly-wrong
// guess — when nothing scores well enough, so the caller falls back to
// scoring plain YouTube search results the same way (see
// `find_validated_audio_match`) instead of trusting an unvalidated pick.
//
// Returns a `ScoredMatch`, not just a `YoutubeMatch` — the caller needs
// `album_confirmed` to decide whether this pick is trustworthy on its own
// or needs cross-checking (see `find_validated_audio_match`), and also
// uses the matched video's id to backfill cover art / release year (see
// `fetch_music_metadata`) when Spotify's per-track resolution failed and
// left the track with generic playlist-level data.
//
// Deliberately doesn't try the "official audio"/"official video" query
// bias that the plain-search fallback below does: Topic-channel uploads
// are auto-ingested from Content ID association, not branded "Official
// Video" content, so they essentially never carry that phrase — biasing
// this query toward it would work against the very upload this search is
// meant to find.
// The flat listing call itself is cheap; only the top `ALBUM_CHECK_TOP_N` survivors
// ever pay for a real per-candidate lookup, so a wider pool here is nearly
// free and meaningfully raises the odds of a genuine official upload
// surviving to be scored at all.
const MUSIC_SEARCH_CANDIDATES: u32 = 50;

async fn find_youtube_music_match(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    let query = format!("{title} {artist}");
    let candidates = run_yt_dlp_music_search(app, &query, MUSIC_SEARCH_CANDIDATES)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect();
    if let Some(m) = best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
    {
        return Some(m);
    }

    // Second chance, only paid for when the bare query above didn't already
    // validate: quoting the title makes YouTube Music weight that exact
    // phrase much more heavily, which can surface the actual official/Topic
    // upload in cases where an artist's more popular, unrelated song (or a
    // remix/deluxe re-issue) crowded it out of the first MUSIC_SEARCH_CANDIDATES
    // results under the bare query. This keeps the pool YT-Music-sourced
    // rather than dropping straight to the noisier plain-YouTube tier.
    let quoted_query = format!("\"{title}\" {artist}");
    let candidates = run_yt_dlp_music_search(app, &quoted_query, MUSIC_SEARCH_CANDIDATES)
        .await
        .into_iter()
        .filter_map(entry_to_match)
        .collect();
    best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
}

// How many plain-YouTube candidates to score per query tried. Same
// reasoning as `MUSIC_SEARCH_CANDIDATES` (including the widened count):
// pull a wide pool and score them rather than trusting whichever one
// ranks first.
const SEARCH_FALLBACK_CANDIDATES: u32 = 50;

const OFFICIAL_QUERY_SUFFIXES: &[&str] = &["official audio", "official video"];

// Runs a scored plain-YouTube search once per suffix in
// `OFFICIAL_QUERY_SUFFIXES`, in order, returning the first one that
// produces a validated match — before finally trying a bare, unsuffixed
// query. Each of these is a full extra yt-dlp search in the worst case
// (nothing validates until the last, unsuffixed query), which is the
// deliberate trade: more latency on the hard-to-place tracks in exchange
// for a real shot at landing on the actual official upload instead of
// whatever a single bare query happened to rank first.
async fn search_youtube_official_first(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: Option<&str>,
) -> Option<ScoredMatch> {
    for suffix in OFFICIAL_QUERY_SUFFIXES {
        let query = format!("{title} {artist} {suffix}");
        let candidates = search_youtube_many(app, &query, SEARCH_FALLBACK_CANDIDATES).await;
        if let Some(m) = best_scored_match(
            app,
            candidates,
            title,
            artist,
            expected_duration,
            expected_album,
        )
        .await
        {
            return Some(m);
        }
    }

    let query = format!("{title} {artist}");
    let candidates = search_youtube_many(app, &query, SEARCH_FALLBACK_CANDIDATES).await;
    best_scored_match(
        app,
        candidates,
        title,
        artist,
        expected_duration,
        expected_album,
    )
    .await
}

// Whether the plain-YouTube pick independently vouches for itself, so it may
// override the Music-tier pick when neither is album-confirmed. It does if:
//
// - both tiers landed on the same video (genuine agreement), or
// - its flat search data — duration within `DURATION_TOLERANCE_SECS` of the
//   expected one, plus a trusted uploader (`is_trusted_uploader`) — stands
//   on its own.
//
// This used to be "has a duration and a non-empty uploader", which every
// plain-tier result satisfies, so the plain pick always won no matter who
// uploaded it. That is how a remix from an unrelated Topic channel replaced
// a Music-tier pick that had already passed real title and duration checks.
fn plain_corroborates(
    plain: &YoutubeMatch,
    music: Option<&YoutubeMatch>,
    artist: &str,
    expected_duration: Option<u32>,
) -> bool {
    if music.is_some_and(|m| m.video_id == plain.video_id) {
        return true;
    }
    let trusted = plain
        .uploader
        .as_deref()
        .is_some_and(|u| is_trusted_uploader(u, artist));
    let duration_ok = match (plain.duration, expected_duration) {
        (Some(c), Some(e)) => c.abs_diff(e) <= DURATION_TOLERANCE_SECS,
        (Some(_), None) => true,
        (None, _) => false,
    };
    trusted && duration_ok
}

// The single source of truth for "what audio does this download use" —
// called from `download.rs::run_audio_pipeline` instead of the track's
// analyze-time `preview_url`.
//
// Tries YouTube Music first (`find_youtube_music_match`), whose index leans
// toward clean official uploads; an album-confirmed match there is returned
// immediately. Otherwise plain YouTube search also runs (official-audio/
// video biased first, then bare; `search_youtube_official_first`) and the two
// picks are reconciled via `plain_corroborates`. Both tiers score candidates
// the same way (`match_score`) instead of trusting search rank, unlike
// `search_youtube`/`search_youtube_raw` (the analyze-time `preview_url`),
// which can be a live cut, a reaction video or an unrelated song.
//
// Returns `None` when neither tier clears the bar: "track not found" beats a
// track that plays the wrong song.
//
// `expected_album` is the real album/single from source metadata (Spotify);
// pass "" when unknown (always the case for tracks sourced from a YouTube
// playlist). When known, `best_scored_match` confirms a candidate on a match,
// discards a different part/volume of the release, and merely ranks any other
// mismatch lower.
pub async fn find_validated_audio_match(
    app: &HostRef,
    title: &str,
    artist: &str,
    expected_duration: Option<u32>,
    expected_album: &str,
) -> Option<YoutubeMatch> {
    let expected_album = Some(expected_album).filter(|a| !a.trim().is_empty());
    let music_match =
        find_youtube_music_match(app, title, artist, expected_duration, expected_album).await;

    if let Some(m) = music_match.as_ref().filter(|m| m.album_confirmed) {
        logger::info(format!(
            "[Match] [FINAL PICK] (YouTube Music tier, album confirmed): \"{}\" — {}",
            m.result.title.as_deref().unwrap_or("?"),
            m.result.url
        ));
        return Some(m.result.clone());
    }

    // No album confirmation. A Music-tier pick is then vouched for by a single
    // `fetch_full_video_info` call (its flat entries never carry duration or
    // uploader), and title/artist/duration can all pass on a different
    // recording under a copied title. So cross-check against plain YouTube,
    // whose results carry flat duration+uploader.
    if music_match.is_none() {
        logger::info(
            "[Match] YouTube Music tier produced nothing, trying plain YouTube search".to_string(),
        );
    } else {
        logger::info("[Match] No confirmed album match — cross-checking plain YouTube search before committing to the Music-tier pick".to_string());
    }
    let plain_match =
        search_youtube_official_first(app, title, artist, expected_duration, expected_album).await;

    // `youtube.com` (unlike `music.youtube.com`) exposes `album`, so this is
    // where a genuine album confirmation can still fire.
    if let Some(m) = plain_match.as_ref().filter(|m| m.album_confirmed) {
        logger::info(format!(
            "[Match] [FINAL PICK] (plain YouTube tier, album confirmed): \"{}\" — {}",
            m.result.title.as_deref().unwrap_or("?"),
            m.result.url
        ));
        return Some(m.result.clone());
    }

    // Plain overrides Music only when it actually corroborates (see
    // `plain_corroborates`). Otherwise the Music pick stands — it already
    // passed real title/duration/album checks. Plain is still the last resort
    // when Music found nothing, labelled so the log shows it's unvouched.
    // A Music pick with no artist evidence (`weak`) also yields to any plain
    // pick that does credit the artist.
    let music_weak = music_match.as_ref().is_some_and(|m| m.weak);
    let plain_wins = plain_match.as_ref().is_some_and(|p| {
        plain_corroborates(
            &p.result,
            music_match.as_ref().map(|m| &m.result),
            artist,
            expected_duration,
        ) || (music_weak && !p.weak)
    });
    let (chosen, tier) = if plain_wins {
        (plain_match.map(|m| m.result), "plain YouTube, preferred")
    } else if let Some(m) = music_match {
        (Some(m.result), "YouTube Music")
    } else {
        (
            plain_match.map(|m| m.result),
            "plain YouTube, uncorroborated",
        )
    };

    match &chosen {
        Some(m) => logger::info(format!(
            "[Match] [FINAL PICK] ({tier} tier, no confirmed album): \"{}\" — {}",
            m.title.as_deref().unwrap_or("?"),
            m.url
        )),
        None => logger::info("[Match] Nothing validated on either tier".to_string()),
    }
    chosen
}

const FALLBACK_COVER: &str = "";

#[derive(Default, Deserialize)]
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

// Every full lookup is a separate yt-dlp process (~12 s in practice), so they
// are (a) capped process-wide — matching verifies several candidates per track
// across parallel workers, and unbounded fan-out gets throttled by YouTube —
// and (b) cached by video id: the same id turned up repeatedly across one
// playlist run, and the post-pick metadata fetch (`fetch_music_metadata`)
// re-reads the very video that was just verified. Only the raw JSON line is
// cached, and only on success, so a transient failure is retried.
const INFO_LOOKUP_CONCURRENCY: usize = 6;
const INFO_CACHE_MAX_ENTRIES: usize = 1024;
static INFO_LOOKUP_PERMITS: Lazy<Semaphore> = Lazy::new(|| Semaphore::new(INFO_LOOKUP_CONCURRENCY));
static INFO_CACHE: Lazy<Mutex<HashMap<String, String>>> = Lazy::new(|| Mutex::new(HashMap::new()));

// The launcher runs one CLI process per album/single, so the HashMap above
// only helps inside a single process. A small shared on-disk cache lets later
// processes reuse the same raw yt-dlp entries instead of paying ~12 s again.
const INFO_DISK_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

pub(crate) fn info_cache_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("SONIC_INFO_CACHE_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    ProjectDirs::from("", "", "Sonic Ripper")
        .map(|dirs| dirs.cache_dir().join("yt-info"))
}

// The launcher gives each run a private TMPDIR, so `cookie_args()` contains a
// different cookie *path* every time. Hashing every byte is also too strict:
// yt-dlp rewrites SIDCC/VISITOR_* tokens and their expiries on each run even
// though the account is unchanged. Fingerprint the stable auth cookies only.
const VOLATILE_COOKIE_NAMES: &[&str] = &[
    "SIDCC",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
];

fn hash_cookie_identity<H: Hasher>(hasher: &mut H) {
    let state = YOUTUBE_COOKIES.lock().unwrap();
    if let Some(path) = &state.cookies_path {
        "file".hash(hasher);
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let mut stable: Vec<(String, String, String)> = text
                    .lines()
                    .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
                    .filter_map(|line| {
                        let fields: Vec<&str> = line.split('\t').collect();
                        if fields.len() < 7 {
                            return None;
                        }
                        let name = fields[5].trim();
                        if VOLATILE_COOKIE_NAMES.contains(&name) {
                            return None;
                        }
                        Some((
                            fields[0].trim().to_string(),
                            name.to_string(),
                            fields[6].trim().to_string(),
                        ))
                    })
                    .collect();
                if stable.is_empty() {
                    bytes.hash(hasher);
                } else {
                    stable.sort();
                    stable.hash(hasher);
                }
            }
            // Unreadable cookie file: fall back to its path so the cache is
            // invalidated rather than silently reused with unknown cookies.
            Err(_) => path.hash(hasher),
        }
    } else if let Some(browser) = &state.cookies_from_browser {
        "browser".hash(hasher);
        browser.hash(hasher);
    } else {
        "none".hash(hasher);
    }
}

fn info_cache_key(app: &HostRef, video_id: &str) -> Option<PathBuf> {
    let dir = info_cache_dir()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // Cookies and the JS runtime change which metadata yt-dlp can extract.
    hash_cookie_identity(&mut hasher);
    js_runtime_args(app).hash(&mut hasher);
    let safe_id: String = video_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    Some(dir.join(format!("{}-{:.016x}.json", safe_id, hasher.finish())))
}

fn read_info_disk_cache(app: &HostRef, video_id: &str) -> Option<String> {
    let path = info_cache_key(app, video_id)?;
    let metadata = std::fs::metadata(&path).ok()?;
    let age = SystemTime::now().duration_since(metadata.modified().ok()?).ok()?;
    if age > INFO_DISK_CACHE_TTL {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn write_info_disk_cache(app: &HostRef, video_id: &str, raw: &str) {
    let Some(path) = info_cache_key(app, video_id) else { return };
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    // Several CLI processes may finish the same track at once; write to a
    // private file and rename so no reader ever sees a partial entry.
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = dir.join(format!(
        ".cache-{}-{}-{}.tmp",
        std::process::id(),
        stamp,
        path.file_name().and_then(|n| n.to_str()).unwrap_or("entry")
    ));
    if std::fs::write(&temp, raw).is_ok() {
        if std::fs::rename(&temp, &path).is_err() {
            let _ = std::fs::remove_file(&temp);
        }
    } else {
        let _ = std::fs::remove_file(&temp);
    }
}

static IN_FLIGHT_INFO: Lazy<Mutex<HashMap<String, Arc<tokio::sync::OnceCell<Option<String>>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

async fn fetch_full_video_info(
    app: &HostRef,
    video_id: &str,
    label: &str,
) -> Option<YtDlpFullEntry> {
    let mem_cached = INFO_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(video_id)
        .cloned();
    let cached = match mem_cached {
        Some(raw) => Some(raw),
        None => {
            let app_c = app.clone();
            let vid_c = video_id.to_string();
            tokio::task::spawn_blocking(move || read_info_disk_cache(&app_c, &vid_c))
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
                .insert(video_id.to_string(), raw);
            logger::info(format!(
                "[YouTube] Found track \"{label}\" ({video_id}) (cached lookup)"
            ));
            return Some(entry);
        }
    }

    let cell = {
        let mut inflight = IN_FLIGHT_INFO
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inflight
            .entry(video_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new()))
            .clone()
    };

    let raw_opt = cell
        .get_or_init(|| async {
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
            let raw_line = stdout.lines().find(|line| {
                serde_json::from_str::<YtDlpFullEntry>(line).is_ok()
            });
            raw_line.map(|line| {
                let raw = line.to_string();
                let mut cache = INFO_CACHE
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if cache.len() >= INFO_CACHE_MAX_ENTRIES {
                    cache.clear();
                }
                cache.insert(video_id.to_string(), raw.clone());
                let app_c = app.clone();
                let vid_c = video_id.to_string();
                let raw_c = raw.clone();
                tokio::task::spawn_blocking(move || write_info_disk_cache(&app_c, &vid_c, &raw_c));
                raw
            })
        })
        .await
        .clone();

    {
        let mut inflight = IN_FLIGHT_INFO
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inflight
            .get(video_id)
            .is_some_and(|current| Arc::ptr_eq(current, &cell))
        {
            inflight.remove(video_id);
        }
    }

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

fn year_from_full_entry(entry: &YtDlpFullEntry) -> Option<String> {
    if let Some(y) = entry.release_year {
        return Some(y.to_string());
    }
    entry.release_date.as_ref().and_then(|d| {
        let year: String = d.chars().take(4).collect();
        (year.chars().count() == 4).then_some(year)
    })
}

fn full_entry_artist(info: &YtDlpFullEntry) -> Option<String> {
    let title = info
        .track
        .as_deref()
        .or(info.title.as_deref())
        .unwrap_or("");
    let filtered = performer_credits(info, &[], title);
    (!filtered.is_empty()).then_some(filtered)
}

static FEAT_RE: Lazy<regex::Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)[\(\[]\s*(?:feat|ft|featuring|with)\.?\s+([^\)\]]+)[\)\]]|\b(?:feat|ft|featuring)\.?\s+(.+)$",
    )
    .unwrap()
});

static FEAT_SPLIT_RE: Lazy<regex::Regex> =
    Lazy::new(|| regex::Regex::new(r"(?i)\s*(?:,|&|\+|\band\b|\bx\b)\s*").unwrap());

pub(crate) fn featured_from_title(title: &str) -> Vec<String> {
    let Some(caps) = FEAT_RE.captures(title) else {
        return Vec::new();
    };
    let raw = caps
        .get(1)
        .or_else(|| caps.get(2))
        .map(|m| m.as_str())
        .unwrap_or("");
    FEAT_SPLIT_RE
        .split(raw)
        .map(|s| {
            s.trim()
                .trim_matches(|c| c == '.' || c == ')' || c == ']')
                .trim()
        })
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn contains_artist_credit(csv: &str, candidate: &str) -> bool {
    let candidate = candidate.trim();
    !candidate.is_empty()
        && csv
            .split(',')
            .any(|part| part.trim().eq_ignore_ascii_case(candidate))
}

// Appends featured artists named in `title` that `artist` doesn't already credit.
fn merge_featured_artists(artist: &str, title: &str) -> String {
    let mut out = artist.trim().to_string();
    for name in featured_from_title(title) {
        if !contains_artist_credit(&out, &name) {
            if !out.is_empty() {
                out.push_str(", ");
            }
            out.push_str(&name);
        }
    }
    out
}

static LEGAL_CREDIT_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"^\s*(?:[A-Za-z]\.\s+)+[A-Za-z][A-Za-z'’\-]*(?:\s+[A-Za-z][A-Za-z'’\-]*)*\s*$",
    )
    .unwrap()
});
static ROLE_LEAD_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)^\s*(?:producer|prod\.?|writer|written\s+by|composer|lyricist|songwriter|mixer|mixed\s+by|engineer|mastering|remixer|arranger|arr\.?|programming|host|narrator|dj|feat\.?|featuring|ft\.?)(?:\b|:)",
    )
    .unwrap()
});
static ROLE_TAIL_RE: Lazy<Regex> = Lazy::new(|| {
    regex::Regex::new(
        r"(?i)\b(?:producer|writer|composer|lyricist|songwriter|mixer|engineer|remixer|arranger|programming|mastering|director|coordinator)\s*$",
    )
    .unwrap()
});
static CREDIT_VALUE_SPLIT_RE: Lazy<Regex> =
    Lazy::new(|| regex::Regex::new(r"\s*(?:,|/|;)\s*").unwrap());

pub(crate) fn push_unique_credit(out: &mut Vec<String>, name: String) {
    let name = name.trim().to_string();
    if !name.is_empty() && !out.iter().any(|v| v.eq_ignore_ascii_case(&name)) {
        out.push(name);
    }
}

pub(crate) fn is_placeholder_credit(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "unknown" | "various" | "various artists" | "none" | "n/a" | "copyright control"
    )
}

pub(crate) fn is_inverted_or_alias_credit(name: &str, primary_candidates: &[String]) -> bool {
    let trimmed = name.trim();
    if trimmed.contains(',')
        && trimmed.chars().any(|c| c.is_ascii_alphabetic())
        && trimmed == trimmed.to_uppercase()
    {
        return true;
    }
    if let Some((last, first)) = trimmed.split_once(',') {
        let reordered = format!("{} {}", first.trim(), last.trim());
        if primary_candidates
            .iter()
            .any(|p| p.eq_ignore_ascii_case(reordered.trim()))
        {
            return true;
        }
    }
    false
}

fn normalize_role_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn is_explicit_performer_label(label: &str) -> bool {
    matches!(
        label,
        "main artist"
            | "primary artist"
            | "featured artist"
            | "featured performance"
            | "featured vocals"
            | "artist"
    )
}

fn is_non_performer_role_label(label: &str) -> bool {
    if is_explicit_performer_label(label) || label == "associated performer" || label == "released on"
    {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "producer",
        "production",
        "additionalproducer",
        "writer",
        "written",
        "composer",
        "composed",
        "lyricist",
        "songwriter",
        "author",
        "adapter",
        "arranger",
        "arranged",
        "hornarranger",
        "stringarranger",
        "recordingarranger",
        "mixer",
        "mixed",
        "mixing",
        "re-mixer",
        "remixer",
        "mastering",
        "mastered",
        "masterer",
        "engineer",
        "programmer",
        "programming",
        "drumprogrammer",
        "studio personnel",
        "a&r",
        "a& r",
        "aandr",
        "a and r",
        "aand radministrator",
        "artwork",
        "publisher",
        "legal",
        "manager",
        "marketing",
        "contractor",
        "orchestracontractor",
        "translator",
        "musician",
        "instrumentation",
        "instruments",
        "background vocal",
        "backing vocal",
        "additionalvocalist",
        "bassvocalist",
        "rapvocalist",
        "chorus",
        "conductor",
        "stringsconductor",
        "director",
        "coordinator",
        "technician",
        "editor",
        "beats",
        "dj",
        "host",
        "narrator",
        "vocals",
        "vocalist",
        "drums",
        "bass",
        "guitar",
        "keyboards",
        "piano",
        "organ",
        "percussion",
        "strings",
        "horn",
        "trumpet",
        "saxophone",
        "violin",
        "cello",
        "flute",
        "harmonica",
        "harp",
        "synthesizer",
        "cinematography",
        "color grading",
        "styling",
        "vfx",
    ];
    KEYWORDS.iter().any(|kw| label.contains(kw))
}

fn split_credit_values(raw: &str, out: &mut Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    push_unique_credit(out, trimmed.to_string());
    for part in CREDIT_VALUE_SPLIT_RE.split(trimmed) {
        let part = part.trim();
        if !part.is_empty() {
            push_unique_credit(out, part.to_string());
        }
    }
}

fn description_role_names(info: &YtDlpFullEntry) -> Vec<String> {
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        if is_non_performer_role_label(&label) {
            split_credit_values(raw_value, &mut out);
        }
    }
    out
}

fn description_performer_names(info: &YtDlpFullEntry) -> Vec<String> {
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        let value = raw_value.trim();
        if value.is_empty() {
            continue;
        }
        if is_explicit_performer_label(&label) {
            for part in CREDIT_VALUE_SPLIT_RE.split(value) {
                let part = part.trim();
                if !part.is_empty() && !is_placeholder_credit(part) {
                    push_unique_credit(&mut out, part.to_string());
                }
            }
        } else if label == "associated performer" {
            // Only extract featured-style lines ("X feat. Y & Z"); plain
            // Associated Performer entries are often session musicians.
            if let Some(caps) = FEAT_RE.captures(value) {
                let full_match = caps.get(0).map(|m| m.start()).unwrap_or(value.len());
                let lead = value[..full_match].trim();
                if !lead.is_empty() && !is_placeholder_credit(lead) {
                    push_unique_credit(&mut out, lead.to_string());
                }
                for feat in featured_from_title(value) {
                    if !is_placeholder_credit(&feat) {
                        push_unique_credit(&mut out, feat);
                    }
                }
            }
        }
    }
    out
}

fn initials_match_credit(short: &str, full: &str) -> bool {
    if !LEGAL_CREDIT_RE.is_match(short) {
        return false;
    }
    let short = short.trim();
    let initial = short.chars().next().unwrap_or(' ').to_ascii_lowercase();
    let surname = short
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let full = full.trim().to_ascii_lowercase();
    surname.len() > 1 && full.starts_with(initial) && full.ends_with(&surname)
}

fn strip_label_suffix(role: &str) -> &str {
    const SUFFIXES: &[&str] = &[
        " records",
        " recordings",
        " music",
        " muzik",
        " productions",
        " production",
        " entertainment",
        " publishing",
        " group",
        " ltd",
        " llc",
        " inc",
    ];
    let mut cur = role.trim();
    loop {
        let lower = cur.to_ascii_lowercase();
        let Some(suffix) = SUFFIXES.iter().find(|s| lower.ends_with(*s)) else {
            return cur;
        };
        let next = cur[..cur.len() - suffix.len()].trim();
        if next.is_empty() {
            return cur;
        }
        cur = next;
    }
}

pub(crate) fn role_lead_matches(name: &str) -> bool {
    ROLE_LEAD_RE.is_match(name)
}

pub(crate) fn production_role_names(info: &YtDlpFullEntry) -> Vec<String> {
    const PROD_KEYWORDS: &[&str] = &[
        "producer",
        "production",
        "additionalproducer",
        "arranger",
        "arranged",
        "hornarranger",
        "stringarranger",
        "recordingarranger",
        "mixer",
        "mixed",
        "mixing",
        "re-mixer",
        "remixer",
        "mastering",
        "mastered",
        "masterer",
        "engineer",
        "programmer",
        "programming",
        "drumprogrammer",
        "studio personnel",
        "a&r",
        "a& r",
        "aandr",
        "a and r",
        "aand radministrator",
        "artwork",
        "publisher",
        "legal",
        "manager",
        "marketing",
        "contractor",
        "orchestracontractor",
        "director",
        "coordinator",
        "technician",
        "editor",
        "beats",
    ];
    let Some(description) = info.description.as_deref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in description.lines() {
        let Some((raw_label, raw_value)) = line.trim().split_once(':') else {
            continue;
        };
        let label = normalize_role_label(raw_label);
        if !is_explicit_performer_label(&label)
            && label != "associated performer"
            && label != "released on"
            && PROD_KEYWORDS.iter().any(|kw| label.contains(kw))
        {
            split_credit_values(raw_value, &mut out);
        }
    }
    out
}

pub(crate) fn is_non_performer_credit(name: &str, role_names: &[String], primary_candidates: &[String]) -> bool {
    let name = name.trim();
    if is_placeholder_credit(name) {
        return true;
    }
    if ROLE_LEAD_RE.is_match(name) || ROLE_TAIL_RE.is_match(name) {
        return true;
    }
    if LEGAL_CREDIT_RE.is_match(name) {
        return true;
    }
    if is_inverted_or_alias_credit(name, primary_candidates) {
        return true;
    }
    role_names.iter().any(|role| {
        role.eq_ignore_ascii_case(name)
            || strip_label_suffix(role).eq_ignore_ascii_case(name)
            || initials_match_credit(name, role)
    })
}

// YTM's `artists` list often mixes writers, producers, engineers, and legal
// aliases alongside performers (for example "Buju Banton, Anthony St Aubyn
// Kelly, Mark Myrie" or "Don Carlos, CARLOS, DON, Arr: PALMER, ROBERT"). Keep
// only primary + featured artists: explicit performer hints, YTM-credited
// performers that aren't contradicted by production roles in the description,
// Topic-channel artist names, channel names matching a credited artist,
// `Main Artist` / `Featured Artist` description credits, featured names in the
// title, and the track's primary non-role credit.
pub(crate) fn performer_credits(info: &YtDlpFullEntry, hints: &[String], title: &str) -> String {
    performer_credits_with_ytm(info, hints, &[], title)
}

pub(crate) fn performer_credits_with_ytm(
    info: &YtDlpFullEntry,
    hints: &[String],
    ytm_credits: &[String],
    title: &str,
) -> String {
    let raw: Vec<&str> = info
        .artists
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let raw = if raw.is_empty() {
        info.artist
            .as_deref()
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect()
    } else {
        raw
    };

    let role_names = description_role_names(info);
    let prod_roles = production_role_names(info);
    let mut allowed: Vec<String> = Vec::new();
    for hint in hints {
        if !is_placeholder_credit(hint) {
            push_unique_credit(&mut allowed, hint.clone());
        }
    }
    let explicit_performers = description_performer_names(info);
    let has_explicit_performers = !explicit_performers.is_empty();
    for name in explicit_performers {
        push_unique_credit(&mut allowed, name);
    }
    for credit in ytm_credits {
        let credit = credit.trim();
        if credit.is_empty() || is_placeholder_credit(credit) {
            continue;
        }
        if allowed.iter().any(|p| p.eq_ignore_ascii_case(credit))
            || !is_non_performer_credit(credit, &prod_roles, &allowed)
        {
            push_unique_credit(&mut allowed, credit.to_string());
        }
    }
    for raw_channel in [info.channel.as_deref(), info.uploader.as_deref()]
        .into_iter()
        .flatten()
    {
        let Some(name) = artist_from_uploader(raw_channel) else {
            continue;
        };
        if is_placeholder_credit(&name) {
            continue;
        }
        // Only trust a channel/uploader unconditionally when it is a `- Topic`
        // artist channel or when `raw` has no artist credits at all; otherwise
        // non-Topic channel handles/aliases (like "VybzKartelRadio" or
        // "Donald Glover") are only protected if they already appear in `raw`.
        if is_topic_channel(raw_channel.trim())
            || raw.is_empty()
            || raw.iter().any(|r| r.eq_ignore_ascii_case(&name))
        {
            push_unique_credit(&mut allowed, name);
        }
    }
    for title_source in [
        Some(title),
        info.track.as_deref(),
        info.title.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        for name in featured_from_title(title_source) {
            if !is_placeholder_credit(&name) {
                push_unique_credit(&mut allowed, name);
            }
        }
    }

    if !has_explicit_performers {
        if let Some(primary) = raw.iter().copied().find(|name| {
            allowed.iter().any(|p| p.eq_ignore_ascii_case(name))
                || !is_non_performer_credit(name, &role_names, &allowed)
        }) {
            push_unique_credit(&mut allowed, primary.to_string());
        }
    }

    let mut kept: Vec<String> = Vec::new();
    for name in raw {
        if allowed.iter().any(|p| p.eq_ignore_ascii_case(name)) {
            push_unique_credit(&mut kept, name.to_string());
        }
    }
    for name in allowed {
        push_unique_credit(&mut kept, name);
    }
    kept.join(", ")
}

const YOUTUBE_ENRICH_CONCURRENCY: usize = 6;

// Applies one video's album-level data to every track of an album playlist.
// Official album playlists (`OLAK5uy...`) share album, release year and cover
// across all tracks, so the per-track lookups only repeated the same answer.
// The album artist is the playlist's single artist; for a compilation (track
// artists differ) it is "Various Artists" rather than whoever is listed first.
fn apply_album_metadata(
    tracks: &mut [Track],
    info: &YtDlpFullEntry,
    playlist_album: &str,
    hints: &[String],
) {
    let album = info
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .unwrap_or(playlist_album)
        .to_string();
    let year = year_from_full_entry(info);
    let cover = pick_best_thumbnail(&info.thumbnails, &info.thumbnail);

    let first_artist = tracks.first().map(|t| t.artist.clone());
    let uniform = tracks
        .iter()
        .all(|t| Some(&t.artist) == first_artist.as_ref());
    let clean_entry_artist = {
        let title = info
            .track
            .as_deref()
            .or(info.title.as_deref())
            .unwrap_or("");
        let filtered = performer_credits(info, hints, title);
        (!filtered.is_empty()).then_some(filtered)
    };
    let album_artist = if uniform {
        clean_entry_artist.or_else(|| first_artist.filter(|a| a != "Unknown Artist"))
    } else {
        Some("Various Artists".to_string())
    };

    for track in tracks.iter_mut() {
        track.album = album.clone();
        if track.year.is_empty() {
            if let Some(year) = &year {
                track.year = year.clone();
            }
        }
        if track.album_artist.is_none() {
            track.album_artist = album_artist.clone();
        }
        if let Some(cover) = &cover {
            track.cover_url = cover.clone();
        }
    }
}

// Backfills release year, album and cover (plus a clean artist/title where
// YouTube Music catalogues the song) for tracks resolved straight from YouTube
// — i.e. when there's no Spotify metadata to draw on at all, such as a pasted
// YouTube playlist link. The track list displays these fields, so this runs at
// analyze time. Needs a non-flat yt-dlp call per track, so it's only worth
// paying for on tracks that are actually going to be used — not disposable
// search-result candidates (see `direct_search_tracks`, which skips this).
//
// `album_name` is `Some` for an album playlist: then ONE lookup (the first
// track) supplies album, year and cover for all of them (`apply_album_metadata`).
// Every lookup is cached by video id (see `fetch_full_video_info`), so the
// download step does not repeat it.
//
// Emits the second half of the combined analyze-progress bar (see
// `run_yt_dlp_streaming`'s `has_second_phase`): listing filled 0–N, this fills N–2N,
// so the bar keeps moving smoothly instead of freezing at "N of N" while this runs.
async fn enrich_tracks_with_youtube_metadata(
    app: &HostRef,
    tracks: &mut [Track],
    album_name: Option<&str>,
    hints: &[String],
    ytm_credits: &[String],
) {
    let listing_total = tracks.len() as u32;
    let overall_total = (listing_total * 2).max(1);
    let emit_progress = |done: u32| {
        emit(
            app,
            "analyze-progress",
            AnalyzeProgress {
                completed: listing_total + done,
                total: overall_total,
            },
        );
    };

    let mut album_applied = false;
    if let (Some(album_name), Some(first)) = (album_name, tracks.first()) {
        let (first_id, first_title) = (first.id.clone(), first.title.clone());
        if let Some(info) = fetch_full_video_info(app, &first_id, &first_title).await {
            apply_album_metadata(tracks, &info, album_name, hints);
            album_applied = true;
        }
    }

    let semaphore = Arc::new(Semaphore::new(YOUTUBE_ENRICH_CONCURRENCY));
    let mut handles = Vec::with_capacity(tracks.len());
    for (i, track) in tracks.iter().enumerate() {
        let video_id = track.id.clone();
        let title = track.title.clone();
        let sem = semaphore.clone();
        let app = app.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let info = fetch_full_video_info(&app, &video_id, &title).await;
            (i, info)
        }));
    }

    let mut enrich_completed: u32 = 0;
    for handle in handles {
        if let Ok((i, Some(info))) = handle.await {
            logger::info(format!(
              "[Enrich] \"{}\": artist={:?}, artists={:?}, uploader={:?}, current track.artist={:?}",
              info.title.as_deref().unwrap_or("?"),
              info.artist,
              info.artists,
              info.uploader,
              tracks.get(i).map(|t| t.artist.as_str()),
            ));
            if let Some(track) = tracks.get_mut(i) {
                let raw_title = track.title.clone();
                let info_artist = full_entry_artist(&info);
                let info_performers =
                    performer_credits_with_ytm(&info, hints, ytm_credits, &raw_title);
                let info_track = info
                    .track
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);

                if !album_applied {
                    if track.year.is_empty() {
                        if let Some(year) = year_from_full_entry(&info) {
                            track.year = year;
                        }
                    }
                    if let Some(album) = info
                        .album
                        .as_deref()
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                    {
                        track.album = album.to_string();
                        if track.album_artist.is_none() {
                            track.album_artist = info_artist.clone();
                        }
                    }
                    if let Some(song) = info_track {
                        track.title = song;
                    }
                    if let Some(cover) = pick_best_thumbnail(&info.thumbnails, &info.thumbnail) {
                        track.cover_url = cover;
                    }
                }

                if !info_performers.is_empty() {
                    track.artist = info_performers;
                }
                track.artist = merge_featured_artists(&track.artist, &raw_title);
                track.artist = merge_featured_artists(&track.artist, &track.title);
            }
        }

        enrich_completed += 1;
        emit_progress(enrich_completed);
    }
}

// The artist a channel name implies. "<Artist> - Topic" is YouTube's auto
// channel for official audio, so the suffix is not part of the name (tags and
// filenames used to read "Rema - Topic"). Placeholder Topic channels
// ("Release - Topic") imply no artist at all.
pub(crate) fn artist_from_uploader(uploader: &str) -> Option<String> {
    let name = uploader.trim();
    if name.is_empty() || is_placeholder_topic_channel(name) {
        return None;
    }
    if is_topic_channel(name) {
        // The suffix is ASCII; `get` keeps odd Unicode names from panicking.
        let cut = name.len().checked_sub("- topic".len())?;
        let base = name.get(..cut)?.trim_end();
        return (!base.is_empty()).then(|| base.to_string());
    }
    Some(name.to_string())
}

// A track that came straight from YouTube (pasted video/playlist link or a
// direct search result) carries its own source video: `entries_to_tracks` makes
// its id the video id and its preview_url that video's URL. Spotify tracks get
// a random id, so for them this is `None` and the matcher must search.
//
// The user chose this exact video, so downloads use it as-is instead of
// re-searching with a title/artist taken from the video itself ("X - Song
// (Official Video)" by "Y - Topic").
pub fn source_video_match(track: &Track) -> Option<YoutubeMatch> {
    let video_id = extract_youtube_id(track.preview_url.as_deref()?)?;
    if video_id != track.id {
        return None;
    }
    Some(YoutubeMatch {
        url: format!("https://www.youtube.com/watch?v={video_id}"),
        video_id,
        duration: Some(track.duration),
        thumbnail: None,
        title: Some(track.title.clone()),
        uploader: Some(track.artist.clone()),
    })
}

fn entries_to_tracks(entries: Vec<YtDlpFlatEntry>, fallback_title: &str) -> Vec<Track> {
    let matches: Vec<YoutubeMatch> = entries.into_iter().filter_map(entry_to_match).collect();
    let total = matches.len() as u32;

    matches
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let title = m.title.unwrap_or_else(|| fallback_title.to_string());
            let base = m
                .uploader
                .as_deref()
                .and_then(artist_from_uploader)
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let artist = if base == "Unknown Artist" {
                base
            } else {
                merge_featured_artists(&base, &title)
            };
            Track {
                id: m.video_id.clone(),
                title,
                artist,
                album: String::new(),
                album_artist: None,
                year: String::new(),
                track_number: (i as u32) + 1,
                total_tracks: total,
                duration: m.duration.unwrap_or(180),
                cover_url: m.thumbnail.unwrap_or_else(|| FALLBACK_COVER.to_string()),
                preview_url: Some(m.url),
                not_found_on_youtube: false,
            }
        })
        .collect()
}

// Multi-result direct search. Returns up to `DIRECT_SEARCH_LIMIT` tracks.
pub async fn direct_search_tracks(app: &HostRef, query: &str) -> Vec<Track> {
    let entries = run_yt_dlp_search_streaming(app, query, DIRECT_SEARCH_LIMIT).await;
    entries_to_tracks(entries, query)
}

pub async fn resolve_youtube_url(app: &HostRef, url: &str, hints: &[String]) -> Vec<Track> {
    resolve_youtube_url_with_credits(app, url, hints, &[]).await
}

pub async fn resolve_youtube_url_with_credits(
    app: &HostRef,
    url: &str,
    hints: &[String],
    ytm_credits: &[String],
) -> Vec<Track> {
    let Some(video_id) = extract_youtube_id(url) else {
        return Vec::new();
    };
    let canonical = format!("https://www.youtube.com/watch?v={video_id}");
    let entries = run_yt_dlp_direct(app, &canonical).await;
    let mut tracks = entries_to_tracks(entries, url);
    enrich_tracks_with_youtube_metadata(app, &mut tracks, None, hints, ytm_credits).await;
    tracks
}

fn drop_excluded_tracks(tracks: Vec<Track>, excluded_ids: &[String]) -> Vec<Track> {
    if excluded_ids.is_empty() {
        return tracks;
    }
    let excluded: HashSet<String> = excluded_ids.iter().cloned().collect();
    let mut kept: Vec<Track> = tracks
        .into_iter()
        .filter(|track| !excluded.contains(&track.id))
        .collect();
    let total = kept.len() as u32;
    for (position, track) in kept.iter_mut().enumerate() {
        track.track_number = position as u32 + 1;
        track.total_tracks = total;
    }
    kept
}

pub async fn resolve_youtube_playlist(
    app: &HostRef,
    url: &str,
    hints: &[String],
    excluded_ids: &[String],
) -> (String, bool, Vec<Track>) {
    resolve_youtube_playlist_with_credits(app, url, hints, excluded_ids, &[]).await
}

pub async fn resolve_youtube_playlist_with_credits(
    app: &HostRef,
    url: &str,
    hints: &[String],
    excluded_ids: &[String],
    ytm_credits: &[String],
) -> (String, bool, Vec<Track>) {
    let Some(playlist_id) = extract_youtube_playlist_id(url) else {
        return (url.to_string(), false, Vec::new());
    };
    let canonical = format!("https://www.youtube.com/playlist?list={playlist_id}");
    let entries = run_yt_dlp_direct_streaming(app, &canonical).await;

    let is_album = playlist_id.starts_with("OLAK5uy");
    let raw_title = entries
        .first()
        .and_then(|e| e.playlist_title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "YouTube Playlist".to_string());
    let playlist_name = raw_title
        .strip_prefix("Album - ")
        .map(str::to_string)
        .unwrap_or(raw_title);

    let tracks = entries_to_tracks(entries, &playlist_name);
    // Filter before metadata enrichment so duplicate album tracks never get a
    // lookup, let alone a download.
    let mut tracks = drop_excluded_tracks(tracks, excluded_ids);
    // An album playlist shares album/year/cover across tracks: one lookup, not N.
    let album_name = is_album.then_some(playlist_name.as_str());
    enrich_tracks_with_youtube_metadata(app, &mut tracks, album_name, hints, ytm_credits).await;
    (playlist_name, is_album, tracks)
}

pub async fn enrich_track(
    app: &HostRef,
    item: &ScrapedTrackItem,
    id: String,
    track_number: u32,
    total_tracks: u32,
) -> Track {
    let album = item.album.clone().unwrap_or_default();
    let album_artist = item.album_artist.clone();
    let year = item.release_year.clone().unwrap_or_default();

    match search_youtube(app, &item.title, &item.artist).await {
        Some(m) => Track {
            id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            album,
            album_artist,
            year,
            track_number,
            total_tracks,
            duration: item.duration.or(m.duration).unwrap_or(180),
            cover_url: item
                .cover_url
                .clone()
                .or(m.thumbnail)
                .unwrap_or_else(|| FALLBACK_COVER.to_string()),
            preview_url: Some(m.url),
            not_found_on_youtube: false,
        },
        None => Track {
            id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            album,
            album_artist,
            year,
            track_number,
            total_tracks,
            duration: item.duration.unwrap_or(180),
            cover_url: item
                .cover_url
                .clone()
                .unwrap_or_else(|| FALLBACK_COVER.to_string()),
            preview_url: None,
            not_found_on_youtube: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{BoxFuture, Host};

    static INFO_CACHE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TestHost;

    impl Host for TestHost {
        fn data_dir(&self) -> PathBuf {
            PathBuf::new()
        }
        fn app_version(&self) -> String {
            "test".to_string()
        }
        fn emit(&self, _event: &str, _payload: serde_json::Value) {}
        fn registry(&self) -> Arc<crate::cancel::DownloadRegistry> {
            Arc::new(crate::cancel::DownloadRegistry::default())
        }
        fn run_output(
            &self,
            _name: &str,
            _args: Vec<String>,
        ) -> BoxFuture<'_, std::io::Result<crate::host::ProcessOutput>> {
            Box::pin(async { Err(std::io::Error::other("not used")) })
        }
        fn spawn_stream(
            &self,
            _name: &str,
            _args: Vec<String>,
        ) -> std::io::Result<crate::host::SpawnedProcess> {
            Err(std::io::Error::other("not used"))
        }
        fn resolve_binary(&self, _name: &str) -> Option<PathBuf> {
            None
        }
    }

    #[test]
    fn full_info_disk_cache_is_shared_between_readers() {
        let _guard = INFO_CACHE_TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().expect("temp cache dir");
        std::env::set_var("SONIC_INFO_CACHE_DIR", dir.path());
        let host: HostRef = Arc::new(TestHost);
        let raw = r#"{"id":"abc","title":"Track"}"#;
        write_info_disk_cache(&host, "abc", raw);
        assert_eq!(read_info_disk_cache(&host, "abc").as_deref(), Some(raw));
        assert_eq!(read_info_disk_cache(&host, "other"), None);
        std::env::remove_var("SONIC_INFO_CACHE_DIR");
    }

    #[test]
    fn info_cache_key_ignores_volatile_cookie_rotation() {
        let _guard = INFO_CACHE_TEST_LOCK.lock().unwrap();
        let dir = tempfile::tempdir().expect("temp cookie dir");
        let stable = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n";
        let first_path = dir.path().join("first.txt");
        let second_path = dir.path().join("second.txt");
        let account_path = dir.path().join("account.txt");
        std::fs::write(
            &first_path,
            format!("{stable}.youtube.com\tTRUE\t/\tFALSE\t100\tSIDCC\told\n"),
        )
        .expect("write first cookies");
        std::fs::write(
            &second_path,
            format!("{stable}.youtube.com\tTRUE\t/\tFALSE\t200\tSIDCC\tnew\n"),
        )
        .expect("write second cookies");
        std::fs::write(
            &account_path,
            ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\txyz\n",
        )
        .expect("write different account cookies");
        let host: HostRef = Arc::new(TestHost);

        let key_for = |path: &std::path::Path| {
            YOUTUBE_COOKIES.lock().unwrap().cookies_path =
                Some(path.to_string_lossy().into_owned());
            info_cache_key(&host, "abc").expect("cache key")
        };
        let first = key_for(&first_path);
        let second = key_for(&second_path);
        let other_account = key_for(&account_path);
        YOUTUBE_COOKIES.lock().unwrap().cookies_path = None;

        assert_eq!(first, second);
        assert_ne!(first, other_account);
    }

    fn info(artists: &[&str], channel: &str, description: &str) -> YtDlpFullEntry {
        YtDlpFullEntry {
            release_year: None,
            release_date: None,
            album: None,
            artist: None,
            artists: Some(artists.iter().map(|s| s.to_string()).collect()),
            track: None,
            thumbnail: None,
            thumbnails: None,
            duration: None,
            title: None,
            uploader: Some(channel.to_string()),
            channel: Some(channel.to_string()),
            description: Some(description.to_string()),
        }
    }

    #[test]
    fn performer_credits_drop_writers_and_keep_requested_artist() {
        let entry = info(
            &[
                "Drake",
                "Central Cee",
                "A. Graham",
                "D. Degrate",
                "H. Arsenault",
                "K. Barua",
                "O. Caesar-Su",
            ],
            "Drake",
            "Producer: Harley Arsenault\nProducer: Kid Masterpiece\nMixer: Noel Cadastre",
        );
        assert_eq!(
            performer_credits(&entry, &["Central Cee".to_string()], "On The Radar Freestyle"),
            "Drake, Central Cee"
        );
    }

    #[test]
    fn performer_credits_keep_only_primary_and_featured_and_drop_uncorroborated_noise() {
        let entry = info(
            &["Central Cee", "J Hus", "3lackondabeat"],
            "Central Cee",
            "Producer: 3lackondabeat\nComposer: Central Cee",
        );
        // Without a title feature, description Featured Artist, or performer hint,
        // only the primary artist survives; with a hint (e.g. from get-catalog),
        // the credited featured/co-lead artist is preserved while Producer stays dropped.
        assert_eq!(
            performer_credits(&entry, &["Central Cee".to_string()], "SLAUGHTER"),
            "Central Cee"
        );
        assert_eq!(
            performer_credits(
                &entry,
                &["Central Cee".to_string(), "J Hus".to_string()],
                "SLAUGHTER"
            ),
            "Central Cee, J Hus"
        );
    }

    #[test]
    fn performer_credits_drop_unprotected_dj_credit_but_keep_hint() {
        let entry = info(
            &["DJ Khaled", "Central Cee", "DJ Random"],
            "Central Cee",
            "",
        );
        assert_eq!(
            performer_credits(&entry, &["DJ Khaled".to_string()], "Song"),
            "DJ Khaled, Central Cee"
        );
    }

    #[test]
    fn performer_credits_drop_aliases_writers_producers_and_channel_handles() {
        // Legal aliases & unlabeled writers in `artists`, plus non-Topic channel handle
        let buju = info(
            &[
                "Buju Banton",
                "Capleton",
                "Richie Spice",
                "Chad Simpson",
                "Mark Myrie",
                "Richell Bonner",
                "Clifton George Bailey",
            ],
            "BujuBantonOfficial",
            "Producer: Mr. G\nMusic Publisher: Greensleeves Music Publishing",
        );
        assert_eq!(
            performer_credits(&buju, &["Buju Banton".to_string()], "Baba Boom Riddim"),
            "Buju Banton"
        );

        // Non-Topic real-name channel ("Donald Glover") must not be injected, while
        // `Associated Performer: ... feat. ...` preserves primary + featured artists.
        let gambino = info(
            &["Childish Gambino", "Jorja Smith", "Amaarae"],
            "Donald Glover",
            "Associated Performer: Childish Gambino feat. Jorja Smith & Amaarae\nExecutive Producer, Composer, Lyricist, Producer: Donald Glover",
        );
        assert_eq!(
            performer_credits(&gambino, &[], "In The Night"),
            "Childish Gambino, Jorja Smith, Amaarae"
        );

        // Inverted/all-caps alias + Arr: prefix + Topic channel
        let carlos = info(
            &["Don Carlos", "CARLOS, DON", "Arr: PALMER, ROBERT"],
            "Don Carlos - Topic",
            "",
        );
        assert_eq!(
            performer_credits(&carlos, &[], "Prophecy"),
            "Don Carlos"
        );

        // Explicit Main Artist / Featured Artist description lines win even when also Producer
        let multi = info(
            &["Vybz Kartel", "Kemar McGregor", "Adidja Azim Palmer", "DJ MAC"],
            "VybzKartelRadio",
            "Main Artist: Vybz Kartel\nMain Artist: Kemar McGregor\nProducer: Kemar McGregor\nStudio Producer: DJ MAC\nComposer Lyricist: Adidja Azim Palmer",
        );
        assert_eq!(
            performer_credits(&multi, &[], "Girls Just Want To Have Fun"),
            "Vybz Kartel, Kemar McGregor"
        );

        // Plain Associated Performer (session musician) and placeholder Unknown are excluded
        let session = info(
            &["UB40", "Unknown"],
            "UB40",
            "Associated Performer: Laurence Parry\nComposer: James Brown",
        );
        assert_eq!(
            performer_credits(&session, &[], "One Woman Man (feat. Maxi Priest)"),
            "UB40, Maxi Priest"
        );
    }

    #[test]
    fn performer_credits_with_ytm_drops_ytm_credited_producers_and_label_handles() {
        let skeng = info(
            &["Skeng", "Droptop", "Jah Vinci", "Notnice"],
            "Skeng",
            "Producer: Notnice Records\nStudio Producer: Droptop Records\nComposer: Jah Vinci",
        );
        assert_eq!(
            performer_credits_with_ytm(
                &skeng,
                &["Skeng".to_string()],
                &[
                    "Skeng".to_string(),
                    "Jah Vinci".to_string(),
                    "Droptop".to_string(),
                    "Notnice".to_string(),
                ],
                "Seh Feh",
            ),
            "Skeng, Jah Vinci"
        );
    }

    fn test_track(id: &str, number: u32) -> Track {
        Track {
            id: id.to_string(),
            title: id.to_string(),
            artist: "Artist".to_string(),
            album: String::new(),
            album_artist: None,
            year: String::new(),
            track_number: number,
            total_tracks: 3,
            duration: 180,
            cover_url: String::new(),
            preview_url: None,
            not_found_on_youtube: false,
        }
    }

    #[test]
    fn excluded_playlist_tracks_are_dropped_before_enrichment() {
        let tracks = vec![
            test_track("keep-1", 1),
            test_track("-duplicate", 2),
            test_track("keep-2", 3),
        ];
        let kept = drop_excluded_tracks(tracks, &["-duplicate".to_string()]);
        assert_eq!(kept.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
                   ["keep-1", "keep-2"]);
        assert_eq!(kept[0].total_tracks, 2);
        assert_eq!(kept[1].track_number, 2);
    }

    #[test]
    fn utf8_case_expansion_does_not_panic_in_clause_strip_or_year() {
        assert_eq!(
            strip_featured_artist_clause("İstanbul feat. Guest"),
            "İstanbul "
        );
        assert_eq!(
            strip_featured_artist_clause("Straße featuring Someone"),
            "Straße "
        );
        assert_eq!(extract_youtube_id("https://www.youtube.com/watch?v="), None);

        let entry = YtDlpFullEntry {
            release_year: None,
            release_date: Some("İ2024".to_string()),
            ..Default::default()
        };
        assert_eq!(year_from_full_entry(&entry), Some("İ202".to_string()));
    }
}
