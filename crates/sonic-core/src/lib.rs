//! Shared engine for Sonic Ripper.
//!
//! Everything that does real work — URL analysis, YouTube matching, the
//! yt-dlp/ffmpeg pipelines, settings and naming — lives here so the Tauri
//! desktop app and the CLI can use exactly the same code. Platform-specific
//! concerns (sidecar processes, event delivery, data dir) are supplied by a
//! [`Host`] implementation.

pub mod analyze;
pub mod cancel;
pub mod catalog;
pub mod download;
pub mod error;
pub mod host;
pub mod http;
pub mod logger;
pub mod models;
pub mod network;
pub mod settings;
pub mod spotify;
pub mod tag_fixer;
pub mod update;
pub mod wiki;
pub mod youtube;
pub mod ytm_index;

pub use analyze::{
    analyze, analyze_with_hints, analyze_with_hints_and_exclusions,
    analyze_with_hints_exclusions_and_credits, resolve_scraped_playlist_stream, AnalyzeProgress,
};
pub use catalog::{
    cancel_artist_catalog, discover_artist_catalog, download_artist_catalog,
    CatalogDiscoverRequest, CatalogDiscoverResult, CatalogDownloadRequest, CatalogDownloadResult,
    CatalogItem, CatalogItemOutcome, ExplicitPreference,
};
pub use download::{
    compute_collection_display_name, download_batch, download_batch_stream, download_track,
    probe_audio_tags, retag_file, DownloadBatchArgs, DownloadTrackArgs,
};
pub use error::{AppError, AppResult};
pub use host::{Host, HostRef};
pub use models::{AnalyzeResult, Track};
pub use network::NetworkStatus;
pub use tag_fixer::{fix_artist_folder, FixTagJob, FixTagsRequest, FixTagsResult};
