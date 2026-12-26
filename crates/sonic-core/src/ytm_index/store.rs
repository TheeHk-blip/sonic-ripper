use super::*;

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
        let cli_state = base
            .data_local_dir()
            .join("sonic-ripper-cli")
            .join("ytm-batch-state");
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

pub(super) fn expand_tilde(path: &str) -> String {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(base) = directories::BaseDirs::new() {
            return base.home_dir().join(rest).to_string_lossy().into_owned();
        }
    }
    trimmed.to_string()
}

pub async fn read_cached_index(path: &Path) -> Option<YtmIndex> {
    let raw = tokio::fs::read_to_string(path).await.ok()?;
    let mut idx: YtmIndex = tokio::task::spawn_blocking(move || serde_json::from_str(&raw).ok())
        .await
        .ok()??;
    register_known_band(&idx.artist_name);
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
                    cover_url: track.cover_url.clone(),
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
    let index_clone = index.clone();
    let body = tokio::task::spawn_blocking(move || {
        serde_json::to_string_pretty(&index_clone)
            .map_err(|e| AppError::Other(format!("Failed to serialize YTM index: {e}")))
    })
    .await
    .map_err(|e| AppError::Other(format!("Task join error: {e}")))??;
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
