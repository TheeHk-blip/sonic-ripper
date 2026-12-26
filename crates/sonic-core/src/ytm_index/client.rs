use super::*;

pub(super) const YTM_RUNTIME_TTL_SECS: f64 = 12.0 * 3600.0;

pub(super) static INNERTUBE_CLIENT_VERSION_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""INNERTUBE_CLIENT_VERSION"\s*:\s*"([^"]+)""#).unwrap());
pub(super) static INNERTUBE_HL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""HL"\s*:\s*"([^"]+)""#).unwrap());
pub(super) static INNERTUBE_GL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#""GL"\s*:\s*"([^"]+)""#).unwrap());
pub(super) static YTM_RUNTIME_CACHE: Lazy<tokio::sync::RwLock<Option<YtmRuntimeConfig>>> =
    Lazy::new(|| tokio::sync::RwLock::new(None));

#[derive(Debug, Clone, PartialEq)]
pub(super) struct YtmRuntimeConfig {
    pub(super) client_version: String,
    pub(super) hl: String,
    pub(super) gl: Option<String>,
    pub(super) user_agent: String,
    pub(super) fetched_at: f64,
}

pub(super) fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(super) fn fallback_client_version() -> String {
    format!("1.{}.01.00", chrono::Utc::now().format("%Y%m%d"))
}

pub(super) fn detect_system_locale() -> (String, Option<String>) {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(raw) = non_empty_env(key) {
            let trimmed = raw.split('.').next().unwrap_or(&raw).trim();
            if trimmed.eq_ignore_ascii_case("C") || trimmed.eq_ignore_ascii_case("POSIX") {
                continue;
            }
            let normalized = trimmed.replace('_', "-");
            let mut parts = normalized.split('-');
            let lang = parts.next().unwrap_or("").trim().to_ascii_lowercase();
            let region = parts
                .next()
                .map(|r| r.trim().to_ascii_uppercase())
                .filter(|r| r.len() == 2 && r.chars().all(|c| c.is_ascii_alphabetic()));
            if !lang.is_empty() {
                let hl = match &region {
                    Some(r) => format!("{lang}-{r}"),
                    None => lang,
                };
                return (hl, region);
            }
        }
    }
    ("en".to_string(), None)
}

pub(super) fn parse_ytm_runtime_from_html(
    html: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let client_version = INNERTUBE_CLIENT_VERSION_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty());
    let hl = INNERTUBE_HL_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty());
    let gl = INNERTUBE_GL_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
        .filter(|s| !s.is_empty());
    (client_version, hl, gl)
}

pub(super) async fn fetch_ytm_runtime_config(cookie_header: &str) -> YtmRuntimeConfig {
    let now = now_unix_secs();
    let user_agent = crate::http::resolve_user_agent().await;
    let (sys_hl, sys_gl) = detect_system_locale();

    let mut req = crate::http::client()
        .get(format!("{ORIGIN}/"))
        .timeout(Duration::from_secs(15))
        .header("User-Agent", &user_agent)
        .header("Accept-Language", format!("{sys_hl},en;q=0.8"));
    if !cookie_header.is_empty() {
        req = req.header("Cookie", cookie_header);
    }

    let (fetched_version, fetched_hl, fetched_gl) = match req.send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(html) => parse_ytm_runtime_from_html(&html),
            Err(_) => (None, None, None),
        },
        _ => (None, None, None),
    };

    YtmRuntimeConfig {
        client_version: fetched_version.unwrap_or_else(fallback_client_version),
        hl: fetched_hl.unwrap_or(sys_hl),
        gl: fetched_gl.or(sys_gl),
        user_agent,
        fetched_at: now,
    }
}

pub(super) async fn get_ytm_runtime_config(cookie_header: &str) -> YtmRuntimeConfig {
    let now = now_unix_secs();
    {
        let cache = YTM_RUNTIME_CACHE.read().await;
        if let Some(ref cfg) = *cache {
            if now - cfg.fetched_at < YTM_RUNTIME_TTL_SECS {
                return cfg.clone();
            }
        }
    }
    let cfg = fetch_ytm_runtime_config(cookie_header).await;
    let mut cache = YTM_RUNTIME_CACHE.write().await;
    *cache = Some(cfg.clone());
    cfg
}

#[derive(Debug, Clone)]
pub struct YtmClient {
    pub(super) cookies: HashMap<String, String>,
    pub(super) cookie_header: String,
    pub(super) client_version_override: Option<String>,
    pub(super) hl_override: Option<String>,
    pub(super) gl_override: Option<String>,
    pub(super) user_agent_override: Option<String>,
}

impl YtmClient {
    pub fn from_cookies(cookies: HashMap<String, String>) -> Self {
        let cookie_header = cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        Self {
            cookies,
            cookie_header,
            client_version_override: non_empty_env("YTM_CLIENT_VERSION"),
            hl_override: non_empty_env("YTM_HL"),
            gl_override: non_empty_env("YTM_GL"),
            user_agent_override: non_empty_env("YTM_USER_AGENT")
                .or_else(|| non_empty_env("SONIC_USER_AGENT")),
        }
    }

