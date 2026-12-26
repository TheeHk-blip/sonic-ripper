use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use sonic_core::host::HostRef;
use sonic_core::{spotify, AppError, AppResult};

use crate::commands::{self, CatalogArgs, FixTagsArgs};
use crate::detach;
use crate::self_update;

#[derive(Subcommand, Debug)]
pub(crate) enum CliCommand {
    /// Discover and download an artist's catalog
    Catalog(CatalogArgs),
    /// Scan and repair artist tags in an existing library folder
    FixTags(FixTagsArgs),
    /// Rewrite tags on an existing audio file without downloading
    Retag {
        /// Audio file path
        file: PathBuf,
        /// Tag to write (KEY=VALUE, repeatable)
        #[arg(long = "tag", value_name = "KEY=VALUE")]
        tags: Vec<String>,
    },
    /// Check for updates or update sonic-cli in place
    SelfUpdate(self_update::SelfUpdateArgs),
}

#[derive(Parser, Debug)]
#[command(
    name = "sonic-cli",
    version,
    about = "Download audio/video from Spotify or YouTube with Sonic Ripper's engine",
    after_help = "\
Catalog Command (sonic-cli catalog [OPTIONS] [ARTIST]):
  [ARTIST]                  Artist name or YouTube Music channel URL/ID
  --artists <LIST>          One or more artists: --artists['a', 'b']
  --ytm-channel <URL_OR_ID> Explicit YouTube Music channel URL or UC... browse ID
  --artist-folder <DIR>     Destination folder for this artist's library
  --status-only             Only discover and print the catalog without downloading
  --select                  Interactively select albums and singles to download
  --albums <LIST>           Albums to download: --albums['a', 'b'], indexes/ranges, or nested
                            --albums[[1,2],[4,5]] when --artists is included
  --singles <LIST>          Singles to download: indexes/ranges, keys, titles, all/none/recommended
  --songs <TITLES>          Download only these song titles and skip the album catalog:
                            --songs['a', 'b'] or nested --songs[['a'],['b','c']] with --artists
  --include-dubs            Include dubs/reissues/live/remix variants by default
  --skip-explicit           Skip explicit duplicates when a clean/radio-edit exists
  --skip-clean              Skip clean/radio-edit duplicates when an explicit version exists
  --refresh-index           Force rebuild of the cached YouTube Music index
  --index-age-days <DAYS>   Cached index max age in days
  --no-auto-fix-year        Disable automatic album folder year fixing
  --json                    Print JSON result to stdout (suitable for scripting)

Examples:
  sonic-cli --url \"https://open.spotify.com/album/...\" --output-dir ~/Music
  sonic-cli catalog \"Sade\" --status-only
  sonic-cli catalog \"Sade\" --select --output-dir ~/Music
  sonic-cli catalog \"Sade\" --albums['Diamond Life', 'Love Deluxe']
  sonic-cli catalog \"Sade\" --albums 1,3-5 --singles none
  sonic-cli catalog --artists['cleo sol', 'sade'] --albums[[1,2],[4,5]]
  sonic-cli catalog \"Sade\" --songs['Smooth Operator', 'Your Love Is King']
  sonic-cli catalog \"Sade\" --include-dubs --json
  sonic-cli catalog \"Sade\" --detach --bandwidth 500k
  sonic-cli fix-tags ~/Music/Sade --dry-run
  sonic-cli self-update
  sonic-cli self-update --check
  sonic-cli --cancel sade
  sonic-cli --cancel all

Environment Variables:
  SONIC_NO_CACHE=1               Bypass in-memory and on-disk video info caches
  SONIC_INFO_CACHE_DIR=<DIR>     Override the video info cache directory
  SONIC_INNERTUBE_PARITY=1       Run InnerTube vs. yt-dlp parity check and log diffs
  SONIC_DISABLE_INNERTUBE=1      Disable direct InnerTube lookups (use yt-dlp only)
  SONIC_BINARIES_DIR=<DIR>       Directory containing sonic-yt-dlp / sonic-ffmpeg / sonic-deno
  SONIC_NO_UPDATE_CHECK=1        Disable the automatic 24h CLI update check (or NO_UPDATE_NOTIFIER=1)
  SONIC_REPO=<OWNER/REPO>        Override the GitHub repo used for updates

  SONIC_NO_CACHE=1 sonic-cli --url \"https://www.youtube.com/watch?v=...\" --output-dir ~/Music
  SONIC_INFO_CACHE_DIR=/tmp/sonic-cache sonic-cli catalog \"Sade\" --status-only
  SONIC_INNERTUBE_PARITY=1 sonic-cli catalog \"Sade\" --status-only -v

