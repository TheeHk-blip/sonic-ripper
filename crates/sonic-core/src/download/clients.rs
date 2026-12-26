use std::sync::Mutex;

use crate::error::AppError;
use crate::logger;

use super::subprocess::error_lines;

#[derive(Clone, Copy)]
pub(super) enum StreamKind {
    Audio,
    Video,
}

pub(super) const AUDIO_CLIENT_CHAIN: &[Option<&str>] =
    &[Some("web_music"), None, Some("android,web"), Some("tv")];
pub(super) const VIDEO_CLIENT_CHAIN: &[Option<&str>] = &[None, Some("web_embedded,tv"), Some("tv")];
pub(super) const RETRY_ON_BOT_CHALLENGE: bool = true;

// Last client that produced a download, per stream kind (`Some(None)` = the
// yt-dlp default worked). Next download tries it first. Process-lifetime only.
pub(super) static LAST_GOOD_AUDIO_CLIENT: Mutex<Option<Option<String>>> = Mutex::new(None);
pub(super) static LAST_GOOD_VIDEO_CLIENT: Mutex<Option<Option<String>>> = Mutex::new(None);

impl StreamKind {
    fn defaults(self) -> &'static [Option<&'static str>] {
        match self {
            StreamKind::Audio => AUDIO_CLIENT_CHAIN,
            StreamKind::Video => VIDEO_CLIENT_CHAIN,
        }
    }
    fn last_good(self) -> &'static Mutex<Option<Option<String>>> {
        match self {
            StreamKind::Audio => &LAST_GOOD_AUDIO_CLIENT,
            StreamKind::Video => &LAST_GOOD_VIDEO_CLIENT,
        }
    }
    pub(super) fn stem(self) -> &'static str {
        match self {
            StreamKind::Audio => "audio",
            StreamKind::Video => "video",
        }
    }
}

pub(super) fn parse_client_spec(spec: &str) -> Vec<Option<String>> {
    let mut chain: Vec<Option<String>> = Vec::new();
    for entry in spec.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let parsed = if entry.eq_ignore_ascii_case("default") {
            Some(None)
        } else if entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ',' | '-' | '+'))
        {
            Some(Some(entry.to_string()))
        } else {
            logger::warn(format!("Ignoring invalid yt-dlp client entry \"{entry}\""));
            None
        };
        if let Some(client) = parsed {
            if !chain.contains(&client) {
                chain.push(client);
            }
        }
    }
    chain
}

// Moves the last known good client (if it is part of the chain) to the front.
pub(super) fn order_chain(
    mut chain: Vec<Option<String>>,
    last_good: Option<Option<String>>,
) -> Vec<Option<String>> {
    if let Some(good) = last_good {
        if let Some(pos) = chain.iter().position(|c| *c == good) {
            let client = chain.remove(pos);
            chain.insert(0, client);
        }
    }
    chain
}

// Override (if valid) else the built-in chain, reordered by the session cache.
pub(super) fn build_client_chain(kind: StreamKind, spec: Option<&str>) -> Vec<Option<String>> {
    let mut chain = spec.map(parse_client_spec).unwrap_or_default();
    if chain.is_empty() {
        chain = kind
            .defaults()
            .iter()
            .map(|c| c.map(str::to_string))
            .collect();
    }
    let last_good = kind
        .last_good()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    order_chain(chain, last_good)
}

pub(super) fn remember_good_client(kind: StreamKind, client: &Option<String>) {
    *kind
        .last_good()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(client.clone());
}

// Only failures that a different client could plausibly fix are retried.
// Cancellation, ffmpeg/merge problems, bad URLs, etc. are returned at once.
pub(super) fn is_client_dependent(e: &AppError) -> bool {
    match e {
        AppError::Forbidden => true,
        AppError::YoutubeBotDetected => RETRY_ON_BOT_CHALLENGE,
        AppError::YtDlpFailed(msg) => {
            let m = error_lines(msg).to_lowercase();
            [
                "requested format is not available",
                "http error",
                "unable to extract",
                "no video formats",
                "nsig",
                "player response",
                "did not get any data blocks",
                "unable to download",
            ]
            .iter()
            .any(|marker| m.contains(marker))
        }
        _ => false,
    }
}

pub(super) fn append_player_client_arg(args: &mut Vec<String>, client: Option<&str>) {
    if let Some(c) = client {
        let mut spec = format!("youtube:player_client={c}");
        if c.split(',').any(|p| p == "web_music") {
            spec.push_str(";formats=missing_pot");
        }
        args.push("--extractor-args".into());
        args.push(spec);
    }
}
