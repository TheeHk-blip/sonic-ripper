mod cli;
mod commands;
mod detach;
mod host;
mod progress;
mod self_update;

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{CommandFactory, Parser};
use sonic_core::host::HostRef;
use sonic_core::models::ScrapedResult;
use sonic_core::{
    analyze_with_hints_exclusions_and_credits, compute_collection_display_name, download_batch,
    download_batch_stream, download_track, resolve_scraped_playlist_stream, settings, spotify,
    youtube, AnalyzeResult, AppError, AppResult, DownloadBatchArgs, DownloadTrackArgs, Track,
};
use tokio::sync::mpsc;

use cli::{
    apply_settings, config_error, derive_session_slug, is_supported_url, parse_tags,
    parse_track_tags, Cli, CliCommand,
};
use commands::CatalogDownloadDefaults;
use host::{resolve_data_dir, spawn_signal_watcher, CliHost};
use progress::Progress;

async fn run(mut cli: Cli) -> AppResult<Option<PathBuf>> {
    let data_dir = resolve_data_dir(&cli);

    if matches!(cli.command, Some(CliCommand::SelfUpdate(_))) {
        if let Some(CliCommand::SelfUpdate(args)) = cli.command.take() {
            self_update::run_self_update(&data_dir, args).await?;
        }
        return Ok(None);
    }

    if cli.detached_run.is_none() && cli.tracks_file.is_none() && cli.tag_file.is_none() {
        self_update::maybe_notify_update(&data_dir).await;
    }

    if let Some(ref target) = cli.cancel {
        let messages = detach::cancel_detached(&data_dir, target)?;
        for msg in messages {
            println!("{msg}");
        }
        return Ok(None);
    }

    if let Some(ref url) = cli.url {
        if !is_supported_url(url) {
            return Err(AppError::Other(format!(
                "--url must be a Spotify or YouTube URL (got {url:?}). Plain text search queries are not supported; use `sonic-cli catalog \"<artist>\" --songs[...]` instead."
            )));
        }
    }

    if cli.detach && cli.detached_run.is_none() {
        if let Some(ref raw) = cli.bandwidth {
            let _ = detach::parse_bandwidth_kbps(raw)?;
        }
        if matches!(&cli.command, Some(CliCommand::Catalog(args)) if args.select) {
            return Err(AppError::Other(
                "--select cannot be used with --detach (use --albums/--singles instead)"
                    .to_string(),
            ));
        }
        if cli.command.is_none()
            && cli.url.is_none()
            && cli.tracks_file.is_none()
            && cli.tag_file.is_none()
        {
            return Err(AppError::Other(
                "Nothing to detach: provide --url, --tracks-file, or a subcommand".to_string(),
            ));
        }
        let slug = derive_session_slug(&cli);
        let spawned = detach::spawn_detached(&data_dir, &slug, cli.log_file.as_deref())?;
        println!(
            "Detached session started: {} (pid {})",
            spawned.slug, spawned.pid
        );
        println!("Log: {}", spawned.log_file.display());
        println!("Cancel: sonic-cli --cancel {}", spawned.slug);
        return Ok(None);
    }

    let _pid_guard = if let Some(ref slug) = cli.detached_run {
        Some(detach::claim_detached_worker(
            &data_dir,
            slug,
            cli.run_id.clone(),
            cli.log_file.as_deref(),
        )?)
    } else {
        None
    };

    let progress = Arc::new(Progress::new(cli.verbose));
    let host: HostRef = Arc::new(CliHost::new(&cli, progress.clone()));
    if cli.detached_run.is_some() {
        spawn_signal_watcher(
            host.registry(),
            progress.clone(),
            data_dir.clone(),
            cli.detached_run.clone(),
            cli.run_id.clone(),
        );
    }
    sonic_core::logger::init(host.clone());
    sonic_core::network::start_monitor(host.clone());
    sonic_core::logger::info(format!("SonicRipper CLI {}", host.app_version()));

    let mut updated_spotify = false;
    if let Some(token) = cli.spotify_client_token.clone() {
        let cleared = token.trim().is_empty();
        tokio::task::spawn_blocking(move || sonic_core::spotify::set_spotify_client_token(token))
            .await
            .map_err(|e| AppError::Other(format!("Failed to save Spotify client token: {e}")))?;
        if cleared {
            eprintln!("Cleared Spotify client token.");
        } else {
            eprintln!("Saved Spotify client token.");
        }
        updated_spotify = true;
    }
    if let Some(hash) = cli.spotify_playlist_hash.clone() {
        let cleared = hash.trim().is_empty();
        tokio::task::spawn_blocking(move || sonic_core::spotify::set_pathfinder_hash(hash))
            .await
            .map_err(|e| AppError::Other(format!("Failed to save Spotify playlist hash: {e}")))?;
        if cleared {
            eprintln!("Cleared Spotify playlist hash override.");
        } else {
            eprintln!("Saved Spotify playlist hash override.");
        }
        updated_spotify = true;
    }
    if let Some(hash) = cli.spotify_album_hash.clone() {
        let cleared = hash.trim().is_empty();
        tokio::task::spawn_blocking(move || sonic_core::spotify::set_get_album_hash(hash))
            .await
            .map_err(|e| AppError::Other(format!("Failed to save Spotify album hash: {e}")))?;
        if cleared {
            eprintln!("Cleared Spotify album hash override.");
        } else {
            eprintln!("Saved Spotify album hash override.");
        }
        updated_spotify = true;
    }

    let extra_tags = parse_tags(&cli.tags)?;
    let track_tags = parse_track_tags(&cli.track_tags)?;

    if let Some(command) = cli.command.take() {
        match command {
            CliCommand::Retag { file, tags } => {
                let parsed = parse_tags(&tags)?;
                sonic_core::download::retag_file(host, file.clone(), parsed).await?;
                return Ok(Some(file));
            }
            CliCommand::FixTags(args) => {
                apply_settings(&cli, &host, false).await?;
                let res = commands::run_fix_tags(host, args).await;
                progress.finish();
                res?;
                return Ok(None);
            }
            CliCommand::Catalog(args) => {
                apply_settings(&cli, &host, true).await?;
                let defaults = CatalogDownloadDefaults {
                    format: cli.format.clone(),
                    bitrate: cli.bitrate.clone(),
                    sample_rate: cli.sample_rate.clone(),
                    video_quality: cli.video_quality.clone(),
                    embed_id3_tags: !cli.no_id3,
                    concurrency: cli.concurrency,
                    log_file: cli.log_file.clone(),
                };
                let res = commands::run_catalog(host, args, defaults).await;
                progress.finish();
                res?;
                return Ok(None);
            }
            CliCommand::SelfUpdate(args) => {
                self_update::run_self_update(&data_dir, args).await?;
                return Ok(None);
            }
        }
    }

    if let Some(path) = &cli.tag_file {
        sonic_core::download::retag_file(host, path.clone(), extra_tags).await?;
        return Ok(Some(path.clone()));
    }

    if cli.url.is_none() && cli.tracks_file.is_none() && cli.tag_file.is_none() {
        if updated_spotify {
            return Ok(None);
        }
        let _ = Cli::command().print_help();
        println!();
        return Ok(None);
    }

    apply_settings(&cli, &host, true).await?;

    let analysis = if let Some(ref tracks_path) = cli.tracks_file {
        let raw = tokio::fs::read_to_string(tracks_path)
            .await
            .map_err(|e| AppError::Other(format!("Failed to read --tracks-file: {e}")))?;
        let mut tracks: Vec<Track> = serde_json::from_str(&raw)
            .map_err(|e| AppError::Other(format!("Invalid --tracks-file JSON: {e}")))?;
        if !cli.exclude_tracks.is_empty() {
            let excluded: std::collections::HashSet<&str> =
                cli.exclude_tracks.iter().map(String::as_str).collect();
            tracks.retain(|t| !excluded.contains(t.id.as_str()));
            let total = tracks.len() as u32;
            for (idx, t) in tracks.iter_mut().enumerate() {
                t.track_number = (idx as u32) + 1;
                t.total_tracks = total;
            }
        }
        if tracks.is_empty() {
            progress.finish();
            return Err(AppError::Other("No tracks in --tracks-file".to_string()));
        }
        if tracks.len() == 1 && !cli.is_album {
            AnalyzeResult::Track {
                track: tracks.remove(0),
            }
        } else {
            let playlist_name = cli
                .playlist_name
                .clone()
                .or_else(|| {
                    tracks
                        .first()
                        .map(|t| t.album.clone())
                        .filter(|a| !a.is_empty())
                })
                .unwrap_or_else(|| "Playlist".to_string());
            AnalyzeResult::Playlist {
                playlist_name,
                is_album: cli.is_album,
                tracks,
            }
        }
    } else {
        let url = cli
            .url
            .clone()
            .ok_or_else(|| AppError::Other("--url or --tracks-file is required".to_string()))?;
        if cli.no_enrich && youtube::looks_like_youtube_playlist(&url) {
            let (playlist_name, is_album, tracks) =
                youtube::resolve_youtube_playlist_flat(&host, &url, &cli.exclude_tracks).await;
            if tracks.is_empty() {
                progress.finish();
                return Err(AppError::TrackNotFound {
                    title: url,
                    artist: String::new(),
                });
            }
            AnalyzeResult::Playlist {
                playlist_name,
                is_album,
                tracks,
            }
        } else if spotify::looks_like_spotify_link(&url) {
            settings::sync_persisted_youtube_cookies(&host).await;
            let scraped = match spotify::scrape_spotify(&url).await {
                Ok(Some(res)) => res,
                Ok(None) => {
                    progress.finish();
                    return Err(AppError::SpotifyParseFailed(format!(
                        "No result for URL: {url}"
                    )));
                }
                Err(e) => {
                    progress.finish();
                    return Err(e);
                }
            };
            match scraped {
                ScrapedResult::Track(t) => {
                    let track =
                        youtube::enrich_track(&host, &t, "spotify-0".to_string(), 1, 1).await;
                    AnalyzeResult::Track { track }
                }
                ScrapedResult::Playlist {
                    playlist_name,
                    is_album,
                    tracks,
                } => {
                    let save_in_folder = cli.mode == "folder";
                    let embed_id3_tags = !cli.no_id3;
                    let skip_metadata_lookup = cli.tracks_file.is_some() || cli.no_enrich;
                    let effective_playlist_name =
                        cli.playlist_name.clone().unwrap_or(playlist_name);
                    let effective_is_album = cli.is_album || is_album;
                    let album_title = tracks
                        .iter()
                        .find_map(|t| t.album.as_deref().map(str::trim).filter(|s| !s.is_empty()));
                    let album_artist = tracks
                        .iter()
                        .find_map(|t| {
                            t.album_artist
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                        .or_else(|| {
                            tracks
                                .iter()
                                .map(|t| t.artist.trim())
                                .find(|s| !s.is_empty())
                        });
                    let year = tracks.iter().find_map(|t| {
                        t.release_year
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                    });
                    let collection_display_name = compute_collection_display_name(
                        &effective_playlist_name,
                        effective_is_album,
                        &cli.folder_pattern,
                        album_title,
                        album_artist,
                        year,
                    );
                    let total = tracks.len();
                    let channel_cap = cli.concurrency.max(1) * 2;
                    let (tx, rx) = mpsc::channel(channel_cap);
                    progress.begin_streaming_downloads(total as u64);
                    let resolver =
                        tokio::spawn(resolve_scraped_playlist_stream(host.clone(), tracks, tx));
                    let opts = DownloadBatchArgs {
                        format: cli.format.clone(),
                        bitrate: cli.bitrate.clone(),
                        playlist_name: effective_playlist_name,
                        sample_rate: cli.sample_rate.clone(),
                        video_quality: cli.video_quality.clone(),
                        ytdlp_clients: None,
                        save_in_folder: Some(save_in_folder),
                        skip_missing_tracks: cli.skip_missing,
                        naming_pattern: cli.naming.clone(),
                        embed_id3_tags,
                        folder_naming_pattern: cli.folder_pattern.clone(),
                        is_album: effective_is_album,
                        concurrency: Some(cli.concurrency),
                        extra_tags,
                        track_tags,
                        clean_credits: cli.clean_credits,
                        performer_hints: cli.performer_hints.clone(),
                        skip_metadata_lookup,
                    };
                    let path =
                        download_batch_stream(host, rx, total, collection_display_name, opts).await;
                    let _ = resolver.await;
                    progress.finish();
                    return Ok(Some(PathBuf::from(path?)));
                }
            }
        } else {
            match analyze_with_hints_exclusions_and_credits(
                host.clone(),
                url,
                &cli.performer_hints,
                &cli.exclude_tracks,
                &cli.ytm_credits,
            )
            .await
            {
                Ok(res) => res,
                Err(e) => {
                    progress.finish();
                    return Err(e);
                }
            }
        }
    };
    let save_in_folder = cli.mode == "folder";
    let embed_id3_tags = !cli.no_id3;
    let skip_metadata_lookup = cli.tracks_file.is_some() || cli.no_enrich;

    match analysis {
        AnalyzeResult::Track { track } => {
            progress.begin_downloads(std::slice::from_ref(&track));
            let opts = DownloadTrackArgs {
                format: cli.format.clone(),
                bitrate: cli.bitrate.clone(),
                sample_rate: cli.sample_rate.clone(),
                video_quality: cli.video_quality.clone(),
                ytdlp_clients: None,
                naming_pattern: cli.naming.clone(),
                embed_id3_tags,
                album_folder: cli.playlist_name.clone(),
                folder_naming_pattern: Some(cli.folder_pattern.clone()),
                is_album: cli.is_album,
                album_name: cli.playlist_name.clone(),
                extra_tags,
                track_tags,
                output_dir_override: None,
                worker_share: None,
                clean_credits: cli.clean_credits,
                performer_hints: cli.performer_hints.clone(),
                skip_metadata_lookup,
            };
            let path = download_track(host, track, opts).await;
            progress.finish();
            Ok(Some(PathBuf::from(path?)))
        }
        AnalyzeResult::Playlist {
            playlist_name,
            is_album,
            tracks,
        } => {
            progress.begin_downloads(&tracks);
            let opts = DownloadBatchArgs {
                format: cli.format.clone(),
                bitrate: cli.bitrate.clone(),
                playlist_name: cli.playlist_name.clone().unwrap_or(playlist_name),
                sample_rate: cli.sample_rate.clone(),
                video_quality: cli.video_quality.clone(),
                ytdlp_clients: None,
                save_in_folder: Some(save_in_folder),
                skip_missing_tracks: cli.skip_missing,
                naming_pattern: cli.naming.clone(),
                embed_id3_tags,
                folder_naming_pattern: cli.folder_pattern.clone(),
                is_album: cli.is_album || is_album,
                concurrency: Some(cli.concurrency),
                extra_tags,
                track_tags,
                clean_credits: cli.clean_credits,
                performer_hints: cli.performer_hints.clone(),
                skip_metadata_lookup,
            };
            let path = download_batch(host, tracks, opts).await;
            progress.finish();
            Ok(Some(PathBuf::from(path?)))
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    self_update::cleanup_old_binary();
    let argv = match commands::normalize_catalog_argv(env::args().collect()) {
        Ok(args) => args,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let cli = Cli::parse_from(argv);
    match run(cli).await {
        Ok(Some(path)) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(err) => config_error(err),
    }
}
