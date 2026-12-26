use super::*;

pub(super) const PATHFINDER_PAGE_SIZE: u32 = 100;
pub(super) const PATHFINDER_MAX_PAGES: u32 = 50; // safety cap (~5k tracks) against a bad totalCount

#[derive(serde::Serialize, serde::Deserialize, Default, Clone)]
pub(super) struct PathfinderConfig {
    client_token: Option<String>,
    pathfinder_hash: Option<String>,
    get_album_hash: Option<String>,
}

pub(super) fn pathfinder_config_path() -> Option<std::path::PathBuf> {
    let dirs = directories::ProjectDirs::from("com", "TheeHk-blip", "sonicripper")?;
    let dir = dirs.config_dir();
    std::fs::create_dir_all(dir).ok()?;
    Some(dir.join("spotify_pathfinder.json"))
}

pub(super) fn load_pathfinder_config() -> PathfinderConfig {
    pathfinder_config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(super) fn save_pathfinder_config(cfg: &PathfinderConfig) {
    let Some(path) = pathfinder_config_path() else {
        logger::warn(
            "[Spotify Scraper] couldn't resolve config dir — settings won't persist".to_string(),
        );
        return;
    };
    match serde_json::to_string_pretty(cfg) {
        Ok(json) => {
            use std::io::Write;
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let tmp = path.with_extension(format!("json.{}.{stamp}.tmp", std::process::id()));
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let res = opts
                .open(&tmp)
                .and_then(|mut f| f.write_all(json.as_bytes()))
                .and_then(|()| std::fs::rename(&tmp, &path));
            if let Err(e) = res {
                let _ = std::fs::remove_file(&tmp);
                logger::warn(format!(
                    "[Spotify Scraper] failed writing {}: {e}",
                    path.display()
                ));
            }
        }
        Err(e) => logger::warn(format!(
            "[Spotify Scraper] failed serializing pathfinder config: {e}"
        )),
    }
}

pub(super) static PATHFINDER_CONFIG: Lazy<std::sync::Mutex<PathfinderConfig>> =
    Lazy::new(|| std::sync::Mutex::new(load_pathfinder_config()));

pub fn set_pathfinder_hash(hash: String) {
    let trimmed = hash.trim().to_string();
    let mut guard = PATHFINDER_CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    guard.pathfinder_hash = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    };
    save_pathfinder_config(&guard);
}

pub fn pathfinder_hash() -> Option<String> {
    PATHFINDER_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pathfinder_hash
        .clone()
}

pub fn set_get_album_hash(hash: String) {
    let trimmed = hash.trim().to_string();
    let mut guard = PATHFINDER_CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_album_hash = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    };
    save_pathfinder_config(&guard);
}

pub fn get_album_hash() -> Option<String> {
    PATHFINDER_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_album_hash
        .clone()
}

pub fn set_spotify_client_token(token: String) {
    let trimmed = token.trim().to_string();
    let mut guard = PATHFINDER_CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    guard.client_token = if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    };
    save_pathfinder_config(&guard);
}

pub fn spotify_client_token() -> Option<String> {
    PATHFINDER_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .client_token
        .clone()
}
