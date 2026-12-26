mod batch;
mod clients;
mod cover;
mod naming;
mod subprocess;
mod tagging;
#[cfg(test)]
mod tests;

pub use batch::{download_batch, download_batch_stream, DownloadBatchArgs, DownloadTrackArgs};
pub use naming::compute_collection_display_name;
pub use tagging::{probe_audio_tags, retag_file};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tokio_util::sync::CancellationToken;

use crate::cancel::DownloadRegistry;
use crate::error::{AppError, AppResult};
use crate::host::{emit, HostRef};
use crate::logger;
use crate::models::Track;
use crate::settings;
use crate::youtube;

use cover::{shared_cover, SharedCoverCache};
use naming::{
    default_folder_naming_pattern, finalize_output, partial_path, render_filename,
    render_folder_name, sanitize_path_component, OutputNames,
};
use subprocess::{
    canonical_watch_url, codec_and_extension, download_audio, download_video, is_video_format,
    native_codec_for_format, native_codec_of_file, run_ffmpeg, video_container_extension,
    write_cookies_file, CookieAuth,
};
use tagging::{build_ffmpeg_args, build_ffmpeg_video_args};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackStartPayload<'a> {
    pub(super) track_id: &'a str,
    pub(super) artist: &'a str,
    pub(super) title: &'a str,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackProgressPayload {
    pub(super) track_id: String,
    pub(super) phase: &'static str,
    pub(super) percent: u8,
    pub(super) stream: &'static str,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackDonePayload {
    pub(super) track_id: String,
    pub(super) ok: bool,
    pub(super) cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) code: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub format: String,
    pub bitrate: String,
    pub youtube_cookies: Option<String>,
    pub cookies_from_browser: Option<String>,
    pub sample_rate: Option<String>,
    pub video_quality: Option<String>,
    pub ytdlp_clients: Option<String>,
    pub naming_pattern: String,
    pub embed_id3_tags: bool,
    pub worker_share: usize,
    /// Tags applied to every downloaded track.
    pub extra_tags: Vec<(String, String)>,
    /// Tags applied only to the track with the matching video/source id.
    pub track_tags: HashMap<String, Vec<(String, String)>>,
    /// Clean up raw YTM performer credits lazily while downloading.
    pub clean_credits: bool,
    /// Primary artist hints protected from filtering during lazy credit cleanup.
    pub performer_hints: Vec<String>,
    /// Never run yt-dlp full metadata lookup (used when tracks already come from the YTM index).
    pub skip_metadata_lookup: bool,
}

#[allow(clippy::too_many_arguments)]
async fn run_pipeline(
    app: &HostRef,
    track: &Track,
    dest_folder: &Path,
    opts: &DownloadOptions,
    names: &OutputNames,
    registry: &DownloadRegistry,
    token: &CancellationToken,
    covers: Arc<SharedCoverCache>,
) -> AppResult<PathBuf> {
    if token.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    emit(
        app,
        "track-start",
        TrackStartPayload {
            track_id: &track.id,
            artist: &track.artist,
            title: &track.title,
        },
    );

    let preview_url = track
        .preview_url
        .as_deref()
        .ok_or_else(|| AppError::TrackNotFound {
            title: track.title.clone(),
            artist: track.artist.clone(),
        })?;

    let work_dir = tokio::task::spawn_blocking(|| {
        tempfile::Builder::new().prefix("sonic-download-").tempdir()
    })
    .await
    .map_err(|e| AppError::Other(format!("Task join error: {e}")))?
    .map_err(AppError::from)?;
    let cookies_file_path =
        write_cookies_file(opts.youtube_cookies.as_deref(), work_dir.path()).await?;

    if is_video_format(&opts.format) {
        run_video_pipeline(
            app,
            track,
            preview_url,
            work_dir.path(),
            dest_folder,
            opts,
            names,
            cookies_file_path.as_deref(),
            registry,
            token,
        )
        .await
    } else {
        run_audio_pipeline(
            app,
            track,
            work_dir.path(),
            dest_folder,
            opts,
            names,
            cookies_file_path.as_deref(),
            registry,
            token,
            covers,
        )
        .await
    }
}

