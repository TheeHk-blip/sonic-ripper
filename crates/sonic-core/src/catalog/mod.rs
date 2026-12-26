//! Native Rust artist catalog discovery & incremental batch downloader (`get-catalog`).
//!
//! Combines YouTube Music InnerTube artist indexing, Wikipedia discography
//! reference lists, local library folder detection, flat YTM duplicate
//! pruning, and `sonic-core`'s download + performer-only metadata pipeline.

mod classify;
mod discover;
mod download;
mod fs;
mod models;
mod state;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::download::{download_track, probe_audio_tags, retag_file, DownloadTrackArgs};
use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::models::Track;
use crate::settings::{self, DEFAULT_BATCH_CONCURRENCY};
use crate::wiki::{self, WikiEntry};
use crate::ytm_index::{
    self, album_index_key, album_key, default_state_dir, is_fresh, normkey,
    prune_duplicate_members, read_cached_index, refresh_release_members, release_id_warning,
    resolve_channel_argument, save_cached_index, slug, YtmClient, YtmIndex,
};

pub use classify::{is_dub_release, is_rerelease};
pub use discover::discover_artist_catalog;
pub use download::download_artist_catalog;
pub use fs::{
    collect_audio_files_recursive, collect_audio_files_shallow, is_audio_path, is_library_folder,
    probe_tag_value, resolve_artist_folder, sanitize_filename, title_from_filename,
};
pub use models::{
    AlbumStateRecord, ArtistState, CatalogDiscoverRequest, CatalogDiscoverResult,
    CatalogDownloadRequest, CatalogDownloadResult, CatalogItem, CatalogItemOutcome,
    CatalogTrackPreview, ExplicitPreference, SingleStateMeta, SingleStateRecord,
};
pub use state::{
    cancel_artist_catalog, cleanup_active_work_dirs, cleanup_stale_work_dirs, load_artist_state,
    save_artist_state,
};

use classify::*;
use fs::*;
use models::*;
use state::*;

fn emit_progress(app: &HostRef, payload: CatalogProgressEvent<'_>) {
    if let Ok(val) = serde_json::to_value(payload) {
        app.emit("catalog-progress", val);
    }
}
