//! YouTube Music InnerTube artist index client and local index cache.
//!
//! Mirrors the discovery flow on `music.youtube.com` using signed-in Netscape
//! cookies (`SAPISIDHASH`) so album/EP/single metadata and exact playlist/video
//! IDs are resolved without slow per-track searches.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::youtube::{self, is_placeholder_credit, push_unique_credit};

const ORIGIN: &str = "https://music.youtube.com";
const DEFAULT_CLIENT_VERSION: &str = "1.20261122.17.00";
const DEFAULT_HL: &str = "en-GB";
const DEFAULT_GL: &str = "KE";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36";

static YTM_HTTP: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(60))
        .build()
        .expect("failed to build YTM HTTP client")
});

static PAREN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^)]*\)").unwrap());
static PART_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\b(?:pt|part)\s*\d+\b").unwrap());
static NON_ALNUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());
static YEAR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b(?:19|20)\d{2}\b").unwrap());
static YEAR_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*(?:19|20)\d{2}\s*[-–_:]\s*").unwrap());
static UC_CHANNEL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"UC[A-Za-z0-9_-]{22}").unwrap());
static PLAYS_TAIL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+\d[\d.,]*[KMB]?\s+plays.*$").unwrap());
static NON_ARTIST_COL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(?:\d[\d.,]*[KMB]?\s+plays|\d+:\d{2}(?::\d{2})?|(?:19|20)\d{2}|song|video|album|ep|single)$",
    )
    .unwrap()
});
static RUN_SEP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(?:[,&•\s]+|(?:and|feat\.?|ft\.?|featuring))$").unwrap());
static ARTIST_SPLIT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*(?:,|\s&\s|\bfeat\.?\s+|\bft\.?\s+|\bfeaturing\s+)\s*").unwrap());
static EDITION_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\([^)]*\b(?:edition|version|remaster(?:ed)?|deluxe|limited|collector(?:’s|'s)?)\b[^)]*\)")
        .unwrap()
});

