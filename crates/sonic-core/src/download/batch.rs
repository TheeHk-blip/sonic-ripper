use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tokio::sync::Semaphore;

use crate::error::{AppError, AppResult};
use crate::host::{emit, HostRef};
use crate::logger;
use crate::models::Track;
use crate::settings;

use super::cover::SharedCoverCache;
use super::naming::{
    compute_collection_display_name, default_folder_naming_pattern, sanitize_path_component,
    OutputNames,
};
use super::{run_pipeline, DownloadOptions, TrackDonePayload};

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DownloadTrackArgs {
    pub format: String,
    pub bitrate: String,
    pub sample_rate: Option<String>,
    pub video_quality: Option<String>,
    #[serde(default)]
    pub ytdlp_clients: Option<String>,
    pub naming_pattern: String,
    pub embed_id3_tags: bool,
    #[serde(default)]
    pub album_folder: Option<String>,
    #[serde(default)]
    pub folder_naming_pattern: Option<String>,
    #[serde(default)]
    pub is_album: bool,
    #[serde(default)]
    pub album_name: Option<String>,
    #[serde(default)]
    pub extra_tags: Vec<(String, String)>,
    #[serde(default)]
    pub track_tags: HashMap<String, Vec<(String, String)>>,
    #[serde(default)]
    pub output_dir_override: Option<PathBuf>,
    #[serde(default)]
    pub worker_share: Option<usize>,
    #[serde(default)]
    pub clean_credits: bool,
    #[serde(default)]
    pub performer_hints: Vec<String>,
    #[serde(default)]
    pub skip_metadata_lookup: bool,
}

