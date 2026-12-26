use super::*;

#[derive(Default)]
pub(super) struct YoutubeCookieState {
    pub(super) cookies_path: Option<String>,
    pub(super) cookies_raw: Option<String>,
    pub(super) cookies_from_browser: Option<String>,
}

pub(super) static YOUTUBE_COOKIES: Lazy<Mutex<YoutubeCookieState>> =
    Lazy::new(|| Mutex::new(YoutubeCookieState::default()));

pub(super) fn write_private_file(path: &std::path::Path, contents: &str) -> std::io::Result<()> {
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
    let path =
        std::env::temp_dir().join(format!("sonic-youtube-cookies-{}.txt", std::process::id()));
    let normalized = raw_cookies.filter(|s| !s.trim().is_empty());
    if state.cookies_raw == normalized
        && normalized.as_ref().is_none_or(|_| {
            state
                .cookies_path
                .as_deref()
                .is_some_and(|p| std::path::Path::new(p).exists())
        })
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
    (
        state.cookies_path.clone(),
        state.cookies_from_browser.clone(),
    )
}

// The `--cookies`/`--cookies-from-browser` args to append to every sidecar
// invocation in this module, given whatever was last set via
// `set_youtube_cookies`/`set_cookies_from_browser`. Empty if neither is set
// (the previous, cookie-less behavior).
pub(super) fn cookie_args() -> Vec<String> {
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