Global flags (--bandwidth, --detach, --cancel, --log-file, --no-cache, --verbose,
--spotify-client-token, --spotify-playlist-hash, --spotify-album-hash) work
before or after subcommands. Run 'sonic-cli <COMMAND> --help' for details."
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    pub(crate) command: Option<CliCommand>,

    /// Spotify or YouTube URL (plain text search queries are not supported)
    #[arg(short, long, value_name = "URL")]
    pub(crate) url: Option<String>,

    /// Extra metadata tag to embed; repeat for multiple tags (KEY=VALUE)
    #[arg(long = "tag", value_name = "KEY=VALUE")]
    pub(crate) tags: Vec<String>,

    /// Per-track metadata override: VIDEO_ID=KEY=VALUE (repeatable)
    #[arg(long = "track-tag", value_name = "VIDEO_ID=KEY=VALUE", hide = true)]
    pub(crate) track_tags: Vec<String>,

    /// Performer credit that must survive YTM writer/producer filtering.
    #[arg(long = "performer-hint", value_name = "NAME", hide = true)]
    pub(crate) performer_hints: Vec<String>,

    /// Credited YTM artist candidate (kept unless contradicted by description roles).
    #[arg(long = "ytm-credit", value_name = "NAME", hide = true)]
    pub(crate) ytm_credits: Vec<String>,

    /// Exact video id already owned by an earlier release; never download it.
    #[arg(long = "exclude-track", value_name = "VIDEO_ID", hide = true)]
    pub(crate) exclude_tracks: Vec<String>,

    /// Rewrite tags on an existing file without downloading (use with --tag)
    #[arg(long = "tag-file", value_name = "FILE", hide = true)]
    pub(crate) tag_file: Option<PathBuf>,

    /// Pre-resolved JSON Track array from the YTM index (skips analyze/enrich)
    #[arg(long = "tracks-file", value_name = "FILE", hide = true)]
    pub(crate) tracks_file: Option<PathBuf>,

    /// Clean raw YTM performer credits lazily while downloading
    #[arg(long = "clean-credits", hide = true)]
    pub(crate) clean_credits: bool,

    /// Skip per-track yt-dlp full video info enrichment when falling back to --url
    #[arg(long = "no-enrich", hide = true)]
    pub(crate) no_enrich: bool,

    /// Output format: flac, mp3, m4a, wav, opus, mp4, webm, mkv
    #[arg(short, long, default_value = "flac", value_name = "FORMAT")]
    pub(crate) format: String,

    /// Bitrate for lossy formats (128k/192k/256k/320k/lossless)
    #[arg(long, default_value = "lossless", value_name = "BITRATE")]
    pub(crate) bitrate: String,

    /// Lossless sample rate, e.g. 44100 or 48000
    #[arg(long, value_name = "HZ")]
    pub(crate) sample_rate: Option<String>,

    /// Video resolution cap when format is mp4 (360p..2160p/best)
    #[arg(long, value_name = "QUALITY")]
    pub(crate) video_quality: Option<String>,

    /// Netscape-format cookies.txt file (for YouTube bot checks)
    #[arg(long, value_name = "PATH", conflicts_with = "cookies_from_browser")]
    pub(crate) cookies: Option<PathBuf>,

    /// Use cookies from a browser profile, e.g. chrome, firefox, brave
    #[arg(long, value_name = "BROWSER")]
    pub(crate) cookies_from_browser: Option<String>,

    /// Directory to save files into (required unless already configured)
    #[arg(short, long, value_name = "DIR")]
    pub(crate) output_dir: Option<PathBuf>,

    /// folder = one directory per playlist/album; zip = single .zip archive
    #[arg(long, default_value = "folder", value_parser = ["folder", "zip"])]
    pub(crate) mode: String,

    /// File naming pattern
    #[arg(long, default_value = "number_artist_title", value_parser = [
        "number_artist_title", "number_title", "artist_title", "title_artist", "title"
    ])]
    pub(crate) naming: String,

    /// Album folder naming pattern
    #[arg(long, default_value = "album_artist", value_parser = [
        "album_artist", "year_album", "album"
    ])]
    pub(crate) folder_pattern: String,

    /// Treat the source as an album (uses folder naming + album metadata)
    #[arg(long)]
    pub(crate) is_album: bool,

    /// Override the playlist/album name used for the containing folder or ZIP
    #[arg(long, value_name = "NAME")]
    pub(crate) playlist_name: Option<String>,

    /// Concurrent downloads (1-16)
    #[arg(long, default_value_t = 6)]
    pub(crate) concurrency: usize,

    /// Continue when individual tracks fail
    #[arg(long)]
    pub(crate) skip_missing: bool,

    /// Do not embed ID3 tags and cover art
    #[arg(long)]
    pub(crate) no_id3: bool,

    /// Bypass in-memory and on-disk video info caches for this run
    #[arg(long, global = true)]
    pub(crate) no_cache: bool,

    /// yt-dlp client chain, e.g. "web_music;default;tv"
    #[arg(long, value_name = "CLIENTS")]
    pub(crate) ytdlp_clients: Option<String>,

    /// Spotify Pathfinder client-token (saved for future runs; empty string clears it)
    #[arg(long, value_name = "TOKEN", global = true)]
    pub(crate) spotify_client_token: Option<String>,

    /// Spotify Pathfinder fetchPlaylist sha256Hash override (saved for future runs)
    #[arg(long, value_name = "HASH", global = true)]
    pub(crate) spotify_playlist_hash: Option<String>,

    /// Spotify Pathfinder getAlbum sha256Hash override (saved for future runs)
    #[arg(long, value_name = "HASH", global = true)]
    pub(crate) spotify_album_hash: Option<String>,

    /// Directory for the CLI's own settings.json (default: OS app data dir)
    #[arg(long, value_name = "DIR")]
    pub(crate) config_dir: Option<PathBuf>,

    /// Use the CLI flags as settings for this process only
    #[arg(long, hide = true)]
    pub(crate) in_memory_settings: bool,

    /// Directory containing sonic-yt-dlp / sonic-ffmpeg / sonic-deno
    #[arg(long, value_name = "DIR")]
    pub(crate) binaries_dir: Option<PathBuf>,

    /// Show every engine log line (match scoring, yt-dlp/ffmpeg output) above the bars
    #[arg(short, long, global = true)]
    pub(crate) verbose: bool,

    /// Total download bandwidth cap, e.g. 500k, 2m, 1024 (bare numbers = KB/s; 0 = unlimited)
    #[arg(long, alias = "limit-rate", value_name = "RATE", global = true)]
    pub(crate) bandwidth: Option<String>,

    /// Run in the background (detached session), writing output to a log file
    #[arg(long, global = true)]
    pub(crate) detach: bool,

    /// Stop a running detached session by name/slug, PID, or 'all'
    #[arg(long, value_name = "NAME_OR_PID", global = true)]
    pub(crate) cancel: Option<String>,

    /// Override the log file path used with --detach
    #[arg(long, value_name = "PATH", global = true)]
    pub(crate) log_file: Option<PathBuf>,

    /// Internal: slug for a detached worker claiming its pidfile
    #[arg(long, value_name = "SLUG", hide = true, global = true)]
    pub(crate) detached_run: Option<String>,

    /// Internal: run identifier for a detached worker pidfile
    #[arg(long, value_name = "ID", hide = true, global = true)]
    pub(crate) run_id: Option<String>,
}

