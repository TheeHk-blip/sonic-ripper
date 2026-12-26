mod config;
mod embed;
mod pathfinder;
mod scrape;
#[cfg(test)]
mod tests;
mod url;

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::Semaphore;

use crate::error::AppResult;
use crate::http;
use crate::logger;
use crate::models::{ScrapedResult, ScrapedTrackItem};

pub use config::{
    get_album_hash, pathfinder_hash, set_get_album_hash, set_pathfinder_hash,
    set_spotify_client_token, spotify_client_token,
};
pub use embed::resolve_album_year;
pub use scrape::scrape_spotify;
pub(crate) use url::decode_html;
pub use url::looks_like_spotify_link;

use config::{PATHFINDER_MAX_PAGES, PATHFINDER_PAGE_SIZE};
use embed::*;
use pathfinder::*;
use url::*;

pub(super) static URI_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)spotify:(track|playlist|album|artist):([a-zA-Z0-9]+)").unwrap());
pub(super) static URL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)open\.spotify\.com/(?:intl-[a-z]{2,3}(?:-[a-z]{2,3})?/)?(track|playlist|album|artist)/([a-zA-Z0-9]+)").unwrap()
});
pub(super) static NEXT_DATA_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<script id="__NEXT_DATA__"[^>]*>(.*?)</script>"#).unwrap());
pub(super) static YEAR_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b(19|20)\d{2}\b").unwrap());
pub(super) static OG_DESC_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)<meta\s+property="og:description"\s+content="([^"]+)""#).unwrap()
});
pub(super) static OG_IMAGE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?i)<meta\s+property="og:image"\s+content="([^"]+)""#).unwrap());
pub(super) static MUSIC_DATE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)<meta\s+(?:name|property)=["'](?:music|og):release_date["']\s+content=["']([^"']+)["']"#).unwrap()
});
pub(super) static OG_TITLE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?i)<meta\s+property=["']og:title["']\s+content=["']([^"']+)["']"#).unwrap()
});
