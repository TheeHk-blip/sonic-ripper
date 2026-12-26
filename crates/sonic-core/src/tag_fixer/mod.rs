//! Native Rust folder-level artist tag fixer (`fix-artist-tags`).
//!
//! Cleans an existing artist library folder using `sonic-core`'s primary +
//! featured performer rules, cost-guarded against estimated re-download time:
//!   1. Local `state.json` + `ytm-index.json` (YTM primary + featured credits)
//!   2. Local `yt-info` disk cache (filtered via `youtube::performer_credits_with_ytm`)
//!   3. Cost-guarded YTM index + release-member refresh
//!   4. Safe local cleanup of unambiguous noise (`clean_local_artist_tag` / `reconcile_without_info`)

mod lookup;
mod rules;
mod runner;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::catalog::{
    collect_audio_files_recursive, load_artist_state, probe_tag_value, title_from_filename,
    ArtistState,
};
use crate::download::{probe_audio_tags, retag_file};
use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::settings;
use crate::youtube::{
    artist_from_uploader, featured_from_title, info_cache_dir, is_inverted_or_alias_credit,
    is_non_performer_credit, is_placeholder_credit, performer_credits, performer_credits_with_ytm,
    push_unique_credit, role_lead_matches, YtDlpFullEntry,
};
use crate::ytm_index::{
    self, album_key, channel_browse_id, default_state_dir, normkey, read_cached_index,
    refresh_release_members, save_cached_index, slug, split_unlinked_artists, YtmClient, YtmIndex,
};

pub use rules::{clean_local_artist_tag, credited_artists_for_track, reconcile_without_info};
pub use runner::fix_artist_folder;

use lookup::*;
use rules::*;

pub(super) const REDOWNLOAD_SECS_PER_TRACK: f64 = 12.0;
pub(super) const RETAG_SECS_PER_FILE: f64 = 0.15;
pub(super) const YTM_BUILD_BASE_SECS: f64 = 8.0;
pub(super) const YTM_ALBUM_BROWSE_SECS: f64 = 0.5;
pub(super) const YT_INFO_SCAN_SECS_PER_FILE: f64 = 0.0012;

pub(super) static VERSION_TAG_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:remix|vip|mix|instrumental|acoustic|live|karaoke|dub|riddim|version)\b")
        .unwrap()
});
pub(super) static FEAT_STRIP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s+\b(?:feat|ft|featuring)\.?\s+.*$").unwrap());
pub(super) static VIDEO_ID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[?&]v=([A-Za-z0-9_-]+)").unwrap());
pub(super) static NON_ALNUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"[^a-z0-9]+").unwrap());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagsRequest {
    pub folder: String,
    #[serde(default)]
    pub artist_name: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub offline: bool,
    #[serde(default = "default_true")]
    pub refresh_index: bool,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub force_ytm: bool,
    #[serde(default)]
    pub workers: Option<usize>,
}

pub(super) fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagJob {
    pub file_path: String,
    pub relative_path: String,
    pub title: String,
    pub current_artist: String,
    pub new_artist: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixTagsResult {
    pub folder: String,
    pub artist_name: String,
    pub scanned: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub failed: usize,
    pub avoided: bool,
    pub avoided_reason: Option<String>,
    pub dry_run: bool,
    pub elapsed_secs: f64,
    pub saved_secs: f64,
    pub jobs: Vec<FixTagJob>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TagFixProgressEvent<'a> {
    pub(super) phase: &'a str,
    pub(super) completed: usize,
    pub(super) total: usize,
    pub(super) message: &'a str,
}

fn emit_fix_progress(app: &HostRef, payload: TagFixProgressEvent<'_>) {
    if let Ok(val) = serde_json::to_value(payload) {
        app.emit("tag-fix-progress", val);
    }
}