pub(crate) fn is_supported_url(raw: &str) -> bool {
    let s = raw.trim();
    if spotify::looks_like_spotify_link(s) {
        return true;
    }
    let rest = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"));
    matches!(rest, Some(r) if !r.is_empty() && !r.contains(char::is_whitespace))
}

pub(crate) fn config_error(err: AppError) -> ExitCode {
    eprintln!("error: {err}");
    ExitCode::from(1)
}

pub(crate) async fn apply_settings(
    cli: &Cli,
    host: &HostRef,
    require_folder: bool,
) -> AppResult<()> {
    let cookies = match &cli.cookies {
        Some(path) => Some(
            tokio::fs::read_to_string(path)
                .await
                .map_err(|e| AppError::Other(format!("Could not read cookies file: {e}")))?,
        ),
        None => None,
    };

    let speed_limit_kbps = match &cli.bandwidth {
        Some(raw) => Some(detach::parse_bandwidth_kbps(raw)?),
        None => None,
    };

    if cli.in_memory_settings {
        let folder = if let Some(dir) = &cli.output_dir {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| AppError::Other(format!("Invalid output directory: {e}")))?;
            Some(
                tokio::fs::canonicalize(dir)
                    .await
                    .map_err(|e| AppError::Other(format!("Invalid output directory: {e}")))?,
            )
        } else if require_folder {
            Some(sonic_core::settings::require_download_folder(host).await?)
        } else {
            None
        };
        let clients = match &cli.ytdlp_clients {
            Some(raw) => {
                sonic_core::settings::normalize_ytdlp_clients(raw).map_err(AppError::Other)?
            }
            None => None,
        };
        let settings = sonic_core::settings::AppSettings {
            download_folder: folder.map(|p| p.to_string_lossy().into_owned()),
            youtube_cookies: cookies.clone(),
            cookies_from_browser: cli.cookies_from_browser.clone(),
            download_concurrency: Some(cli.concurrency.clamp(
                sonic_core::settings::MIN_BATCH_CONCURRENCY,
                sonic_core::settings::MAX_BATCH_CONCURRENCY,
            )),
            ytdlp_clients: clients,
            speed_limit_kbps: speed_limit_kbps.flatten(),
            ..Default::default()
        };
        sonic_core::settings::use_in_memory_settings(settings);
        sonic_core::settings::sync_persisted_youtube_cookies(host).await;
        return Ok(());
    }

    sonic_core::settings::set_download_concurrency(host.clone(), Some(cli.concurrency)).await?;

    if let Some(dir) = &cli.output_dir {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| AppError::Other(format!("Invalid output directory: {e}")))?;
        let dir = tokio::fs::canonicalize(dir)
            .await
            .map_err(|e| AppError::Other(format!("Invalid output directory: {e}")))?;
        sonic_core::settings::set_download_folder(host.clone(), dir.to_string_lossy().into_owned())
            .await?;
    } else if require_folder {
        sonic_core::settings::require_download_folder(host).await?;
    }

    if cookies.is_some() {
        sonic_core::settings::set_youtube_cookies(host.clone(), cookies).await?;
    }
    if let Some(browser) = &cli.cookies_from_browser {
        sonic_core::settings::set_cookies_from_browser(host.clone(), Some(browser.clone())).await?;
    }
    if let Some(clients) = &cli.ytdlp_clients {
        sonic_core::settings::set_ytdlp_clients(host.clone(), Some(clients.clone())).await?;
    }
    if let Some(limit) = speed_limit_kbps {
        sonic_core::settings::set_speed_limit_kbps(host.clone(), limit).await?;
    } else if let Ok(settings) = sonic_core::settings::load_settings(host).await {
        sonic_core::network::set_speed_limit_kbps(settings.speed_limit_kbps);
    }

    if cli.no_cache {
        sonic_core::youtube::set_info_cache_disabled(true);
        sonic_core::logger::info("[Cache] --no-cache enabled: bypassing video info cache");
    }

    Ok(())
}

