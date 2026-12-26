use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;

const FALLBACK_CHROME_MAJOR: u32 = 131;
const CHROME_VERSION_TTL_SECS: f64 = 24.0 * 3600.0;

static CACHED_CHROME_MAJOR: AtomicU32 = AtomicU32::new(0);
static CHROME_VERSION_FETCHED_AT: Lazy<tokio::sync::RwLock<Option<f64>>> =
    Lazy::new(|| tokio::sync::RwLock::new(None));

fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn env_user_agent_override() -> Option<String> {
    for key in ["YTM_USER_AGENT", "SONIC_USER_AGENT"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn chrome_version_history_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            "win_arm64"
        } else {
            "win64"
        }
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "mac_arm64"
        } else {
            "mac"
        }
    } else {
        "linux"
    }
}

fn parse_chrome_major_from_version_history(json: &serde_json::Value) -> Option<u32> {
    let version = json
        .pointer("/versions/0/version")
        .and_then(serde_json::Value::as_str)?;
    let major = version.split('.').next()?.trim().parse::<u32>().ok()?;
    (major >= 100).then_some(major)
}

/// Build a platform-appropriate Chrome-compatible User-Agent string so requests
/// match the host OS/architecture instead of hardcoding a single machine.
pub fn platform_user_agent(chrome_major: u32) -> String {
    let platform = if cfg!(target_os = "windows") {
        if cfg!(target_arch = "aarch64") {
            "Windows NT 10.0; Win64; ARM64"
        } else {
            "Windows NT 10.0; Win64; x64"
        }
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10_15_7"
    } else if cfg!(target_arch = "aarch64") {
        "X11; Linux aarch64"
    } else {
        "X11; Linux x86_64"
    };
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{chrome_major}.0.0.0 Safari/537.36"
    )
}

/// Resolve the active User-Agent synchronously: env override, cached live Chrome
/// major version if already fetched, otherwise the OS-appropriate fallback.
pub fn user_agent() -> String {
    if let Some(val) = env_user_agent_override() {
        return val;
    }
    let cached = CACHED_CHROME_MAJOR.load(Ordering::Relaxed);
    let major = if cached >= 100 {
        cached
    } else {
        FALLBACK_CHROME_MAJOR
    };
    platform_user_agent(major)
}

/// Resolve the active User-Agent asynchronously, refreshing the current stable
/// Chrome major version from Google's Version History API at most once every 24h.
pub async fn resolve_user_agent() -> String {
    if let Some(val) = env_user_agent_override() {
        return val;
    }
    let now = now_unix_secs();
    {
        let fetched = CHROME_VERSION_FETCHED_AT.read().await;
        let cached = CACHED_CHROME_MAJOR.load(Ordering::Relaxed);
        if cached >= 100 {
            if let Some(ts) = *fetched {
                if now - ts < CHROME_VERSION_TTL_SECS {
                    return platform_user_agent(cached);
                }
            }
        }
    }

    let url = format!(
        "https://versionhistory.googleapis.com/v1/chrome/platforms/{}/channels/stable/versions?page_size=1",
        chrome_version_history_platform()
    );
    let fetched_major = match client()
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| parse_chrome_major_from_version_history(&v)),
        _ => None,
    };

    let major = if let Some(m) = fetched_major {
        CACHED_CHROME_MAJOR.store(m, Ordering::Relaxed);
        let mut ts = CHROME_VERSION_FETCHED_AT.write().await;
        *ts = Some(now);
        m
    } else {
        let cached = CACHED_CHROME_MAJOR.load(Ordering::Relaxed);
        if cached >= 100 {
            cached
        } else {
            let mut ts = CHROME_VERSION_FETCHED_AT.write().await;
            *ts = Some(now);
            FALLBACK_CHROME_MAJOR
        }
    };
    platform_user_agent(major)
}

static HTTP_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(16)
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .expect("failed to build shared reqwest client")
});

pub fn client() -> reqwest::Client {
    HTTP_CLIENT.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chrome_major_from_version_history() {
        let json = serde_json::json!({
            "versions": [{ "name": "chrome/platforms/linux/channels/stable/versions/135.0.7049.42", "version": "135.0.7049.42" }]
        });
        assert_eq!(parse_chrome_major_from_version_history(&json), Some(135));
        assert_eq!(
            parse_chrome_major_from_version_history(&serde_json::json!({})),
            None
        );
    }
}
