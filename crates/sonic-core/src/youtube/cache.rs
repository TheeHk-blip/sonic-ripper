use super::*;

pub(super) const CACHE_TTL: Duration = Duration::from_secs(60 * 60);
pub(super) const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
pub(super) const SEARCH_CACHE_MAX_ENTRIES: usize = 512;

pub(super) struct CacheEntry {
    pub(super) value: Option<YoutubeMatch>,
    pub(super) inserted_at: Instant,
}

pub(super) static CACHE: Lazy<Mutex<HashMap<String, CacheEntry>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub(super) static INFO_CACHE_DISABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn set_info_cache_disabled(disabled: bool) {
    INFO_CACHE_DISABLED.store(disabled, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn info_cache_disabled() -> bool {
    INFO_CACHE_DISABLED.load(std::sync::atomic::Ordering::Relaxed)
        || env_flag_enabled("SONIC_NO_CACHE")
}

pub(super) const INFO_LOOKUP_CONCURRENCY: usize = 6;
pub(super) const INFO_CACHE_MAX_ENTRIES: usize = 1024;
pub(super) static INFO_LOOKUP_PERMITS: Lazy<Semaphore> =
    Lazy::new(|| Semaphore::new(INFO_LOOKUP_CONCURRENCY));
pub(super) static INFO_CACHE: Lazy<Mutex<HashMap<String, String>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

// The launcher runs one CLI process per album/single, so the HashMap above
// only helps inside a single process. A small shared on-disk cache lets later
// processes reuse the same raw yt-dlp entries instead of paying ~12 s again.
pub(super) const INFO_DISK_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);

pub(crate) fn info_cache_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("SONIC_INFO_CACHE_DIR") {
        if !dir.trim().is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    ProjectDirs::from("", "", "Sonic Ripper").map(|dirs| dirs.cache_dir().join("yt-info"))
}

// The launcher gives each run a private TMPDIR, so `cookie_args()` contains a
// different cookie *path* every time. Hashing every byte is also too strict:
// yt-dlp rewrites SIDCC/VISITOR_* tokens and their expiries on each run even
// though the account is unchanged. Fingerprint the stable auth cookies only.
pub(super) const VOLATILE_COOKIE_NAMES: &[&str] = &[
    "SIDCC",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
];

pub(super) fn hash_cookie_identity<H: Hasher>(hasher: &mut H) {
    let state = YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(path) = &state.cookies_path {
        "file".hash(hasher);
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                let mut stable: Vec<(String, String, String)> = text
                    .lines()
                    .filter_map(|raw_line| {
                        let line = raw_line.trim();
                        if line.is_empty() {
                            return None;
                        }
                        let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
                        if line.starts_with('#') {
                            return None;
                        }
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

pub(super) fn info_cache_entry_key(app: &HostRef, video_id: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // Cookies and the JS runtime change which metadata yt-dlp can extract.
    hash_cookie_identity(&mut hasher);
    js_runtime_args(app).hash(&mut hasher);
    let safe_id: String = video_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe_id}-{:016x}", hasher.finish())
}

#[cfg(test)]
pub(super) fn info_cache_key(app: &HostRef, video_id: &str) -> Option<PathBuf> {
    let dir = info_cache_dir()?;
    Some(dir.join(format!("{}.json", info_cache_entry_key(app, video_id))))
}

pub(super) fn read_info_disk_cache(entry_key: &str) -> Option<String> {
    let path = info_cache_dir()?.join(format!("{entry_key}.json"));
    let metadata = std::fs::metadata(&path).ok()?;
    let age = SystemTime::now()
        .duration_since(metadata.modified().ok()?)
        .ok()?;
    if age > INFO_DISK_CACHE_TTL {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub(super) fn write_info_disk_cache(entry_key: &str, raw: &str) {
    let Some(dir) = info_cache_dir() else { return };
    let path = dir.join(format!("{entry_key}.json"));
    if std::fs::create_dir_all(&dir).is_err() {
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

pub(super) type InFlightInfoMap = HashMap<String, Arc<tokio::sync::OnceCell<Option<String>>>>;

pub(super) static IN_FLIGHT_INFO: Lazy<Mutex<InFlightInfoMap>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

pub(super) struct InFlightInfoGuard {
    pub(super) key: String,
    pub(super) cell: Arc<tokio::sync::OnceCell<Option<String>>>,
}

impl Drop for InFlightInfoGuard {
    fn drop(&mut self) {
        let mut inflight = IN_FLIGHT_INFO
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if inflight
            .get(&self.key)
            .is_some_and(|current| Arc::ptr_eq(current, &self.cell))
        {
            inflight.remove(&self.key);
        }
    }
}