impl DownloadTrackArgs {
    pub(super) fn into_download_options(self) -> DownloadOptions {
        DownloadOptions {
            format: self.format,
            bitrate: self.bitrate,
            sample_rate: self.sample_rate,
            video_quality: self.video_quality,
            ytdlp_clients: self.ytdlp_clients,
            youtube_cookies: None,
            cookies_from_browser: None,
            naming_pattern: self.naming_pattern,
            embed_id3_tags: self.embed_id3_tags,
            worker_share: self.worker_share.unwrap_or(1).max(1),
            extra_tags: self.extra_tags,
            track_tags: self.track_tags,
            clean_credits: self.clean_credits,
            performer_hints: self.performer_hints,
            skip_metadata_lookup: self.skip_metadata_lookup,
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadBatchArgs {
    pub format: String,
    pub bitrate: String,
    pub playlist_name: String,
    pub sample_rate: Option<String>,
    pub video_quality: Option<String>,
    #[serde(default)]
    pub ytdlp_clients: Option<String>,
    #[serde(default)]
    pub save_in_folder: Option<bool>,
    #[serde(default)]
    pub skip_missing_tracks: bool,
    pub naming_pattern: String,
    pub embed_id3_tags: bool,
    #[serde(default = "default_folder_naming_pattern")]
    pub folder_naming_pattern: String,
    #[serde(default)]
    pub is_album: bool,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub extra_tags: Vec<(String, String)>,
    #[serde(default)]
    pub track_tags: HashMap<String, Vec<(String, String)>>,
    #[serde(default)]
    pub clean_credits: bool,
    #[serde(default)]
    pub performer_hints: Vec<String>,
    #[serde(default)]
    pub skip_metadata_lookup: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_batch_track_task(
    app: &HostRef,
    track: Track,
    dest: PathBuf,
    options: Arc<DownloadOptions>,
    names: Arc<OutputNames>,
    covers: Arc<SharedCoverCache>,
    semaphore: Arc<Semaphore>,
    registry: Arc<crate::cancel::DownloadRegistry>,
) -> (
    String,
    u64,
    tokio::task::JoinHandle<(Track, AppResult<PathBuf>)>,
) {
    // Registered up front, before the track even waits on a
    // concurrency permit, so cancel_batch/cancel_download can reach
    // a still-queued track — not just one that's already running.
    let (generation, token) = registry.begin_track(&track.id);
    let track_id = track.id.clone();
    let app_handle = app.clone();

    let handle = tokio::spawn(async move {
        let _permit = semaphore.acquire_owned().await.expect("semaphore closed");
        let registry = app_handle.registry();
        let result = if token.is_cancelled() {
            Err(AppError::Cancelled)
        } else {
            run_pipeline(
                &app_handle,
                &track,
                &dest,
                &options,
                &names,
                &registry,
                &token,
                covers,
            )
            .await
        };
        registry.end_track(&track.id, generation);
        let cancelled = matches!(&result, Err(AppError::Cancelled));
        let (error, code) = match &result {
            Err(e) if !cancelled => (Some(e.to_string()), e.code()),
            _ => (None, None),
        };
        emit(
            &app_handle,
            "track-done",
            TrackDonePayload {
                track_id: track.id.clone(),
                ok: result.is_ok(),
                cancelled,
                error,
                code,
            },
        );
        match &result {
            Ok(_) => logger::info(format!("✓ {} - {}", track.artist, track.title)),
            Err(e) if !matches!(e, AppError::Cancelled) => {
                logger::warn(format!("✗ {} - {}: {e}", track.artist, track.title))
            }
            _ => {}
        }
        (track, result)
    });

    (track_id, generation, handle)
}

pub(super) struct FinalizeBatchInput {
    output_entries: Vec<PathBuf>,
    failures: Vec<(Track, AppError)>,
    join_errors: usize,
    skip_missing_tracks: bool,
    save_in_folder: bool,
    batch_dir_path: PathBuf,
    base_folder: PathBuf,
    collection_name: String,
}

pub(super) async fn finalize_batch(input: FinalizeBatchInput) -> AppResult<String> {
    let FinalizeBatchInput {
        output_entries,
        failures,
        join_errors,
        skip_missing_tracks,
        save_in_folder,
        batch_dir_path,
        base_folder,
        collection_name,
    } = input;
    if failures
        .iter()
        .any(|(_, e)| matches!(e, AppError::Cancelled))
    {
        return Err(AppError::Cancelled);
    }
    if output_entries.is_empty() {
        let reason = failures
            .into_iter()
            .next()
            .map(|(_, e)| e.to_string())
            .unwrap_or_else(|| "All tracks failed to download.".to_string());
        return Err(AppError::Other(reason));
    }
    if !skip_missing_tracks && join_errors > 0 {
        return Err(AppError::Other(format!(
            "{join_errors} download task(s) crashed unexpectedly"
        )));
    }
    if !skip_missing_tracks && !failures.is_empty() {
        let (track, err) = failures.into_iter().next().unwrap();
        return Err(AppError::Other(format!(
            "Batch aborted on \"{}\" by \"{}\": {err}",
            track.title, track.artist
        )));
    }
    if !failures.is_empty() {
        logger::warn(format!("{} track(s) skipped due to errors", failures.len()));
    }
    logger::info(format!(
        "Download batch done: {} succeeded",
        output_entries.len()
    ));

    if save_in_folder {
        return Ok(batch_dir_path.to_string_lossy().to_string());
    }

    fs::create_dir_all(&base_folder).await?;
    let zip_path = base_folder.join(format!("{collection_name}.zip"));
    let zip_files = output_entries;
    let zip_target = zip_path.clone();
    let zip_result = tokio::task::spawn_blocking(move || write_zip(&zip_files, &zip_target))
        .await
        .map_err(|e| AppError::Other(format!("Zip task join error: {e}")))?;
    if let Err(e) = zip_result {
        let _ = fs::remove_file(&zip_path).await;
        return Err(e);
    }

    Ok(zip_path.to_string_lossy().to_string())
}

pub async fn download_batch(
    app: HostRef,
    tracks: Vec<Track>,
    args: DownloadBatchArgs,
) -> AppResult<String> {
    if tracks.is_empty() {
        return Err(AppError::Other("No tracks to download.".to_string()));
    }
    if !args.skip_missing_tracks {
        if let Some(missing) = tracks.iter().find(|t| t.preview_url.is_none()) {
            return Err(AppError::TrackNotFound {
                title: missing.title.clone(),
                artist: missing.artist.clone(),
            });
        }
    }
    logger::info(format!(
        "Download batch: {} track(s) — {}",
        tracks.len(),
        args.playlist_name
    ));
    let registry = app.registry();
    let base_folder = settings::require_download_folder(&app).await?;

    let album_title = tracks.iter().find_map(|t| {
        let a = t.album.trim();
        (!a.is_empty()).then_some(a)
    });
    let album_artist = tracks
        .iter()
        .find_map(|t| {
            let a = t.album_artist.as_deref().unwrap_or_default().trim();
            (!a.is_empty()).then_some(a)
        })
        .or_else(|| {
            tracks.iter().find_map(|t| {
                let a = t.artist.trim();
                (!a.is_empty()).then_some(a)
            })
        });
    let year = tracks.iter().find_map(|t| {
        let y = t.year.trim();
        (!y.is_empty()).then_some(y)
    });

    let collection_display_name = compute_collection_display_name(
        &args.playlist_name,
        args.is_album,
        &args.folder_naming_pattern,
        album_title,
        album_artist,
        year,
    );

    let collection_name = sanitize_path_component(&collection_display_name, "playlist");
    let save_in_folder = args.save_in_folder.unwrap_or(false);
    let saved = settings::load_settings(&app).await?;

    let concurrency = settings::resolve_batch_concurrency(&app, args.concurrency)
        .await
        .max(1);
    let downloadable_count = tracks
        .iter()
        .filter(|t| t.preview_url.is_some())
        .count()
        .max(1);
    let worker_share = concurrency.min(downloadable_count).max(1);
    logger::info(format!("Batch concurrency: {concurrency}"));
    let semaphore = Arc::new(Semaphore::new(concurrency));

    let options = Arc::new(DownloadOptions {
        format: args.format.clone(),
        bitrate: args.bitrate.clone(),
        youtube_cookies: saved.youtube_cookies.clone(),
        cookies_from_browser: saved.cookies_from_browser.clone(),
        sample_rate: args.sample_rate.clone(),
        video_quality: args.video_quality.clone(),
        ytdlp_clients: settings::resolve_ytdlp_clients(&app, args.ytdlp_clients.as_deref()).await,
        naming_pattern: args.naming_pattern.clone(),
        embed_id3_tags: args.embed_id3_tags,
        worker_share,
        extra_tags: args.extra_tags.clone(),
        track_tags: args.track_tags.clone(),
        clean_credits: args.clean_credits,
        performer_hints: args.performer_hints.clone(),
        skip_metadata_lookup: args.skip_metadata_lookup,
    });

    let batch_work_dir = if save_in_folder {
        None
    } else {
        Some(
            tokio::task::spawn_blocking(|| {
                tempfile::Builder::new().prefix("sonic-batch-").tempdir()
            })
            .await
            .map_err(|e| AppError::Other(format!("Task join error: {e}")))?
            .map_err(AppError::from)?,
        )
    };
    let batch_dir_path = if save_in_folder {
        let dir = base_folder.join(&collection_name);
        fs::create_dir_all(&dir).await?;
        dir
    } else {
        batch_work_dir.as_ref().unwrap().path().to_path_buf()
    };

    let names = Arc::new(OutputNames::default());
    let covers = Arc::new(SharedCoverCache::default());

    let mut seen_ids = std::collections::HashSet::with_capacity(tracks.len());
    let mut handles = Vec::with_capacity(tracks.len());
    for track in tracks {
        if track.preview_url.is_none() {
            logger::warn(format!(
                "Skipping \"{}\" by \"{}\" — not found on YouTube",
                track.title, track.artist
            ));
            continue;
        }
        if !seen_ids.insert(track.id.clone()) {
            logger::info(format!(
                "Skipping duplicate track \"{}\" by \"{}\" ({})",
                track.title, track.artist, track.id
            ));
            continue;
        }

        handles.push(spawn_batch_track_task(
            &app,
            track,
            batch_dir_path.clone(),
            options.clone(),
            names.clone(),
            covers.clone(),
            semaphore.clone(),
            registry.clone(),
        ));
    }

    let mut output_entries: Vec<PathBuf> = Vec::new();
    let mut failures: Vec<(Track, AppError)> = Vec::new();
    let mut join_errors: usize = 0;
    for (track_id, generation, handle) in handles {
        match handle.await {
            Ok((track, result)) => match result {
                Ok(path) => output_entries.push(path),
                Err(e) => failures.push((track, e)),
            },
            Err(e) => {
                join_errors += 1;
                registry.end_track(&track_id, generation);
                logger::error(format!("Download task for track {track_id} crashed: {e}"));
            }
        }
    }

    finalize_batch(FinalizeBatchInput {
        output_entries,
        failures,
        join_errors,
        skip_missing_tracks: args.skip_missing_tracks,
        save_in_folder,
        batch_dir_path,
        base_folder,
        collection_name,
    })
    .await
}

/// Download tracks as they arrive from a resolver channel, overlapping
/// YouTube matching and downloading for large playlists.
pub async fn download_batch_stream(
    app: HostRef,
    mut rx: tokio::sync::mpsc::Receiver<Track>,
    total_tracks: usize,
    collection_display_name: String,
    args: DownloadBatchArgs,
) -> AppResult<String> {
    if total_tracks == 0 {
        return Err(AppError::Other("No tracks to download.".to_string()));
    }
    logger::info(format!(
        "Download batch (streaming): {total_tracks} track(s) — {}",
        args.playlist_name
    ));
    let registry = app.registry();
    let base_folder = settings::require_download_folder(&app).await?;
    let collection_name = sanitize_path_component(&collection_display_name, "playlist");
    let save_in_folder = args.save_in_folder.unwrap_or(false);
    let saved = settings::load_settings(&app).await?;

    let concurrency = settings::resolve_batch_concurrency(&app, args.concurrency)
        .await
        .max(1);
    let worker_share = concurrency.min(total_tracks).max(1);
    logger::info(format!("Batch concurrency: {concurrency}"));
    let semaphore = Arc::new(Semaphore::new(concurrency));

    let options = Arc::new(DownloadOptions {
        format: args.format.clone(),
        bitrate: args.bitrate.clone(),
        youtube_cookies: saved.youtube_cookies.clone(),
        cookies_from_browser: saved.cookies_from_browser.clone(),
        sample_rate: args.sample_rate.clone(),
        video_quality: args.video_quality.clone(),
        ytdlp_clients: settings::resolve_ytdlp_clients(&app, args.ytdlp_clients.as_deref()).await,
        naming_pattern: args.naming_pattern.clone(),
        embed_id3_tags: args.embed_id3_tags,
        worker_share,
        extra_tags: args.extra_tags.clone(),
        track_tags: args.track_tags.clone(),
        clean_credits: args.clean_credits,
        performer_hints: args.performer_hints.clone(),
        skip_metadata_lookup: args.skip_metadata_lookup,
    });

    let batch_work_dir = if save_in_folder {
        None
    } else {
        Some(
            tokio::task::spawn_blocking(|| {
                tempfile::Builder::new().prefix("sonic-batch-").tempdir()
            })
            .await
            .map_err(|e| AppError::Other(format!("Task join error: {e}")))?
            .map_err(AppError::from)?,
        )
    };
    let batch_dir_path = if save_in_folder {
        let dir = base_folder.join(&collection_name);
        fs::create_dir_all(&dir).await?;
        dir
    } else {
        batch_work_dir.as_ref().unwrap().path().to_path_buf()
    };

    let names = Arc::new(OutputNames::default());
    let covers = Arc::new(SharedCoverCache::default());

    let mut seen_ids = std::collections::HashSet::with_capacity(total_tracks);
    let mut handles = Vec::with_capacity(total_tracks);
    let mut first_missing: Option<(String, String)> = None;

    while let Some(track) = rx.recv().await {
        if track.preview_url.is_none() {
            if !args.skip_missing_tracks && first_missing.is_none() {
                first_missing = Some((track.title.clone(), track.artist.clone()));
                logger::warn(format!(
                    "Track \"{}\" by \"{}\" — not found on YouTube; aborting batch",
                    track.title, track.artist
                ));
                break;
            }
            logger::warn(format!(
                "Skipping \"{}\" by \"{}\" — not found on YouTube",
                track.title, track.artist
            ));
            continue;
        }
        if !seen_ids.insert(track.id.clone()) {
            logger::info(format!(
                "Skipping duplicate track \"{}\" by \"{}\" ({})",
                track.title, track.artist, track.id
            ));
            continue;
        }

        handles.push(spawn_batch_track_task(
            &app,
            track,
            batch_dir_path.clone(),
            options.clone(),
            names.clone(),
            covers.clone(),
            semaphore.clone(),
            registry.clone(),
        ));
    }

    drop(rx);

    let mut output_entries: Vec<PathBuf> = Vec::new();
    let mut failures: Vec<(Track, AppError)> = Vec::new();
    let mut join_errors: usize = 0;
    for (track_id, generation, handle) in handles {
        match handle.await {
            Ok((track, result)) => match result {
                Ok(path) => output_entries.push(path),
                Err(e) => failures.push((track, e)),
            },
            Err(e) => {
                join_errors += 1;
                registry.end_track(&track_id, generation);
                logger::error(format!("Download task for track {track_id} crashed: {e}"));
            }
        }
    }

    if let Some((title, artist)) = first_missing {
        return Err(AppError::TrackNotFound { title, artist });
    }

    finalize_batch(FinalizeBatchInput {
        output_entries,
        failures,
        join_errors,
        skip_missing_tracks: args.skip_missing_tracks,
        save_in_folder,
        batch_dir_path,
        base_folder,
        collection_name,
    })
    .await
}

pub(super) fn write_zip(files: &[PathBuf], zip_path: &Path) -> AppResult<()> {
    use std::io::Write;

    let file = std::fs::File::create(zip_path)?;
    let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let options: zip::write::FileOptions<()> = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true);

    for path in files {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("track")
            .to_string();
        writer
            .start_file(name, options)
            .map_err(|e| AppError::Other(format!("zip error: {e}")))?;
        let mut src = std::fs::File::open(path)?;
        std::io::copy(&mut src, &mut writer)
            .map_err(|e| AppError::Other(format!("zip write error: {e}")))?;
    }
    let mut buffered = writer
        .finish()
        .map_err(|e| AppError::Other(format!("zip finish error: {e}")))?;
    buffered.flush()?;
    Ok(())
}