pub(crate) fn split_once(value: &str, label: &str) -> AppResult<(String, String)> {
    let (left, right) = value
        .split_once('=')
        .ok_or_else(|| AppError::Other(format!("{label} must be KEY=VALUE, got {value:?}")))?;
    let left = left.trim();
    if left.is_empty() {
        return Err(AppError::Other(format!("{label} has an empty key")));
    }
    Ok((left.to_string(), right.to_string()))
}

pub(crate) fn parse_tags(raw: &[String]) -> AppResult<Vec<(String, String)>> {
    raw.iter().map(|v| split_once(v, "--tag")).collect()
}

pub(crate) fn parse_track_tags(
    raw: &[String],
) -> AppResult<HashMap<String, Vec<(String, String)>>> {
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for value in raw {
        let (id, pair) = split_once(value, "--track-tag")?;
        let (key, val) = split_once(&pair, "--track-tag")?;
        out.entry(id).or_default().push((key, val));
    }
    Ok(out)
}

pub(crate) fn derive_session_slug(cli: &Cli) -> String {
    if let Some(ref cmd) = cli.command {
        return match cmd {
            CliCommand::Catalog(args) => {
                let first_from_list = commands::parse_artist_list(args)
                    .ok()
                    .and_then(|list| list.into_iter().next());
                let raw = args
                    .artist
                    .as_deref()
                    .or(first_from_list.as_deref())
                    .or(args.ytm_channel.as_deref())
                    .unwrap_or("catalog");
                detach::slugify(raw)
            }
            CliCommand::FixTags(args) => {
                let name = args
                    .artist
                    .as_deref()
                    .or_else(|| args.folder.file_name().and_then(|n| n.to_str()))
                    .unwrap_or("library");
                detach::slugify(&format!("fix-tags-{name}"))
            }
            CliCommand::Retag { file, .. } => {
                let name = file.file_stem().and_then(|n| n.to_str()).unwrap_or("file");
                detach::slugify(&format!("retag-{name}"))
            }
            CliCommand::SelfUpdate(_) => "self-update".to_string(),
        };
    }

    let raw = cli
        .playlist_name
        .as_deref()
        .or_else(|| {
            cli.tracks_file
                .as_ref()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
        })
        .or(cli.url.as_deref())
        .unwrap_or("download");
    detach::slugify(raw)
}