    async fn resolve_runtime(&self) -> (String, String, Option<String>, String) {
        let need_fetch = self.client_version_override.is_none()
            || self.hl_override.is_none()
            || self.gl_override.is_none();
        let fetched = if need_fetch {
            Some(get_ytm_runtime_config(&self.cookie_header).await)
        } else {
            None
        };
        let client_version = self
            .client_version_override
            .clone()
            .or_else(|| fetched.as_ref().map(|c| c.client_version.clone()))
            .unwrap_or_else(fallback_client_version);
        let hl = self
            .hl_override
            .clone()
            .or_else(|| fetched.as_ref().map(|c| c.hl.clone()))
            .unwrap_or_else(|| detect_system_locale().0);
        let gl = self
            .gl_override
            .clone()
            .or_else(|| fetched.as_ref().and_then(|c| c.gl.clone()));
        let user_agent = self
            .user_agent_override
            .clone()
            .or_else(|| fetched.as_ref().map(|c| c.user_agent.clone()))
            .unwrap_or_else(crate::http::user_agent);
        (client_version, hl, gl, user_agent)
    }

    pub async fn try_load_or_anonymous(app: Option<&HostRef>) -> Self {
        Self::try_load(app, None)
            .await
            .unwrap_or_else(|_| Self::from_cookies(HashMap::new()))
    }

    pub fn is_authenticated(&self) -> bool {
        self.cookies
            .get("SAPISID")
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    pub async fn try_load(
        app: Option<&HostRef>,
        override_cookie_path: Option<&Path>,
    ) -> AppResult<Self> {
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
                if let Ok(client) = Self::validate_raw_cookies(&raw, "app YouTube cookies settings")
                {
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
                if let Ok(client) =
                    Self::validate_raw_cookies(&raw, &format!("browser:{browser_name}"))
                {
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
        if cookies
            .get("SAPISID")
            .map(|s| !s.is_empty())
            .unwrap_or(false)
        {
            return Ok(Self::from_cookies(cookies));
        }
        let with_expired = parse_netscape_cookies(raw, true);
        if with_expired
            .get("SAPISID")
            .map(|s| !s.is_empty())
            .unwrap_or(false)
        {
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
                use std::fmt::Write;
                let _ = write!(hex, "{b:02x}");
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
        self.api_q(endpoint, extra, "").await
    }

    /// Like [`api`](Self::api) with raw extra query parameters (e.g. `&ctoken=..`).
    pub async fn api_q(&self, endpoint: &str, extra: Value, query: &str) -> AppResult<Value> {
        let (client_version, hl, gl, user_agent) = self.resolve_runtime().await;
        let mut client_ctx = serde_json::Map::new();
        client_ctx.insert(
            "clientName".to_string(),
            Value::String("WEB_REMIX".to_string()),
        );
        client_ctx.insert(
            "clientVersion".to_string(),
            Value::String(client_version.clone()),
        );
        client_ctx.insert("hl".to_string(), Value::String(hl));
        if let Some(gl) = gl {
            client_ctx.insert("gl".to_string(), Value::String(gl));
        }
        let mut body = serde_json::json!({
            "context": {
                "client": Value::Object(client_ctx)
            }
        });
        if let (Some(base), Some(extra_obj)) = (body.as_object_mut(), extra.as_object()) {
            for (k, v) in extra_obj {
                base.insert(k.clone(), v.clone());
            }
        }

        let auth = self.auth_header();
        let url = format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false{query}");
        let client = crate::http::client();

        let mut last_err = String::from("request failed");
        let mut is_network_err = false;
        for attempt in 0..4usize {
            let mut req = client
                .post(&url)
                .timeout(Duration::from_secs(60))
                .header("User-Agent", &user_agent)
                .header("Content-Type", "application/json")
                .header("X-Youtube-Client-Name", "67")
                .header("X-Youtube-Client-Version", &client_version)
                .header("X-Origin", ORIGIN)
                .header("Origin", ORIGIN)
                .header("Referer", format!("{ORIGIN}/"));
            if let Some(ref auth_val) = auth {
                req = req
                    .header("X-Youtube-Bootstrap-Logged-In", "true")
                    .header("X-Goog-AuthUser", "0")
                    .header("Authorization", auth_val);
            }
            if !self.cookie_header.is_empty() {
                req = req.header("Cookie", &self.cookie_header);
            }

            match req.json(&body).send().await {
                Ok(resp) => {
                    is_network_err = false;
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
                    is_network_err = true;
                    last_err = format!("YTM {endpoint}: {e}");
                    if attempt < 3 {
                        tokio::time::sleep(Duration::from_secs(1u64 << attempt.min(2))).await;
                        continue;
                    }
                }
            }
        }
        if is_network_err {
            Err(AppError::Network(last_err))
        } else {
            Err(AppError::Other(last_err))
        }
    }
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

pub(super) const MATCHER_CLIENT_TTL: Duration = Duration::from_secs(300);

pub(super) struct CachedMatcherClient {
    pub(super) key: (Option<String>, Option<String>),
    pub(super) client: YtmClient,
    pub(super) loaded_at: std::time::Instant,
}

pub(super) static MATCHER_CLIENT_CACHE: Lazy<tokio::sync::Mutex<Option<CachedMatcherClient>>> =
    Lazy::new(|| tokio::sync::Mutex::new(None));

/// Load (and briefly cache) a [`YtmClient`] for matcher calls so we do not
/// re-read cookie files or spawn browser cookie extraction on every candidate.
pub async fn cached_matcher_client(app: Option<&HostRef>) -> YtmClient {
    let key = youtube::youtube_cookie_source();
    {
        let guard = MATCHER_CLIENT_CACHE.lock().await;
        if let Some(cached) = guard.as_ref() {
            if cached.key == key && cached.loaded_at.elapsed() < MATCHER_CLIENT_TTL {
                return cached.client.clone();
            }
        }
    }
    let client = YtmClient::try_load_or_anonymous(app).await;
    let mut guard = MATCHER_CLIENT_CACHE.lock().await;
    *guard = Some(CachedMatcherClient {
        key,
        client: client.clone(),
        loaded_at: std::time::Instant::now(),
    });
    client
}