fn clean_catalog_track_credits(track: &Track, hints: &[String]) -> String {
    let primary = hints
        .iter()
        .find(|h| !h.trim().is_empty())
        .map(String::as_str)
        .map(str::trim)
        .or_else(|| {
            track
                .album_artist
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("");
    let cleaned =
        crate::tag_fixer::clean_local_artist_tag(&track.artist, &[&track.title], primary, false);
    if !cleaned.is_empty() {
        return cleaned;
    }
    if !primary.is_empty() {
        return crate::tag_fixer::credited_artists_for_track(primary, &[&track.title]);
    }
    track.artist.clone()
}

fn spawn_credit_cleanup(
    track: &Track,
    opts: &DownloadOptions,
) -> Option<tokio::task::JoinHandle<String>> {
    if !opts.clean_credits {
        return None;
    }
    let track_c = track.clone();
    let hints_c = opts.performer_hints.clone();
    Some(tokio::task::spawn_blocking(move || {
        clean_catalog_track_credits(&track_c, &hints_c)
    }))
}

#[allow(clippy::too_many_arguments)]
async fn run_audio_pipeline(
    app: &HostRef,
    track: &Track,
    work_dir: &Path,
    dest_folder: &Path,
    opts: &DownloadOptions,
    names: &OutputNames,
    cookies_file_path: Option<&str>,
    registry: &DownloadRegistry,
    token: &CancellationToken,
    covers: Arc<SharedCoverCache>,
) -> AppResult<PathBuf> {
    let from_youtube_source = youtube::source_video_match(track).is_some();
    let music_match = match youtube::source_video_match(track) {
        Some(source) => {
            logger::info(format!(
                "[Match] \"{}\" came from YouTube, using its source video {} directly",
                track.title, source.video_id
            ));
            source
        }
        None => youtube::find_validated_audio_match(
            app,
            &track.title,
            &track.artist,
            Some(track.duration),
            &track.album,
            token,
        )
        .await?
        .ok_or_else(|| AppError::TrackNotFound {
            title: track.title.clone(),
            artist: track.artist.clone(),
        })?,
    };
    let audio_source_url = canonical_watch_url(&music_match.url);

    let mut track = track.clone();
    if !opts.skip_metadata_lookup && !from_youtube_source && track.album.is_empty() {
        if let Some(meta) =
            youtube::fetch_music_metadata(app, &music_match.video_id, &track.title).await
        {
            if track.cover_url.is_empty() {
                if let Some(cover) = meta.cover_url {
                    track.cover_url = cover;
                }
            }
            if track.year.is_empty() {
                if let Some(year) = meta.year {
                    track.year = year;
                }
            }
            if let Some(album) = meta.album {
                track.album = album;
            }
            if track.album_artist.is_none() {
                if let Some(album_artist) = meta.album_artist {
                    track.album_artist = Some(album_artist);
                }
            }
        }
    }

    let (_, extension) = codec_and_extension(&opts.format);
    let embed_cover = opts.embed_id3_tags && extension != "wav";
    let cover_handle = if embed_cover && !track.cover_url.is_empty() {
        let cover_url = track.cover_url.clone();
        let app_for_cover = app.clone();
        let track_id = track.id.clone();
        let registry_for_cover = app.registry();
        let token_for_cover = token.clone();
        let covers_for_task = covers.clone();
        Some(tokio::spawn(async move {
            shared_cover(
                &app_for_cover,
                &cover_url,
                extension == "opus",
                &track_id,
                &registry_for_cover,
                &token_for_cover,
                &covers_for_task,
            )
            .await
        }))
    } else {
        None
    };
    let credit_handle = spawn_credit_cleanup(&track, opts);

    let target_codec = native_codec_for_format(&opts.format);
    let audio_path = download_audio(
        app,
        &track.id,
        &audio_source_url,
        work_dir,
        opts.ytdlp_clients.as_deref(),
        target_codec,
        CookieAuth {
            cookies_path: cookies_file_path,
            cookies_from_browser: opts.cookies_from_browser.as_deref(),
        },
        opts.worker_share,
        registry,
        token,
    )
    .await?;
    let cover_shared = match cover_handle {
        Some(handle) => handle.await.ok().flatten(),
        None => None,
    };
    let cover_path = if extension == "opus" {
        None
    } else {
        match &cover_shared {
            Some(prepared) => {
                let path = work_dir.join(format!("cover.{}", prepared.ext));
                match fs::write(&path, prepared.bytes.as_ref()).await {
                    Ok(()) => Some(path),
                    Err(_) => None,
                }
            }
            None => None,
        }
    };
    if let Some(handle) = credit_handle {
        if let Ok(cleaned) = handle.await {
            if !cleaned.is_empty() {
                track.artist = cleaned;
            }
        }
    }
    let track = &track;
    let filename = render_filename(&opts.naming_pattern, track, extension);
    fs::create_dir_all(dest_folder).await?;
    let out_path = names.claim(dest_folder, &filename);
    let tmp_path = partial_path(&out_path);
    let copy_audio = target_codec.is_some() && native_codec_of_file(&audio_path) == target_codec;
    let ffmpeg_phase = if copy_audio { "tagging" } else { "transcoding" };
    emit(
        app,
        "track-progress",
        TrackProgressPayload {
            track_id: track.id.clone(),
            phase: ffmpeg_phase,
            percent: 0,
            stream: "audio",
        },
    );

    if copy_audio {
        logger::info(format!(
            "[Audio] Native {target_codec:?} stream, remuxing without re-encode (bitrate/sample-rate settings do not apply)"
        ));
    } else if let Some(target) = target_codec {
        logger::warn(format!(
            "[Audio] No native {target:?} stream was available (got {:?}), transcoding instead",
            audio_path.extension()
        ));
    }

    let args = build_ffmpeg_args(
        work_dir,
        &audio_path,
        cover_path.as_deref(),
        cover_shared.as_ref(),
        &tmp_path,
        track,
        opts,
        copy_audio,
    )
    .await?;
    if let Err(e) = run_ffmpeg(
        app,
        &track.id,
        Some((ffmpeg_phase, "audio", track.duration)),
        &args,
        registry,
        token,
    )
    .await
    {
        let _ = fs::remove_file(&tmp_path).await;
        return Err(e);
    }
    finalize_output(&tmp_path, &out_path).await?;

    Ok(out_path)
}

#[allow(clippy::too_many_arguments)]
async fn run_video_pipeline(
    app: &HostRef,
    track: &Track,
    preview_url: &str,
    work_dir: &Path,
    dest_folder: &Path,
    opts: &DownloadOptions,
    names: &OutputNames,
    cookies_file_path: Option<&str>,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<PathBuf> {
    let container = video_container_extension(&opts.format);
    let credit_handle = spawn_credit_cleanup(track, opts);
    let video_path = download_video(
        app,
        &track.id,
        preview_url,
        work_dir,
        container,
        opts.video_quality.as_deref(),
        opts.ytdlp_clients.as_deref(),
        CookieAuth {
            cookies_path: cookies_file_path,
            cookies_from_browser: opts.cookies_from_browser.as_deref(),
        },
        opts.worker_share,
        registry,
        token,
    )
    .await?;

    let mut track = track.clone();
    if let Some(handle) = credit_handle {
        if let Ok(cleaned) = handle.await {
            if !cleaned.is_empty() {
                track.artist = cleaned;
            }
        }
    }
    let track = &track;

    let filename = render_filename(&opts.naming_pattern, track, container);
    fs::create_dir_all(dest_folder).await?;
    let out_path = names.claim(dest_folder, &filename);
    let tmp_path = partial_path(&out_path);

    emit(
        app,
        "track-progress",
        TrackProgressPayload {
            track_id: track.id.clone(),
            phase: "tagging",
            percent: 0,
            stream: "video",
        },
    );

    let args = build_ffmpeg_video_args(&video_path, &tmp_path, track, opts);
    if let Err(e) = run_ffmpeg(
        app,
        &track.id,
        Some(("tagging", "video", track.duration)),
        &args,
        registry,
        token,
    )
    .await
    {
        let _ = fs::remove_file(&tmp_path).await;
        return Err(e);
    }
    finalize_output(&tmp_path, &out_path).await?;

    Ok(out_path)
}

pub async fn download_track(
    app: HostRef,
    track: Track,
    opts: DownloadTrackArgs,
) -> AppResult<String> {
    logger::info(format!(
        "Download track: {} - {}",
        track.artist, track.title
    ));
    let base_folder = match &opts.output_dir_override {
        Some(dir) => dir.clone(),
        None => settings::require_download_folder(&app).await?,
    };
    let dest_folder = match opts
        .album_folder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(fallback_name) => {
            if opts.is_album {
                let pattern = opts
                    .folder_naming_pattern
                    .as_deref()
                    .filter(|p| !p.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(default_folder_naming_pattern);

                let album = opts
                    .album_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&track.album);

                let year = track.year.trim();

                let folder_name =
                    render_folder_name(&pattern, album, &track.artist, year, fallback_name);
                base_folder.join(folder_name)
            } else {
                base_folder.join(sanitize_path_component(fallback_name, "playlist"))
            }
        }
        None => base_folder,
    };
    let mut options = opts.into_download_options();
    options.ytdlp_clients =
        settings::resolve_ytdlp_clients(&app, options.ytdlp_clients.as_deref()).await;

    let saved = settings::load_settings(&app).await?;
    options.youtube_cookies = saved.youtube_cookies;
    options.cookies_from_browser = saved.cookies_from_browser;

    let registry = app.registry();
    let (generation, token) = registry.begin_track(&track.id);
    let names = OutputNames::default();
    let result = run_pipeline(
        &app,
        &track,
        &dest_folder,
        &options,
        &names,
        &registry,
        &token,
        Arc::new(SharedCoverCache::default()),
    )
    .await;
    registry.end_track(&track.id, generation);
    let cancelled = matches!(&result, Err(AppError::Cancelled));
    let (error, code) = match &result {
        Err(e) if !cancelled => (Some(e.to_string()), e.code()),
        _ => (None, None),
    };
    emit(
        &app,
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
        Ok(path) => logger::info(format!("Done: {}", path.to_string_lossy())),
        Err(e) => logger::error(format!("Failed: {} - {e}", track.title)),
    }

    let path = result?;
    Ok(path.to_string_lossy().to_string())
}
