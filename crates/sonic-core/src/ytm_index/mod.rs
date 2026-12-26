//! YouTube Music InnerTube artist index client and local index cache.
//!
//! Mirrors the discovery flow on `music.youtube.com` using signed-in Netscape
//! cookies (`SAPISIDHASH`) so album/EP/single metadata and exact playlist/video
//! IDs are resolved without slow per-track searches.

mod builder;
mod client;
mod cookies;
mod innertube;
mod models;
mod normalize;
mod parser;
mod store;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::youtube::{self, is_placeholder_credit, push_unique_credit};

pub use builder::{
    album_playlist, build_index, fetch_playlist_tracks, fetch_single_track, missing_playlist_keys,
    prune_duplicate_members, prune_duplicate_members_in_memory, refresh_release_members,
    release_id_warning, resolve_single_release,
};
pub use client::{cached_matcher_client, resolve_channel_argument, YtmClient};
pub use cookies::parse_netscape_cookies;
pub(crate) use innertube::{fetch_video_info_innertube, search_music_innertube};
pub use models::{
    now_unix_secs, YtmIndex, YtmMemberRow, YtmReleaseEntry, YtmTrackEntry, YtmTrackOwner,
    YtmVideoEntry,
};
pub use normalize::{
    album_index_key, album_key, channel_browse_id, dedupe_artists, find_release,
    is_explicit_variant, normkey, register_known_band, release_key, slug, split_unlinked_artists,
    title_has_clean_marker, title_has_explicit_marker, variant_base_title,
};
pub use store::{default_state_dir, is_fresh, read_cached_index, save_cached_index};

use cookies::*;
use normalize::*;
use parser::*;
use store::expand_tilde;

pub(super) const ORIGIN: &str = "https://music.youtube.com";
/// Safety cap on continuation pages per listing. Loops also stop on a repeated
/// token or a missing token; hitting this cap is logged.
pub(super) const MAX_CONTINUATION_PAGES: usize = 500;

/// Per-tile / per-page chatter. Silent unless the `YTM_VERBOSE` env var is set.
pub(super) fn log_detail(msg: String) {
    if std::env::var_os("YTM_VERBOSE").is_some() {
        logger::info(msg);
    }
}

pub(super) fn log_warn(msg: String) {
    logger::info(format!("[Catalog][warn] {msg}"));
}
