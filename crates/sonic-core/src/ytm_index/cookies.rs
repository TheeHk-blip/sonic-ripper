use super::*;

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

pub(super) fn default_cookie_file_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(env_path) = std::env::var("YTM_COOKIE_FILE") {
        if !env_path.trim().is_empty() {
            paths.push(PathBuf::from(expand_tilde(&env_path)));
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        paths.push(base.home_dir().join("music.youtube.com_cookies.txt"));
        paths.push(
            base.home_dir()
                .join(".config")
                .join("sonic-ripper")
                .join("cookies.txt"),
        );
    }
    paths
}

pub(super) async fn extract_browser_cookies(app: &HostRef, browser: &str) -> AppResult<String> {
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
    let output = app.run_output("sonic-yt-dlp", args).await?;
    if !output.success {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let msg = if detail.is_empty() {
            format!("Failed to extract browser cookies from '{browser}'")
        } else {
            format!("Failed to extract browser cookies from '{browser}': {detail}")
        };
        return Err(AppError::Other(msg));
    }
    tokio::fs::read_to_string(&ck_path)
        .await
        .map_err(AppError::from)
}
