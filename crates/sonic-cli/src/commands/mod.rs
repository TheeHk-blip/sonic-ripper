mod argv;
mod catalog;
mod display;
mod select;
mod tagfix;
#[cfg(test)]
mod tests;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use clap::Args;
use console::{Key, Term};
use sonic_core::host::HostRef;
use sonic_core::{
    discover_artist_catalog, download_artist_catalog, fix_artist_folder, AppError, AppResult,
    CatalogDiscoverRequest, CatalogDiscoverResult, CatalogDownloadRequest, CatalogDownloadResult,
    CatalogItem, ExplicitPreference, FixTagsRequest, FixTagsResult,
};

pub use argv::{normalize_catalog_argv, parse_artist_list};
pub use catalog::run_catalog;
pub use tagfix::run_fix_tags;

use argv::*;
use display::*;
use select::*;

#[derive(Args, Debug, Clone)]
pub struct CatalogArgs {
    /// Artist name or YouTube Music channel URL/ID
    #[arg(value_name = "ARTIST")]
    pub artist: Option<String>,

    /// One or more artists: --artists['a', 'b']
    #[arg(long = "artists", value_name = "LIST", conflicts_with = "artist")]
    pub artists: Vec<String>,

    /// Download only these song titles and skip the album catalog: --songs['a', 'b'] or nested --songs[['a'],['b','c']] with --artists
    #[arg(long = "songs", value_name = "TITLES")]
    pub songs: Vec<String>,

    /// Explicit YouTube Music channel URL or UC... browse ID
    #[arg(long, value_name = "URL_OR_ID")]
    pub ytm_channel: Option<String>,

    /// Destination folder for this artist's library (overrides download_folder/<artist>)
    #[arg(long, value_name = "DIR")]
    pub artist_folder: Option<PathBuf>,

    /// Force rebuild of the cached YouTube Music index
    #[arg(long)]
    pub refresh_index: bool,

    /// Cached index max age in days
    #[arg(long, value_name = "DAYS")]
    pub index_age_days: Option<u64>,

    /// Only discover and print the catalog without downloading
    #[arg(long)]
    pub status_only: bool,

    /// Print JSON result to stdout (suitable for scripting)
    #[arg(long)]
    pub json: bool,

    /// Interactively select albums and singles to download
    #[arg(long)]
    pub select: bool,

    /// Include dubs/reissues/live/remix variants by default
    #[arg(long)]
    pub include_dubs: bool,

    /// Albums to download: --albums['a', 'b'] or nested --albums[[1,2],[4,5]] with --artists
    #[arg(long = "albums", value_name = "LIST")]
    pub albums: Vec<String>,

    /// Singles to download: comma-separated 1-based indexes, keys, or title matches, or 'all'/'none'/'recommended'
    #[arg(long, value_name = "LIST")]
    pub singles: Option<String>,

    /// Disable automatic album folder year fixing
    #[arg(long)]
    pub no_auto_fix_year: bool,

    /// Skip explicit versions when a clean/radio-edit duplicate of the same track or album exists
    #[arg(long, conflicts_with = "skip_clean")]
    pub skip_explicit: bool,

    /// Skip clean/radio-edit versions when an explicit duplicate of the same track or album exists
    #[arg(long, conflicts_with = "skip_explicit")]
    pub skip_clean: bool,
}

impl CatalogArgs {
    pub fn explicit_preference(&self) -> ExplicitPreference {
        if self.skip_explicit {
            ExplicitPreference::SkipExplicit
        } else if self.skip_clean {
            ExplicitPreference::SkipClean
        } else {
            ExplicitPreference::KeepAll
        }
    }
}

#[derive(Args, Debug, Clone)]
pub struct FixTagsArgs {
    /// Artist library folder to scan and repair
    #[arg(value_name = "FOLDER")]
    pub folder: PathBuf,

    /// Override artist name (defaults to folder name)
    #[arg(long, value_name = "NAME")]
    pub artist: Option<String>,

    /// Preview changes without modifying audio files
    #[arg(long)]
    pub dry_run: bool,

    /// Only use local caches and safe offline rules
    #[arg(long)]
    pub offline: bool,

    /// Do not refresh the YouTube Music index
    #[arg(long)]
    pub no_refresh_index: bool,

    /// Strict credit matching mode
    #[arg(long)]
    pub strict: bool,

    /// Always query YouTube Music regardless of cost guard
    #[arg(long)]
    pub force_ytm: bool,

    /// Worker concurrency for scanning/retagging
    #[arg(long, value_name = "N")]
    pub workers: Option<usize>,

    /// Print JSON result to stdout
    #[arg(long)]
    pub json: bool,
}

pub struct CatalogDownloadDefaults {
    pub format: String,
    pub bitrate: String,
    pub sample_rate: Option<String>,
    pub video_quality: Option<String>,
    pub embed_id3_tags: bool,
    pub concurrency: usize,
    pub log_file: Option<PathBuf>,
}

pub(super) enum RunMode {
    Foreground,
    Detached,
}

pub(super) fn choose_run_mode() -> AppResult<RunMode> {
    loop {
        eprint!("\nRun mode: [F]oreground (default), [D]etached, [q] cancel: ");
        io::stderr().flush().map_err(AppError::from)?;
        let mut line = String::new();
        let bytes = io::stdin().read_line(&mut line).map_err(AppError::from)?;
        if bytes == 0 {
            return Err(AppError::Cancelled);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "f" | "fg" | "foreground" | "run" => return Ok(RunMode::Foreground),
            "d" | "bg" | "detach" | "detached" | "background" => return Ok(RunMode::Detached),
            "q" | "quit" | "cancel" => return Err(AppError::Cancelled),
            _ => {
                eprintln!("Please enter F, D, or q.");
            }
        }
    }
}