static PROTECTED_BANDS: Lazy<Vec<Regex>> = Lazy::new(|| {
    [
        r"Bob Marley\s*&\s*The Wailers",
        r"Chaka Demus\s*&\s*Pliers",
        r"Clinton Fearon\s*&\s*Boogie Brown Band",
        r"Brick\s*&\s*Lace",
        r"Krept\s*&\s*Konan",
        r"Young T\s*&\s*Bugsey",
        r"Pete\s*&\s*Bas",
        r"Sly\s*&\s*Robbie",
        r"Sly\s*&\s*The Family Stone",
        r"Toots\s*(?:&|and)\s*The Maytals",
        r"Earth,\s*Wind\s*&\s*Fire",
        r"Tyler,\s*The Creator",
        r"Ashford\s*&\s*Simpson",
        r"Hall\s*&\s*Oates",
        r"Simon\s*&\s*Garfunkel",
        r"Gladys Knight\s*&\s*The Pips",
        r"Kool\s*&\s*The Gang",
        r"Crosby,\s*Stills,\s*Nash\s*&\s*Young",
        r"Huey Lewis\s*&\s*The News",
        r"Tom Petty\s*(?:&|and)\s*The Heartbreakers",
        r"Florence\s*\+\s*The Machine",
        r"Florence\s*&\s*The Machine",
    ]
    .into_iter()
    .map(|p| Regex::new(&format!("(?i){p}")).unwrap())
    .collect()
});

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmReleaseEntry {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub browse_id: String,
    #[serde(default)]
    pub params: Option<String>,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmTrackEntry {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmVideoEntry {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub release_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmMemberRow {
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub owner_key: Option<String>,
    #[serde(default)]
    pub owner_release: Option<String>,
    #[serde(default)]
    pub owner_year: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmTrackOwner {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub track_title: String,
    #[serde(default)]
    pub owner_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmMemberReleaseRef {
    #[serde(default)]
    pub title: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub explicit: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmIndex {
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub artist_browse_id: String,
    #[serde(default)]
    pub channel_browse_id: Option<String>,
    #[serde(default)]
    pub channel_name: Option<String>,
    #[serde(default)]
    pub songs_playlist: Option<String>,
    #[serde(default)]
    pub tracks: BTreeMap<String, YtmTrackEntry>,
    #[serde(default)]
    pub videos: BTreeMap<String, YtmVideoEntry>,
    #[serde(default)]
    pub albums: BTreeMap<String, YtmReleaseEntry>,
    #[serde(default)]
    pub members: BTreeMap<String, Vec<YtmMemberRow>>,
    #[serde(default)]
    pub track_owners: BTreeMap<String, YtmTrackOwner>,
    #[serde(default)]
    pub excluded_members: BTreeMap<String, Vec<Value>>,
    #[serde(default)]
    pub flat_dedupe: bool,
    #[serde(default)]
    pub member_titles: BTreeMap<String, YtmMemberReleaseRef>,
    #[serde(default)]
    pub fetched: f64,
}

pub fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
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

fn strip_artist_prefix(work: &str, artist_lower: &str) -> String {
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

fn unicode_alnum_norm(s: &str) -> String {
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
    work = work
        .replace('&', " and ")
        .replace(['\'', '’'], "");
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

pub fn channel_browse_id(value: &str) -> Option<String> {
    UC_CHANNEL_RE.find(value).map(|m| m.as_str().to_string())
}

/// Default state directory shared with CLI tools (`~/.local/share/sonic-ripper-cli/ytm-batch-state`)
/// or fallback inside the app's data dir.
pub fn default_state_dir(app: Option<&HostRef>) -> PathBuf {
    if let Ok(dir) = std::env::var("SONIC_STATE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(expand_tilde(&dir));
        }
    }
    if let Ok(dir) = std::env::var("SONIC_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(expand_tilde(&dir)).join("ytm-batch-state");
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        let cli_state = base.data_local_dir().join("sonic-ripper-cli").join("ytm-batch-state");
        if cli_state.exists() {
            return cli_state;
        }
        if let Some(host) = app {
            return host.data_dir().join("ytm-batch-state");
        }
        return cli_state;
    }
    app.map(|h| h.data_dir().join("ytm-batch-state"))
        .unwrap_or_else(|| PathBuf::from("ytm-batch-state"))
}

fn expand_tilde(path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(base) = directories::BaseDirs::new() {
            return base.home_dir().join(rest).to_string_lossy().into_owned();
        }
    }
    trimmed.to_string()
}

/// Split an unlinked artist credit string while preserving protected band names.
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
    for (idx, pattern) in PROTECTED_BANDS.iter().enumerate() {
        let mut out = String::with_capacity(work.len());
        let mut last = 0;
        for m in pattern.find_iter(&work) {
            out.push_str(&work[last..m.start()]);
            let token = format!("<<PROTECTED_{idx}_{}>>", held.len());
            let clean = m.as_str().split_whitespace().collect::<Vec<_>>().join(" ");
            held.push((token.clone(), clean));
            out.push_str(&token);
            last = m.end();
        }
        out.push_str(&work[last..]);
        work = out;
    }

    let mut out = Vec::new();
    for part in ARTIST_SPLIT_RE.split(&work) {
        let mut restored = part.to_string();
        for (token, orig) in &held {
            restored = restored.replace(token, orig);
        }
        let cleaned = restored.trim_matches(|c: char| c == ' ' || c == ',' || c == '&').trim();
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

pub fn parse_netscape_cookies(raw: &str, include_expired: bool) -> HashMap<String, String> {
    let mut ck = HashMap::new();
    let now = now_unix_secs() as i64;
    for mut line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#HttpOnly_") {
            line = rest;
        } else if line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 7 {
            continue;
        }
        let name = fields[5].trim();
        if name.is_empty() {
            continue;
        }
        if !include_expired {
            if let Ok(expires) = fields[4].trim().parse::<i64>() {
                if expires > 0 && expires <= now {
                    continue;
                }
            }
        }
        ck.insert(name.to_string(), fields[6].trim().to_string());
    }
    ck
}

fn default_cookie_file_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(env_path) = std::env::var("YTM_COOKIE_FILE") {
        if !env_path.trim().is_empty() {
            paths.push(PathBuf::from(expand_tilde(&env_path)));
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        paths.push(base.home_dir().join("music.youtube.com_cookies.txt"));
        paths.push(base.home_dir().join(".config").join("sonic-ripper").join("cookies.txt"));
    }
    paths
}

#[derive(Debug, Clone)]
pub struct YtmClient {
    cookies: HashMap<String, String>,
    client_version: String,
    hl: String,
    gl: String,
}

impl YtmClient {
    pub fn from_cookies(cookies: HashMap<String, String>) -> Self {
        let client_version = std::env::var("YTM_CLIENT_VERSION")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_CLIENT_VERSION.to_string());
        let hl = std::env::var("YTM_HL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_HL.to_string());
        let gl = std::env::var("YTM_GL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_GL.to_string());
        Self {
            cookies,
            client_version,
            hl,
            gl,
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.cookies
            .get("SAPISID")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    pub async fn try_load(app: Option<&HostRef>, override_cookie_path: Option<&Path>) -> AppResult<Self> {
        // 1. Explicit file override
        if let Some(path) = override_cookie_path {
            let raw = tokio::fs::read_to_string(path).await.map_err(|e| {
                AppError::Other(format!(
                    "Could not read YouTube Music cookies file {}: {e}",
                    path.display()
                ))
            })?;
            return Self::validate_raw_cookies(&raw, &path.display().to_string());
        }

        // 2. AppSettings pasted cookies (synced into YOUTUBE_COOKIES)
        let (active_path, browser) = youtube::youtube_cookie_source();
        if let Some(path_str) = active_path {
            if let Ok(raw) = tokio::fs::read_to_string(&path_str).await {
                if let Ok(client) = Self::validate_raw_cookies(&raw, "app YouTube cookies settings") {
                    return Ok(client);
                }
            }
        }

        // 3. YTM_COOKIE_FILE / ~/music.youtube.com_cookies.txt
        for cand in default_cookie_file_candidates() {
            if let Ok(raw) = tokio::fs::read_to_string(&cand).await {
                if let Ok(client) = Self::validate_raw_cookies(&raw, &cand.display().to_string()) {
                    return Ok(client);
                }
            }
        }

        // 4. Browser cookies extraction via bundled sonic-yt-dlp if configured
        if let (Some(host), Some(browser_name)) = (app, browser) {
            if let Ok(raw) = extract_browser_cookies(host, &browser_name).await {
                if let Ok(client) = Self::validate_raw_cookies(&raw, &format!("browser:{browser_name}")) {
                    return Ok(client);
                }
            }
        }

        Err(AppError::Other(
            "YouTube Music cookies are missing or not signed in (SAPISID required). Paste Netscape cookies from music.youtube.com in Settings, set Cookies from Browser, or save ~/music.youtube.com_cookies.txt."
                .to_string(),
        ))
    }

    fn validate_raw_cookies(raw: &str, source_label: &str) -> AppResult<Self> {
        let cookies = parse_netscape_cookies(raw, false);
        if cookies.get("SAPISID").map(|s| !s.is_empty()).unwrap_or(false) {
            return Ok(Self::from_cookies(cookies));
        }
        let with_expired = parse_netscape_cookies(raw, true);
        if with_expired.get("SAPISID").map(|s| !s.is_empty()).unwrap_or(false) {
            return Err(AppError::Other(format!(
                "YouTube Music cookies have expired ({source_label}). Export fresh cookies while signed in to music.youtube.com."
            )));
        }
        Err(AppError::Other(format!(
            "YouTube Music cookies are not authenticated ({source_label}). Ensure a signed-in SAPISID cookie from music.youtube.com is included."
        )))
    }

    fn auth_header(&self) -> Option<String> {
        let ts = now_unix_secs() as u64;
        let digest = |cookie: Option<&String>| -> Option<String> {
            let cookie = cookie?.trim();
            if cookie.is_empty() {
                return None;
            }
            let mut hasher = Sha1::new();
            hasher.update(format!("{ts} {cookie} {ORIGIN}").as_bytes());
            let sum = hasher.finalize();
            let mut hex = String::with_capacity(40);
            for b in sum {
                hex.push_str(&format!("{b:02x}"));
            }
            Some(format!("{ts}_{hex}"))
        };
        let mut parts = Vec::new();
        for (name, key) in [
            ("SAPISIDHASH", "SAPISID"),
            ("SAPISID1PHASH", "__Secure-1PAPISID"),
            ("SAPISID3PHASH", "__Secure-3PAPISID"),
        ] {
            if let Some(val) = digest(self.cookies.get(key)) {
                parts.push(format!("{name} {val}"));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    pub async fn api(&self, endpoint: &str, extra: Value) -> AppResult<Value> {
        let mut body = serde_json::json!({
            "context": {
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": self.client_version,
                    "hl": self.hl,
                    "gl": self.gl,
                }
            }
        });
        if let (Some(base), Some(extra_obj)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in extra_obj {
                base.insert(k.clone(), v.clone());
            }
        }

        let cookie_header = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let auth = self.auth_header();
        let url = format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false");

        let mut last_err = String::from("request failed");
        for attempt in 0..4usize {
            let mut req = YTM_HTTP
                .post(&url)
                .header("Content-Type", "application/json")
                .header("X-Youtube-Client-Name", "67")
                .header("X-Youtube-Client-Version", &self.client_version)
                .header("X-Origin", ORIGIN)
                .header("Origin", ORIGIN)
                .header("Referer", format!("{ORIGIN}/"));
            if let Some(ref auth_val) = auth {
                req = req
                    .header("X-Youtube-Bootstrap-Logged-In", "true")
                    .header("X-Goog-AuthUser", "0")
                    .header("Authorization", auth_val);
            }
            if !cookie_header.is_empty() {
                req = req.header("Cookie", &cookie_header);
            }

            match req.json(&body).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        return resp.json::<Value>().await.map_err(|e| {
                            AppError::Other(format!("YTM {endpoint} JSON error: {e}"))
                        });
                    }
                    let code = status.as_u16();
                    last_err = format!("YTM {endpoint}: HTTP {code}");
                    if matches!(code, 429 | 500 | 502 | 503 | 504) && attempt < 3 {
                        tokio::time::sleep(Duration::from_secs(1u64 << attempt.min(2))).await;
                        continue;
                    }
                    return Err(AppError::Other(last_err));
                }
                Err(e) => {
                    last_err = format!("YTM {endpoint}: {e}");
                    if attempt < 3 {
                        tokio::time::sleep(Duration::from_secs(1u64 << attempt.min(2))).await;
                        continue;
                    }
                }
            }
        }
        Err(AppError::Other(last_err))
    }
}

async fn extract_browser_cookies(app: &HostRef, browser: &str) -> AppResult<String> {
    let tmp = tokio::task::spawn_blocking(|| {
        tempfile::Builder::new()
            .prefix("sonic-ytm-ck-")
            .suffix(".txt")
            .tempfile()
    })
    .await
    .map_err(|e| AppError::Other(format!("Tempfile task join error: {e}")))?
    .map_err(AppError::from)?
    .into_temp_path();
    let ck_path = tmp.to_string_lossy().to_string();
    let args = vec![
        "--no-warnings".into(),
        "--cookies-from-browser".into(),
        browser.to_string(),
        "--cookies".into(),
        ck_path.clone(),
        "--flat-playlist".into(),
        "--playlist-items".into(),
        "0".into(),
        "https://music.youtube.com".into(),
    ];
    let _ = app.run_output("sonic-yt-dlp", args).await?;
    tokio::fs::read_to_string(&ck_path)
        .await
        .map_err(AppError::from)
}

/// Resolve a channel URL or `@handle` (or bare `UC...` id) to a canonical `UC...` browse ID.
pub async fn resolve_channel_argument(app: &HostRef, raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(uc) = channel_browse_id(trimmed) {
        return Some(uc);
    }
    let url = if let Some(handle) = trimmed.strip_prefix('@') {
        format!("https://www.youtube.com/@{handle}")
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.replacen("music.youtube.com", "www.youtube.com", 1)
    } else {
        return None;
    };
    let out = app
        .run_output(
            "sonic-yt-dlp",
            vec![
                "--no-warnings".into(),
                "--flat-playlist".into(),
                "--playlist-items".into(),
                "1".into(),
                "--print".into(),
                "%(channel_id)s\t%(playlist_channel_id)s\t%(uploader_id)s".into(),
                url,
            ],
        )
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    channel_browse_id(&text)
}

fn flatten_text(obj: Option<&Value>) -> String {
    let Some(val) = obj else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(map) = val.as_object() {
        if let Some(s) = map.get("simpleText").and_then(Value::as_str) {
            return s.to_string();
        }
        if let Some(runs) = map.get("runs").and_then(Value::as_array) {
            return runs
                .iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<String>();
        }
    }
    String::new()
}

fn walk_dicts<'a>(val: &'a Value, out: &mut Vec<&'a serde_json::Map<String, Value>>) {
    match val {
        Value::Object(map) => {
            out.push(map);
            for v in map.values() {
                walk_dicts(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                walk_dicts(v, out);
            }
        }
        _ => {}
    }
}

fn explicit_badge(item: &serde_json::Map<String, Value>) -> bool {
    for key in ["subtitleBadges", "badges"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for badge in arr {
                if let Some(renderer) = badge.get("musicInlineBadgeRenderer") {
                    let icon = renderer
                        .get("icon")
                        .map(|v| v.to_string().to_uppercase())
                        .unwrap_or_default();
                    let label = renderer
                        .get("accessibilityData")
                        .and_then(|a| a.get("accessibilityData"))
                        .and_then(|a| a.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if icon.contains("MUSIC_EXPLICIT_BADGE") || label.eq_ignore_ascii_case("explicit")
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn credited_artists_from_column(col: Option<&Value>) -> String {
    let text_obj = col
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"));
    if let Some(runs) = text_obj.and_then(|t| t.get("runs")).and_then(Value::as_array) {
        let mut names = Vec::new();
        for run in runs {
            let chunk = run
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if chunk.is_empty() {
                continue;
            }
            if let Some((before, _)) = chunk.split_once('•') {
                let before = before.trim();
                if !before.is_empty() && !NON_ARTIST_COL_RE.is_match(before) {
                    if run.get("navigationEndpoint").is_some() {
                        names.push(before.to_string());
                    } else {
                        names.extend(split_unlinked_artists(before));
                    }
                }
                break;
            }
            if run.get("navigationEndpoint").is_some() {
                if !NON_ARTIST_COL_RE.is_match(chunk) {
                    names.push(chunk.to_string());
                }
                continue;
            }
            if NON_ARTIST_COL_RE.is_match(chunk) {
                break;
            }
            if RUN_SEP_RE.is_match(chunk) {
                continue;
            }
            names.extend(split_unlinked_artists(chunk));
        }
        return dedupe_artists(names).join(", ");
    }
    dedupe_artists(split_unlinked_artists(&flatten_text(text_obj))).join(", ")
}

async fn artist_browse_id(client: &YtmClient, artist: &str) -> AppResult<(String, String)> {
    let data = client.api("search", serde_json::json!({ "query": artist })).await?;
    let mut nodes = Vec::new();
    walk_dicts(&data, &mut nodes);
    let want_norm = normkey(artist, "");
    let mut cards: Vec<(String, Vec<String>)> = Vec::new();

    for node in nodes {
        let Some(card) = node.get("musicCardShelfRenderer") else {
            continue;
        };
        let title = flatten_text(card.get("title")).trim().to_string();
        let card_norm = normkey(&title, "");
        if card_norm != want_norm && !card_norm.contains(&want_norm) {
            continue;
        }
        let mut inner_nodes = Vec::new();
        walk_dicts(card, &mut inner_nodes);
        let mut bids = Vec::new();
        for inner in inner_nodes {
            if let Some(bid) = inner
                .get("browseEndpoint")
                .and_then(|be| be.get("browseId"))
                .and_then(Value::as_str)
            {
                if (bid.starts_with("UC") || bid.starts_with("MPREb"))
                    && !bids.iter().any(|b| b == bid)
                {
                    bids.push(bid.to_string());
                }
            }
        }
        cards.push((title, bids));
    }

    for (title, bids) in &cards {
        if let Some(uc) = bids.iter().find(|b| b.starts_with("UC")) {
            return Ok((uc.clone(), title.clone()));
        }
    }
    if let Some((title, bids)) = cards.first() {
        if let Some(first) = bids.first() {
            return Ok((first.clone(), title.clone()));
        }
    }
    Err(AppError::Other(format!(
        "No YouTube Music artist card found for '{artist}'"
    )))
}

fn songs_playlist_endpoint(data: &Value) -> Option<(String, Option<String>)> {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(shelf) = node.get("musicShelfRenderer") else {
            continue;
        };
        let bottom = normkey(&flatten_text(shelf.get("bottomText")), "");
        if !bottom.contains("show all") && !bottom.contains("see all") {
            continue;
        }
        let endpoint = shelf
            .get("title")
            .and_then(|t| t.get("runs"))
            .and_then(|r| r.get(0))
            .and_then(|r| r.get("navigationEndpoint"))
            .and_then(|n| n.get("browseEndpoint"));
        if let Some(ep) = endpoint {
            let bid = ep.get("browseId").and_then(Value::as_str).unwrap_or("");
            if bid.starts_with("VLOLAK5uy") {
                let params = ep.get("params").and_then(Value::as_str).map(str::to_string);
                return Some((bid.to_string(), params));
            }
        }
    }
    None
}

fn continuation_token(data: &Value) -> Option<String> {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node.get("continuationItemRenderer") else {
            continue;
        };
        if let Some(token) = item
            .get("continuationEndpoint")
            .and_then(|c| c.get("continuationCommand"))
            .and_then(|c| c.get("token"))
            .and_then(Value::as_str)
        {
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn header_title(data: &Value) -> Option<String> {
    let header = data.get("header")?;
    for key in ["musicImmersiveHeaderRenderer", "musicBrowsePageHeaderRenderer"] {
        if let Some(renderer) = header.get(key) {
            let t = flatten_text(renderer.get("title")).trim().to_string();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

fn releases_endpoint(data: &Value) -> Option<(String, Option<String>)> {
    release_endpoints(data).into_iter().next()
}

fn release_endpoints(data: &Value) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(ep) = node.get("browseEndpoint").and_then(Value::as_object) else {
            continue;
        };
        let bid = ep.get("browseId").and_then(Value::as_str).unwrap_or("");
        if !bid.starts_with("MPADU") {
            continue;
        }
        let item = (
            bid.to_string(),
            ep.get("params").and_then(Value::as_str).map(str::to_string),
        );
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn chip_continuations(data: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(chips) = node.get("chipCloudRenderer").and_then(|c| c.get("chips")).and_then(Value::as_array) else {
            continue;
        };
        for chip in chips {
            let Some(renderer) = chip.get("chipCloudChipRenderer") else {
                continue;
            };
            let label = normkey(&flatten_text(renderer.get("text")), "");
            let token = renderer
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseSectionListReloadEndpoint"))
                .and_then(|b| b.get("continuation"))
                .and_then(|c| c.get("reloadContinuationData"))
                .and_then(|r| r.get("continuation"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !label.is_empty() && !token.is_empty() && seen.insert(token.to_string()) {
                out.push((label, token.to_string()));
            }
        }
    }
    out
}

fn release_rank(rel: &YtmReleaseEntry) -> i32 {
    match rel.release_type.to_ascii_lowercase().as_str() {
        "album" => 3,
        "" => 2,
        "ep" => 1,
        "single" => 0,
        _ => 2,
    }
}

fn merge_release(releases: &mut BTreeMap<String, YtmReleaseEntry>, key: String, release: YtmReleaseEntry) {
    let Some(prev) = releases.get(&key) else {
        releases.insert(key, release);
        return;
    };
    let prev_ed = EDITION_RE.is_match(&prev.title);
    let new_ed = EDITION_RE.is_match(&release.title);
    if prev_ed && !new_ed {
        releases.insert(key, release);
        return;
    }
    if new_ed && !prev_ed {
        if prev.playlist_id.is_none() && release.playlist_id.is_some() {
            releases.insert(key, release);
        }
        return;
    }
    if release_rank(&release) > release_rank(prev)
        || (release.playlist_id.is_some() && prev.playlist_id.is_none())
    {
        releases.insert(key, release);
    }
}

fn extract_releases(data: &Value, artist: &str, default_kind: &str) -> Vec<(String, YtmReleaseEntry)> {
    let mut releases = BTreeMap::new();
    let mut order = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);

    for node in nodes {
        let Some(item) = node.get("musicTwoRowItemRenderer").and_then(Value::as_object) else {
            continue;
        };
        let Some(endpoint) = item.get("navigationEndpoint").and_then(|n| n.get("browseEndpoint")) else {
            continue;
        };
        let bid = endpoint.get("browseId").and_then(Value::as_str).unwrap_or("");
        let page_type = endpoint
            .get("browseEndpointContextSupportedConfigs")
            .and_then(|c| c.get("browseEndpointContextMusicConfig"))
            .and_then(|m| m.get("pageType"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !bid.starts_with("MPREb") || page_type != "MUSIC_PAGE_TYPE_ALBUM" {
            continue;
        }
        let title = flatten_text(item.get("title")).trim().to_string();
        let key = normkey(&title, artist);
        if title.is_empty() || key.is_empty() {
            continue;
        }

        let play = item
            .get("thumbnailOverlay")
            .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
            .and_then(|o| o.get("content"))
            .and_then(|c| c.get("musicPlayButtonRenderer"))
            .and_then(|p| p.get("playNavigationEndpoint"));
        let watch_ep = play.and_then(|p| p.get("watchEndpoint"));
        let watch_pl = play.and_then(|p| p.get("watchPlaylistEndpoint"));
        let video_id = watch_ep
            .and_then(|w| w.get("videoId"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let playlist_id = watch_ep
            .and_then(|w| w.get("playlistId"))
            .or_else(|| watch_pl.and_then(|w| w.get("playlistId")))
            .and_then(Value::as_str)
            .map(str::to_string);

        let subtitle = flatten_text(item.get("subtitle")).trim().to_string();
        let year = YEAR_RE
            .find_iter(&subtitle)
            .last()
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let label = subtitle
            .split_once(" • ")
            .map(|(l, _)| l.to_lowercase())
            .unwrap_or_default();
        let rtype = if matches!(label.as_str(), "single" | "ep") {
            label.clone()
        } else {
            default_kind.to_string()
        };

        if !releases.contains_key(&key) {
            order.push(key.clone());
        }
        let rel = YtmReleaseEntry {
            title,
            browse_id: bid.to_string(),
            params: endpoint.get("params").and_then(Value::as_str).map(str::to_string),
            video_id,
            playlist_id,
            year,
            kind: label,
            release_type: rtype,
            explicit: explicit_badge(item),
        };
        merge_release(&mut releases, key, rel);
    }

    order
        .into_iter()
        .filter_map(|k| releases.remove(&k).map(|v| (k, v)))
        .collect()
}

async fn release_entries_chain(
    client: &YtmClient,
    first_page: &Value,
    artist: &str,
    default_kind: &str,
) -> AppResult<Vec<(String, YtmReleaseEntry)>> {
    let mut entries = extract_releases(first_page, artist, default_kind);
    let mut seen = HashSet::new();
    let mut next = continuation_token(first_page);
    for _ in 0..50 {
        let Some(token) = next else {
            break;
        };
        if !seen.insert(token.clone()) {
            break;
        }
        let page = client
            .api("browse", serde_json::json!({ "continuation": token }))
            .await?;
        entries.extend(extract_releases(&page, artist, default_kind));
        next = continuation_token(&page);
    }
    Ok(entries)
}

type SongTuple = (String, String, String, String, bool);

fn extract_songs(data: &Value, artist: &str) -> Vec<SongTuple> {
    let mut rows = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node.get("musicResponsiveListItemRenderer").and_then(Value::as_object) else {
            continue;
        };
        let Some(vid) = item
            .get("playlistItemData")
            .and_then(|p| p.get("videoId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(cols) = item.get("flexColumns").and_then(Value::as_array) else {
            continue;
        };
        if cols.is_empty() {
            continue;
        }
        let title = flatten_text(
            cols[0]
                .get("musicResponsiveListItemFlexColumnRenderer")
                .and_then(|r| r.get("text")),
        )
        .trim()
        .to_string();
        let credited = credited_artists_from_column(cols.get(1));
        let key = normkey(&title, artist);
        if !key.is_empty() {
            rows.push((key, vid.to_string(), title, credited, explicit_badge(item)));
        }
    }
    rows
}

async fn song_entries_chain(
    client: &YtmClient,
    first_page: Value,
    artist: &str,
) -> AppResult<Vec<SongTuple>> {
    let mut entries = extract_songs(&first_page, artist);
    let mut seen = HashSet::new();
    let mut next = continuation_token(&first_page);
    for _ in 0..20 {
        let Some(token) = next else {
            break;
        };
        if !seen.insert(token.clone()) {
            break;
        }
        let page = client
            .api("browse", serde_json::json!({ "continuation": token }))
            .await?;
        entries.extend(extract_songs(&page, artist));
        next = continuation_token(&page);
    }
    Ok(entries)
}

fn upsert_video(videos: &mut BTreeMap<String, YtmVideoEntry>, vid: &str, update: YtmVideoEntry) {
    if vid.is_empty() {
        return;
    }
    let rec = videos.entry(vid.to_string()).or_insert_with(|| YtmVideoEntry {
        video_id: vid.to_string(),
        ..Default::default()
    });
    if rec.title.is_empty() && !update.title.is_empty() {
        rec.title = update.title;
    }
    if rec.artist.is_empty() && !update.artist.is_empty() {
        rec.artist = update.artist;
    }
    if rec.playlist_id.is_none() && update.playlist_id.is_some() {
        rec.playlist_id = update.playlist_id;
    }
    if rec.year.is_empty() && !update.year.is_empty() {
        rec.year = update.year;
    }
    if rec.release_type.is_empty() && !update.release_type.is_empty() {
        rec.release_type = update.release_type;
    }
    if rec.explicit.is_none() && update.explicit.is_some() {
        rec.explicit = update.explicit;
    }
    if rec.release.is_empty() && !update.release.is_empty() {
        rec.release = update.release;
    }
    if rec.release_key.is_empty() && !update.release_key.is_empty() {
        rec.release_key = update.release_key;
    }
}

fn apply_songs(
    entries: Vec<SongTuple>,
    tracks: &mut BTreeMap<String, YtmTrackEntry>,
    videos: &mut BTreeMap<String, YtmVideoEntry>,
) {
    for (key, vid, title, credited, explicit) in entries {
        upsert_video(
            videos,
            &vid,
            YtmVideoEntry {
                video_id: vid.clone(),
                title: title.clone(),
                artist: credited.clone(),
                explicit: Some(explicit),
                ..Default::default()
            },
        );
        if !credited.is_empty() {
            if let Some(rec) = videos.get_mut(&vid) {
                rec.artist = credited.clone();
            }
        }
        tracks.entry(key).or_insert(YtmTrackEntry {
            video_id: vid,
            playlist_id: None,
            title,
            artist: credited,
            year: String::new(),
            release_type: String::new(),
            explicit,
        });
    }
}

pub fn missing_playlist_keys(index: &YtmIndex) -> Vec<String> {
    index
        .albums
        .iter()
        .filter(|(_, rel)| !rel.browse_id.is_empty() && rel.playlist_id.is_none())
        .map(|(k, _)| k.clone())
        .collect()
}

pub fn release_id_warning(index: &YtmIndex) -> Option<String> {
    if index.albums.is_empty() {
        return None;
    }
    let missing = missing_playlist_keys(index);
    if !missing.is_empty() {
        return Some(format!(
            "{}/{} indexed release(s) have no playlist ID; refresh cookies and rebuild the YTM index.",
            missing.len(),
            index.albums.len()
        ));
    }
    let signed_out = index
        .albums
        .values()
        .filter(|r| r.playlist_id.is_some() && r.video_id.is_none())
        .count();
    if signed_out > 0 {
        return Some(format!(
            "YouTube Music returned signed-out album tiles for {}/{} release(s); playlist IDs were recovered, but refresh cookies for complete metadata.",
            signed_out,
            index.albums.len()
        ));
    }
    None
}

/// Build an artist's full YouTube Music index (plus optional merged channel).
pub async fn build_index(
    client: &YtmClient,
    artist: &str,
    channel: Option<&str>,
) -> AppResult<YtmIndex> {
    let channel_id = match channel.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(channel_browse_id(raw).ok_or_else(|| {
            AppError::Other(format!("No UC channel ID found in '{raw}'"))
        })?),
        None => None,
    };

    let (bid, display_name) = artist_browse_id(client, artist).await?;
    let channel_page = match &channel_id {
        Some(cid) => client
            .api("browse", serde_json::json!({ "browseId": cid }))
            .await
            .ok(),
        None => None,
    };
    logger::info(format!("[Catalog] YTM artist page: {bid} ({display_name})"));

    let channel_name = channel_page.as_ref().and_then(header_title);
    let page = client
        .api("browse", serde_json::json!({ "browseId": bid }))
        .await?;

    let mut albums = BTreeMap::new();
    for (k, rel) in extract_releases(&page, artist, "") {
        merge_release(&mut albums, k, rel);
    }

    if let Some((full_bid, full_params)) = releases_endpoint(&page) {
        let mut extra = serde_json::json!({ "browseId": full_bid });
        if let Some(p) = full_params {
            extra["params"] = Value::String(p);
        }
        if let Ok(full_page) = client.api("browse", extra).await {
            if let Ok(chain) = release_entries_chain(client, &full_page, artist, "").await {
                for (k, rel) in chain {
                    merge_release(&mut albums, k, rel);
                }
            }
            for (label, token) in chip_continuations(&full_page) {
                let kind = if label == "albums" { "album" } else { "" };
                if let Ok(chip_page) = client
                    .api("browse", serde_json::json!({ "continuation": token }))
                    .await
                {
                    if let Ok(chain) = release_entries_chain(client, &chip_page, artist, kind).await
                    {
                        for (k, rel) in chain {
                            merge_release(&mut albums, k, rel);
                        }
                    }
                }
            }
        }
    }

    if let Some(ch_page) = &channel_page {
        let mut channel_releases = BTreeMap::new();
        for (k, rel) in extract_releases(ch_page, artist, "") {
            merge_release(&mut channel_releases, k, rel);
        }
        for (ep_bid, ep_params) in release_endpoints(ch_page) {
            let mut extra = serde_json::json!({ "browseId": ep_bid });
            if let Some(p) = ep_params {
                extra["params"] = Value::String(p);
            }
            if let Ok(rel_page) = client.api("browse", extra).await {
                if let Ok(chain) = release_entries_chain(client, &rel_page, artist, "").await {
                    for (k, rel) in chain {
                        merge_release(&mut channel_releases, k, rel);
                    }
                }
                for (label, token) in chip_continuations(&rel_page) {
                    let kind = if label == "albums" { "album" } else { "" };
                    if let Ok(chip_page) = client
                        .api("browse", serde_json::json!({ "continuation": token }))
                        .await
                    {
                        if let Ok(chain) =
                            release_entries_chain(client, &chip_page, artist, kind).await
                        {
                            for (k, rel) in chain {
                                merge_release(&mut channel_releases, k, rel);
                            }
                        }
                    }
                }
            }
        }
        for (k, rel) in channel_releases {
            merge_release(&mut albums, k, rel);
        }
    }

    let mut tracks = BTreeMap::new();
    let mut videos = BTreeMap::new();
    for (key, rel) in &albums {
        let Some(vid) = rel.video_id.clone() else {
            continue;
        };
        tracks.insert(
            key.clone(),
            YtmTrackEntry {
                video_id: vid.clone(),
                playlist_id: rel.playlist_id.clone(),
                title: rel.title.clone(),
                artist: display_name.clone(),
                year: rel.year.clone(),
                release_type: rel.release_type.clone(),
                explicit: rel.explicit,
            },
        );
        upsert_video(
            &mut videos,
            &vid,
            YtmVideoEntry {
                video_id: vid.clone(),
                title: rel.title.clone(),
                artist: display_name.clone(),
                playlist_id: rel.playlist_id.clone(),
                year: rel.year.clone(),
                release_type: rel.release_type.clone(),
                explicit: Some(rel.explicit),
                release: rel.title.clone(),
                release_key: key.clone(),
            },
        );
    }

    let songs_ep = songs_playlist_endpoint(&page);
    let songs_playlist = songs_ep.as_ref().map(|(b, _)| b.clone());
    if let Some((pl_bid, pl_params)) = songs_ep {
        let mut extra = serde_json::json!({ "browseId": pl_bid });
        if let Some(p) = pl_params {
            extra["params"] = Value::String(p);
        }
        if let Ok(songs_page) = client.api("browse", extra).await {
            if let Ok(entries) = song_entries_chain(client, songs_page, artist).await {
                apply_songs(entries, &mut tracks, &mut videos);
            }
        }
    }

    if let Some(ch_page) = &channel_page {
        if let Some((ch_pl_bid, ch_pl_params)) = songs_playlist_endpoint(ch_page) {
            if songs_playlist.as_deref() != Some(ch_pl_bid.as_str()) {
                let mut extra = serde_json::json!({ "browseId": ch_pl_bid });
                if let Some(p) = ch_pl_params {
                    extra["params"] = Value::String(p);
                }
                if let Ok(songs_page) = client.api("browse", extra).await {
                    if let Ok(entries) = song_entries_chain(client, songs_page, artist).await {
                        apply_songs(entries, &mut tracks, &mut videos);
                    }
                }
            }
        }
    }

    logger::info(format!(
        "[Catalog] Index built: {} tracks, {} videos, {} releases",
        tracks.len(),
        videos.len(),
        albums.len()
    ));

    Ok(YtmIndex {
        artist: artist.to_string(),
        artist_name: display_name,
        artist_browse_id: bid,
        channel_browse_id: channel_id,
        channel_name,
        songs_playlist,
        tracks,
        videos,
        albums,
        members: BTreeMap::new(),
        track_owners: BTreeMap::new(),
        excluded_members: BTreeMap::new(),
        flat_dedupe: false,
        member_titles: BTreeMap::new(),
        fetched: now_unix_secs(),
    })
}

pub async fn read_cached_index(path: &Path) -> Option<YtmIndex> {
    let raw = tokio::fs::read_to_string(path).await.ok()?;
    let mut idx: YtmIndex = serde_json::from_str(&raw).ok()?;
    for track in idx.tracks.values() {
        if !track.video_id.is_empty() && !idx.videos.contains_key(&track.video_id) {
            idx.videos.insert(
                track.video_id.clone(),
                YtmVideoEntry {
                    video_id: track.video_id.clone(),
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    playlist_id: track.playlist_id.clone(),
                    year: track.year.clone(),
                    release_type: track.release_type.clone(),
                    explicit: Some(track.explicit),
                    release: String::new(),
                    release_key: String::new(),
                },
            );
        }
    }
    Some(idx)
}

pub fn is_fresh(index: &YtmIndex, max_age_secs: f64) -> bool {
    max_age_secs <= 0.0 || (now_unix_secs() - index.fetched) <= max_age_secs
}

pub async fn save_cached_index(path: &Path, index: &YtmIndex) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let body = serde_json::to_string_pretty(index)
        .map_err(|e| AppError::Other(format!("Failed to serialize YTM index: {e}")))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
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

fn extract_member_rows(data: &Value) -> Vec<YtmMemberRow> {
    let mut rows = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node.get("musicResponsiveListItemRenderer").and_then(Value::as_object) else {
            continue;
        };
        let Some(vid) = item
            .get("playlistItemData")
            .and_then(|p| p.get("videoId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let cols = item
            .get("flexColumns")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let title = cols
            .first()
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|r| r.get("text"))
            .map(|t| flatten_text(Some(t)).trim().to_string())
            .unwrap_or_default();
        let artist = credited_artists_from_column(cols.get(1));
        rows.push(YtmMemberRow {
            video_id: Some(vid.to_string()),
            title,
            artist,
            explicit: explicit_badge(item),
            ..Default::default()
        });
    }
    rows
}

pub async fn refresh_release_members(
    client: &YtmClient,
    index: &mut YtmIndex,
    keys: &[String],
) -> AppResult<()> {
    let targets: Vec<(String, String)> = keys
        .iter()
        .filter_map(|k| {
            index
                .albums
                .get(k)
                .filter(|r| !r.browse_id.is_empty())
                .map(|r| (k.clone(), r.browse_id.clone()))
        })
        .collect();
    if targets.is_empty() {
        return Ok(());
    }

    let mut set = tokio::task::JoinSet::new();
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    for (idx_pos, (key, browse_id)) in targets.into_iter().enumerate() {
        let c = client.clone();
        let permit = sem.clone().acquire_owned().await.unwrap();
        set.spawn(async move {
            let _permit = permit;
            let res = c
                .api("browse", serde_json::json!({ "browseId": browse_id }))
                .await
                .map(|data| extract_member_rows(&data));
            (idx_pos, key, res)
        });
    }

    let mut fetched: Vec<(usize, String, Vec<YtmMemberRow>)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((pos, key, Ok(rows))) = joined {
            fetched.push((pos, key, rows));
        }
    }
    fetched.sort_by_key(|(pos, _, _)| *pos);

    for (_pos, key, rows) in fetched {
        let existing_list = index.members.entry(key).or_default();
        let mut by_identity: HashMap<(Option<String>, String), usize> = existing_list
            .iter()
            .enumerate()
            .map(|(i, r)| ((r.video_id.clone(), r.title.clone()), i))
            .collect();
        for row in rows {
            let id = (row.video_id.clone(), row.title.clone());
            if let Some(&pos) = by_identity.get(&id) {
                if existing_list[pos].artist.is_empty() && !row.artist.is_empty() {
                    existing_list[pos].artist = row.artist;
                }
            } else {
                let pos = existing_list.len();
                by_identity.insert(id, pos);
                existing_list.push(row);
            }
        }
    }
    Ok(())
}

pub async fn album_playlist(client: &YtmClient, browse_id: &str) -> Option<(String, Vec<String>, Vec<String>)> {
    let data = client
        .api("browse", serde_json::json!({ "browseId": browse_id }))
        .await
        .ok()?;
    let mut nodes = Vec::new();
    walk_dicts(&data, &mut nodes);
    let mut pid: Option<String> = None;
    for node in &nodes {
        for v in node.values() {
            if let Some(s) = v.as_str() {
                if s.starts_with("OLAK5uy") {
                    pid = Some(s.to_string());
                    break;
                }
            }
        }
        if pid.is_some() {
            break;
        }
    }
    let pid = pid?;
    let rows = extract_member_rows(&data);
    let titles: Vec<String> = rows
        .iter()
        .filter(|r| !r.title.is_empty())
        .map(|r| r.title.clone())
        .collect();
    if titles.is_empty() {
        return None;
    }
    let vids: Vec<String> = rows.into_iter().filter_map(|r| r.video_id).collect();
    Some((pid, titles, vids))
}

fn release_year_sort_key(index: &YtmIndex, key: &str, artist: &str) -> (u32, String, String) {
    let entry = index.albums.get(key);
    let year = entry
        .and_then(|e| YEAR_RE.find(&e.year))
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(9999);
    let title = normkey(entry.map(|e| e.title.as_str()).unwrap_or(key), artist);
    (year, title, key.to_string())
}

fn restore_excluded_members(index: &mut YtmIndex) {
    for (release_key, entries) in &index.excluded_members {
        let rows = index.members.entry(release_key.clone()).or_default();
        let mut seen: HashSet<(Option<String>, String)> = rows
            .iter()
            .map(|r| (r.video_id.clone(), r.title.clone()))
            .collect();
        for entry in entries {
            let (row_val, position_opt) = if let Some(inner) = entry.get("row") {
                (inner.clone(), entry.get("index").and_then(Value::as_u64))
            } else {
                (entry.clone(), None)
            };
            let Ok(mut row) = serde_json::from_value::<YtmMemberRow>(row_val) else {
                continue;
            };
            row.owner_key = None;
            row.owner_release = None;
            row.owner_year = None;
            if row.video_id.is_none() && row.title.is_empty() {
                continue;
            }
            let id = (row.video_id.clone(), row.title.clone());
            if !seen.insert(id) {
                continue;
            }
            let pos = position_opt
                .map(|p| (p as usize).min(rows.len()))
                .unwrap_or(rows.len());
            rows.insert(pos, row);
        }
    }
}

fn find_token(parent: &mut HashMap<String, String>, token: &str) -> String {
    let mut root = token.to_string();
    while let Some(p) = parent.get(&root) {
        if p == &root {
            break;
        }
        root = p.clone();
    }
    let mut cur = token.to_string();
    while let Some(p) = parent.get(&cur).cloned() {
        if p == root {
            break;
        }
        parent.insert(cur, root.clone());
        cur = p;
    }
    root
}

fn union_tokens(parent: &mut HashMap<String, String>, a: &str, b: &str) {
    let ra = find_token(parent, a);
    let rb = find_token(parent, b);
    if ra != rb {
        parent.insert(rb, ra);
    }
}

/// Assign duplicated album/EP member tracks to their earliest album/EP release.
pub async fn prune_duplicate_members(
    client: Option<&YtmClient>,
    index: &mut YtmIndex,
    artist: &str,
    fetch_missing: bool,
) -> AppResult<()> {
    restore_excluded_members(index);
    let keys: Vec<String> = index
        .albums
        .iter()
        .filter(|(_, r)| r.release_type.as_str() != "single")
        .map(|(k, _)| k.clone())
        .collect();
    if fetch_missing {
        if let Some(c) = client {
            let missing: Vec<String> = keys
                .iter()
                .filter(|k| !index.members.contains_key(*k))
                .cloned()
                .collect();
            if !missing.is_empty() {
                let _ = refresh_release_members(c, index, &missing).await;
            }
        }
    }

    let mut parent: HashMap<String, String> = HashMap::new();
    let member_tokens = |row: &YtmMemberRow| -> Vec<String> {
        let mut t = Vec::new();
        if let Some(vid) = row.video_id.as_deref().filter(|v| !v.is_empty()) {
            t.push(format!("v:{vid}"));
        }
        let tk = normkey(&row.title, artist);
        if !tk.is_empty() {
            t.push(format!("t:{tk}"));
        }
        t
    };

    for key in &keys {
        if let Some(rows) = index.members.get(key) {
            for row in rows {
                let tokens = member_tokens(row);
                for tok in &tokens {
                    parent.entry(tok.clone()).or_insert_with(|| tok.clone());
                }
                if let Some(first) = tokens.first() {
                    for rest in &tokens[1..] {
                        union_tokens(&mut parent, first, rest);
                    }
                }
            }
        }
    }

    let mut sorted_keys = keys;
    sorted_keys.sort_by_key(|k| release_year_sort_key(index, k, artist));

    let mut owners: BTreeMap<String, YtmTrackOwner> = BTreeMap::new();
    let mut duplicates: BTreeMap<String, Vec<(usize, Value)>> = BTreeMap::new();

    for key in sorted_keys {
        let Some(rel) = index.albums.get(&key).cloned() else {
            continue;
        };
        let Some(rows) = index.members.get(&key).cloned() else {
            continue;
        };
        for (pos, row) in rows.into_iter().enumerate() {
            let tokens = member_tokens(&row);
            let Some(first_tok) = tokens.first() else {
                continue;
            };
            let canonical = find_token(&mut parent, first_tok);
            if let Some(owner) = owners.get(&canonical) {
                let mut dup = row;
                dup.owner_key = Some(canonical.clone());
                dup.owner_release = Some(owner.title.clone());
                dup.owner_year = Some(owner.year.clone());
                if let Ok(val) = serde_json::to_value(&dup) {
                    duplicates.entry(key.clone()).or_default().push((pos, val));
                }
            } else {
                owners.insert(
                    canonical.clone(),
                    YtmTrackOwner {
                        key: key.clone(),
                        title: rel.title.clone(),
                        year: rel.year.clone(),
                        release_type: if rel.release_type.is_empty() {
                            "album".to_string()
                        } else {
                            rel.release_type.clone()
                        },
                        playlist_id: rel.playlist_id.clone().unwrap_or_default(),
                        video_id: row.video_id.unwrap_or_default(),
                        track_title: row.title,
                        owner_key: canonical,
                    },
                );
            }
        }
    }

    index.excluded_members.clear();
    for (rel_key, list) in duplicates {
        let drop_pos: HashSet<usize> = list.iter().map(|(p, _)| *p).collect();
        if let Some(rows) = index.members.get_mut(&rel_key) {
            let mut idx_pos = 0usize;
            rows.retain(|_| {
                let keep = !drop_pos.contains(&idx_pos);
                idx_pos += 1;
                keep
            });
        }
        index
            .excluded_members
            .insert(rel_key, list.into_iter().map(|(_, v)| v).collect());
    }
    index.track_owners = owners;
    index.flat_dedupe = true;
    Ok(())
}
