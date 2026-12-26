use super::*;

pub(super) type ActiveCatalogState = (CancellationToken, Vec<String>);
pub(super) static ACTIVE_CATALOG: Lazy<Mutex<Option<ActiveCatalogState>>> =
    Lazy::new(|| Mutex::new(None));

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

pub(super) static ACTIVE_WORK_DIRS: Lazy<Mutex<HashSet<PathBuf>>> =
    Lazy::new(|| Mutex::new(HashSet::new()));

pub(super) struct ActiveWorkDirGuard(PathBuf);

impl ActiveWorkDirGuard {
    pub(super) fn new(path: PathBuf) -> Self {
        ACTIVE_WORK_DIRS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.clone());
        Self(path)
    }
}

impl Drop for ActiveWorkDirGuard {
    fn drop(&mut self) {
        ACTIVE_WORK_DIRS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

/// Immediately remove all in-flight `.download-*` staging directories registered by
/// active catalog downloads. Safe to call right before `std::process::exit` on
/// `SIGTERM`/`SIGINT`, where Rust `Drop` handlers would not otherwise run.
pub fn cleanup_active_work_dirs() -> usize {
    let dirs: Vec<PathBuf> = ACTIVE_WORK_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .collect();
    let mut removed = 0usize;
    for dir in dirs {
        if dir.exists() && std::fs::remove_dir_all(&dir).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Remove orphaned `.download-*` staging directories left behind in an artist's
/// folder (e.g. after a previous `SIGKILL` or crash), skipping any directory
/// currently tracked as active in this process.
pub fn cleanup_stale_work_dirs(artist_root: &Path) -> usize {
    let active: HashSet<PathBuf> = ACTIVE_WORK_DIRS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut removed = 0usize;
    for parent in [
        artist_root.to_path_buf(),
        artist_root.join("EP"),
        artist_root.join("SINGLES"),
    ] {
        let Ok(entries) = std::fs::read_dir(&parent) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || active.contains(&path) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with(".download-") && std::fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

pub fn cancel_artist_catalog(app: &HostRef) -> bool {
    let mut guard = ACTIVE_CATALOG.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((ref token, ref track_ids)) = *guard {
        token.cancel();
        let registry = app.registry();
        for tid in track_ids {
            registry.cancel_track(tid);
        }
        *guard = None;
        drop(guard);
        let _ = cleanup_active_work_dirs();
        return true;
    }
    false
}

pub(super) fn register_catalog_token(token: CancellationToken) {
    *ACTIVE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((token, Vec::new()));
}

pub(super) fn register_catalog_track(track_id: &str) {
    if let Some((_, ref mut ids)) = *ACTIVE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) {
        ids.push(track_id.to_string());
    }
}

pub(super) fn clear_catalog_token() {
    *ACTIVE_CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub(super) struct CatalogTokenGuard;

impl Drop for CatalogTokenGuard {
    fn drop(&mut self) {
        clear_catalog_token();
    }
}
