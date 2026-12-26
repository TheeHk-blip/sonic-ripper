use std::path::{Path, PathBuf};
use tokio::fs;
use tokio_util::sync::CancellationToken;

use crate::cancel::DownloadRegistry;
use crate::error::{AppError, AppResult};
use crate::host::{emit, HostRef, ProcessEvent};
use crate::logger;
use crate::network;

use super::clients::{
    append_player_client_arg, build_client_chain, is_client_dependent, remember_good_client,
    StreamKind,
};
use super::TrackProgressPayload;

const MAX_STDERR_BYTES: usize = 256 * 1024;

pub(super) async fn clear_attempt_files(work_dir: &Path, stem: &str) {
    let prefix = format!("{stem}.");
    if let Ok(mut entries) = fs::read_dir(work_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_file(entry.path()).await;
            }
        }
    }
}

pub(super) fn validate_media_url(url: &str) -> AppResult<()> {
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|e| AppError::Other(format!("Invalid media URL: {e}")))?;
    let host_ok = match parsed.host_str() {
        Some(h) => h == "youtu.be" || h == "youtube.com" || h.ends_with(".youtube.com"),
        None => false,
    };
    if matches!(parsed.scheme(), "http" | "https") && host_ok {
        Ok(())
    } else {
        Err(AppError::Other(
            "Unsupported media URL (expected a YouTube link).".to_string(),
        ))
    }
}

pub(super) fn parse_height_cap(quality: Option<&str>) -> Option<u32> {
    let q = quality?.trim().to_lowercase();
    if q.is_empty() || q == "best" {
        return None;
    }
    match q.as_str() {
        "8k" => return Some(4320),
        "4k" => return Some(2160),
        "2k" => return Some(1440),
        _ => {}
    }
    let digits: String = q.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|h| *h >= 144)
}

// Builds the yt-dlp `-f` selector. The old selector ignored the container, so
// choosing WEBM could grab H.264/AAC (un-mergeable into webm) and MP4 could
// grab VP9/Opus. Now we first ask for streams that fit the container, then
// fall back to "anything capped", and finally to "anything" so an unsatisfiable
// quality cap degrades to a download instead of "Requested format is not
// available".
pub(super) fn video_format_selector(container: &str, height_cap: Option<u32>) -> String {
    let (v_ext, a_ext) = match container {
        "webm" => ("[ext=webm]", "[ext=webm]"),
        "mp4" => ("[ext=mp4]", "[ext=m4a]"),
        _ => ("", ""),
    };
    let cap = height_cap
        .map(|h| format!("[height<={h}]"))
        .unwrap_or_default();
    format!("bestvideo{v_ext}{cap}+bestaudio{a_ext}/bestvideo{cap}+bestaudio/best{cap}/best")
}

pub(super) fn parse_sample_rate_hz(s: &str) -> Option<u32> {
    let lower = s.trim().to_lowercase();
    let body = lower.trim_end_matches("hz").trim();
    if let Some(k) = body.strip_suffix('k') {
        k.trim()
            .parse::<f64>()
            .ok()
            .map(|v| (v * 1000.0).round() as u32)
    } else {
        body.parse::<f64>().ok().map(|v| v.round() as u32)
    }
}

pub(super) fn looks_like_netscape_cookies(raw: &str) -> bool {
    raw.lines().any(|l| {
        let l = l.trim_end_matches('\r');
        !l.trim().is_empty()
            && (!l.starts_with('#') || l.starts_with("#HttpOnly_"))
            && l.split('\t').count() >= 7
    })
}

pub(super) fn parse_yt_dlp_percent(line: &str) -> Option<u8> {
    let line = line.trim();
    if !line.starts_with("[download]") {
        return None;
    }
    line.split_whitespace()
        .find(|tok| tok.ends_with('%'))
        .and_then(|tok| tok.trim_end_matches('%').parse::<f64>().ok())
        .map(|pct| pct.clamp(0.0, 100.0).round() as u8)
}

pub(super) fn codec_and_extension(format: &str) -> (&'static str, &'static str) {
    match format.to_lowercase().as_str() {
        "flac" => ("flac", "flac"),
        "wav" => ("pcm_s16le", "wav"),
        "m4a" | "aac" => ("aac", "m4a"),
        "opus" => ("libopus", "opus"),
        _ => ("libmp3lame", "mp3"),
    }
}

// The two audio families YouTube actually serves: Opus (WebM, itag 251) and
// AAC (M4A, itag 140/141). mp3/flac/wav have no native stream, so choosing
// them always means a transcode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum NativeCodec {
    Opus,
    Aac,
}

// The native stream an output format can hold WITHOUT re-encoding, if any.
pub(super) fn native_codec_for_format(format: &str) -> Option<NativeCodec> {
    match format.to_lowercase().as_str() {
        "opus" => Some(NativeCodec::Opus),
        "m4a" | "aac" => Some(NativeCodec::Aac),
        _ => None,
    }
}

pub(super) fn native_codec_of_file(path: &Path) -> Option<NativeCodec> {
    match path.extension()?.to_str()?.to_lowercase().as_str() {
        "webm" | "opus" | "ogg" => Some(NativeCodec::Opus),
        "m4a" | "aac" => Some(NativeCodec::Aac),
        _ => None,
    }
}

// yt-dlp `(-f selector, -S sort)` for the audio download. With a native
// target we ask for that codec first (highest bitrate), keeping the generic
// fallbacks so a track is never lost just because the preferred stream is
// missing; `run_audio_pipeline` then notices the mismatch and transcodes.
// Transcode targets keep the original m4a-first selection.
pub(super) fn audio_format_args(target: Option<NativeCodec>) -> (&'static str, &'static str) {
    match target {
        Some(NativeCodec::Opus) => (
            "bestaudio[acodec=opus]/bestaudio[ext=webm]/bestaudio/bestaudio*/best",
            "abr",
        ),
        Some(NativeCodec::Aac) => (
            "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio/bestaudio*/best",
            "abr",
        ),
        None => (
            "bestaudio[ext=m4a]/bestaudio[ext=webm]/bestaudio/bestaudio*/best",
            "aext:m4a:webm,abr",
        ),
    }
}

pub(super) fn is_video_format(format: &str) -> bool {
    matches!(
        format.to_lowercase().as_str(),
        "mp4" | "webm" | "mkv" | "video"
    )
}

pub(super) fn video_container_extension(format: &str) -> &'static str {
    match format.to_lowercase().as_str() {
        "webm" => "webm",
        "mkv" => "mkv",
        _ => "mp4",
    }
}

pub(super) fn is_forbidden(stderr: &str) -> bool {
    let s = error_lines(stderr).to_lowercase();
    s.contains("http error 403") || s.contains("403: forbidden")
}

pub(super) fn error_lines(stderr: &str) -> String {
    let errors: Vec<&str> = stderr
        .lines()
        .filter(|l| l.trim_start().to_ascii_lowercase().starts_with("error:"))
        .collect();
    if errors.is_empty() {
        stderr.to_string()
    } else {
        errors.join("\n")
    }
}

// `https://music.youtube.com/watch?v=ID[&list=..]` -> `https://www.youtube.com/watch?v=ID`
// Same video id, same audio, but on the music host yt-dlp selects the `web_music` client,
// whose HTTPS formats need a GVS PO token we never provide
// so downloads started on a client that was bound to fail or
// to fall back. Anything that is not a plain music watch URL is left alone.
pub(super) fn canonical_watch_url(url: &str) -> String {
    let Some(rest) = url
        .strip_prefix("https://music.youtube.com/")
        .or_else(|| url.strip_prefix("http://music.youtube.com/"))
    else {
        return url.to_string();
    };
    let Some((path, query)) = rest.split_once('?') else {
        return url.to_string();
    };
    if path != "watch" {
        return url.to_string();
    }
    let id = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("v="))
        .filter(|id| {
            id.len() == 11
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    match id {
        Some(id) => format!("https://www.youtube.com/watch?v={id}"),
        None => url.to_string(),
    }
}

pub(super) fn is_bot_detected(stderr: &str) -> bool {
    error_lines(stderr).to_lowercase().contains("not a bot")
}

pub(super) fn append_js_runtime_arg(app: &HostRef, args: &mut Vec<String>) {
    if let Some(deno_path) = app.resolve_binary("sonic-deno") {
        args.push("--js-runtimes".into());
        args.push(format!("deno:{}", deno_path.to_string_lossy()));
    } else {
        logger::warn(
            "sonic-deno sidecar not found — yt-dlp will fall back to any system JS runtime, if present"
                .to_string(),
        );
    }
}

pub(super) fn append_ffmpeg_location_arg(app: &HostRef, args: &mut Vec<String>) {
    if let Some(ffmpeg_path) = app.resolve_binary("sonic-ffmpeg") {
        args.push("--ffmpeg-location".into());
        args.push(ffmpeg_path.to_string_lossy().into_owned());
    } else {
        logger::warn(
            "sonic-ffmpeg sidecar not found — yt-dlp will not be able to merge video and audio"
                .to_string(),
        );
    }
}

pub(super) fn append_capped_stderr(buf: &mut String, line: &str) {
    buf.push_str(line);
    buf.push('\n');
    if buf.len() > MAX_STDERR_BYTES {
        let mut cut = buf.len() - MAX_STDERR_BYTES;
        while cut < buf.len() && !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
}

pub(super) async fn run_yt_dlp_streaming(
    app: &HostRef,
    track_id: &str,
    args: Vec<String>,
    stream_labels: &'static [&'static str],
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<(String, Option<i32>)> {
    if token.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    let process = app
        .spawn_stream("sonic-yt-dlp", args)
        .map_err(|e| AppError::YtDlpFailed(format!("failed to spawn yt-dlp sidecar: {e}")))?;
    let mut rx = process.events;
    let child = process.child.clone();
    let child_id = registry.set_child(track_id, process.child);
    if token.is_cancelled() {
        let _ = child.kill();
        registry.clear_child(track_id, child_id);
        return Err(AppError::Cancelled);
    }

    let mut stderr = String::new();
    let mut exit_code: Option<i32> = None;
    let mut legs_started: usize = 0;
    let mut emitted_transcoding = false;
    let mut last_percent: Option<u8> = None;
    let transfer_guard = network::register_ytdlp_transfer(track_id);

    loop {
        let event = tokio::select! {
            _ = token.cancelled() => {
                let _ = child.kill();
                registry.clear_child(track_id, child_id);
                return Err(AppError::Cancelled);
            }
            event = rx.recv() => match event {
                Some(event) => event,
                None => break,
            },
        };
        match event {
            ProcessEvent::Stdout(bytes) => {
                let line = String::from_utf8_lossy(&bytes);
                let trimmed = line.trim();

                if trimmed.starts_with("[download] Destination:") {
                    legs_started += 1;
                    network::clear_ytdlp_speed(transfer_guard.key());
                    if legs_started > 1 && !emitted_transcoding {
                        emitted_transcoding = true;
                        emit(
                            app,
                            "track-progress",
                            TrackProgressPayload {
                                track_id: track_id.to_string(),
                                phase: "transcoding",
                                percent: 0,
                                stream: "audio",
                            },
                        );
                    }
                    continue;
                }

                if let Some(bps) = network::parse_yt_dlp_speed_bps(&line) {
                    network::report_ytdlp_speed(transfer_guard.key(), bps);
                }

                if legs_started <= 1 {
                    if let Some(raw_percent) = parse_yt_dlp_percent(&line) {
                        if last_percent != Some(raw_percent) {
                            last_percent = Some(raw_percent);
                            let stream = stream_labels.first().copied().unwrap_or("audio");
                            emit(
                                app,
                                "track-progress",
                                TrackProgressPayload {
                                    track_id: track_id.to_string(),
                                    phase: "downloading",
                                    percent: raw_percent,
                                    stream,
                                },
                            );
                        }
                    }
                }
            }
            ProcessEvent::Stderr(bytes) => {
                let line = String::from_utf8_lossy(&bytes);
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    logger::proc("yt-dlp:err", trimmed);
                }

                append_capped_stderr(&mut stderr, &line);
            }
            ProcessEvent::Error(e) => {
                let _ = child.kill();
                registry.clear_child(track_id, child_id);
                logger::error(format!("yt-dlp process error: {e}"));
                return Err(AppError::YtDlpFailed(format!("yt-dlp process error: {e}")));
            }
            ProcessEvent::Terminated(code) => {
                exit_code = code;
            }
        }
    }

    registry.clear_child(track_id, child_id);
    Ok((stderr, exit_code))
}

#[derive(Clone, Copy)]
pub(super) struct CookieAuth<'a> {
    pub(super) cookies_path: Option<&'a str>,
    pub(super) cookies_from_browser: Option<&'a str>,
}

impl CookieAuth<'_> {
    fn append_to(&self, args: &mut Vec<String>) {
        if let Some(path) = self.cookies_path {
            args.push("--cookies".into());
            args.push(path.to_string());
        } else if let Some(browser) = self.cookies_from_browser {
            args.push("--cookies-from-browser".into());
            args.push(browser.to_string());
        }
    }
}

pub(super) fn append_yt_dlp_rate_args(args: &mut Vec<String>, worker_share: usize) {
    if let Some(limit_kbps) = network::speed_limit_kbps() {
        let share = worker_share.max(network::active_ytdlp_count()).max(1);
        args.push("-N".into());
        args.push("1".into());
        args.push("--limit-rate".into());
        args.push(network::format_yt_dlp_limit_rate(limit_kbps, share));
    } else {
        args.push("-N".into());
        args.push("8".into());
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_audio(
    app: &HostRef,
    track_id: &str,
    video_url: &str,
    work_dir: &Path,
    client_spec: Option<&str>,
    target: Option<NativeCodec>,
    cookies: CookieAuth<'_>,
    worker_share: usize,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<PathBuf> {
    let chain = build_client_chain(StreamKind::Audio, client_spec);
    for (i, client) in chain.iter().enumerate() {
        if token.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if i > 0 {
            clear_attempt_files(work_dir, StreamKind::Audio.stem()).await;
        }
        let result = download_audio_once(
            app,
            track_id,
            video_url,
            work_dir,
            client.as_deref(),
            target,
            cookies,
            worker_share,
            registry,
            token,
        )
        .await;
        match result {
            Ok(path) => {
                remember_good_client(StreamKind::Audio, client);
                return Ok(path);
            }
            Err(e) if is_client_dependent(&e) && i + 1 < chain.len() => {
                logger::warn(format!(
                    "yt-dlp audio attempt with client {client:?} failed ({e}); trying next client"
                ));
            }
            Err(e) => return Err(e),
        }
    }
    Err(AppError::Other(
        "no yt-dlp client attempts were made".to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_audio_once(
    app: &HostRef,
    track_id: &str,
    video_url: &str,
    work_dir: &Path,
    client: Option<&str>,
    target: Option<NativeCodec>,
    cookies: CookieAuth<'_>,
    worker_share: usize,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<PathBuf> {
    let (format_selector, format_sort) = audio_format_args(target);
    let out_template = work_dir.join("audio.%(ext)s");

    let mut args: Vec<String> = vec![
        "-f".into(),
        format_selector.into(),
        "-S".into(),
        format_sort.into(),
        "--newline".into(),
        "--no-playlist".into(),
        "--no-mtime".into(),
        "-o".into(),
        out_template.to_string_lossy().into_owned(),
    ];

    append_yt_dlp_rate_args(&mut args, worker_share);
    append_player_client_arg(&mut args, client);
    append_js_runtime_arg(app, &mut args);
    cookies.append_to(&mut args);

    args.push("--".into());
    args.push(video_url.to_string());

    let (stderr, exit_code) =
        run_yt_dlp_streaming(app, track_id, args, &["audio"], registry, token).await?;

    if exit_code != Some(0) {
        logger::error(format!(
            "yt-dlp exited with {exit_code:?} for track {track_id}"
        ));
        if is_bot_detected(&stderr) {
            return Err(AppError::YoutubeBotDetected);
        }
        if is_forbidden(&stderr) {
            return Err(AppError::Forbidden);
        }
        return Err(AppError::YtDlpFailed(stderr));
    }

    let mut entries = fs::read_dir(work_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if path.file_stem().and_then(|s| s.to_str()) == Some("audio") {
            return Ok(path);
        }
    }
    Err(AppError::YtDlpFailed(
        "yt-dlp reported success but no audio file was produced".to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_video(
    app: &HostRef,
    track_id: &str,
    video_url: &str,
    work_dir: &Path,
    container: &str,
    quality: Option<&str>,
    client_spec: Option<&str>,
    cookies: CookieAuth<'_>,
    worker_share: usize,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<PathBuf> {
    validate_media_url(video_url)?;

    let chain = build_client_chain(StreamKind::Video, client_spec);
    for (i, client) in chain.iter().enumerate() {
        if token.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if i > 0 {
            clear_attempt_files(work_dir, StreamKind::Video.stem()).await;
        }
        let result = download_video_once(
            app,
            track_id,
            video_url,
            work_dir,
            container,
            quality,
            client.as_deref(),
            cookies,
            worker_share,
            registry,
            token,
        )
        .await;
        match result {
            Ok(path) => {
                remember_good_client(StreamKind::Video, client);
                return Ok(path);
            }
            Err(e) if is_client_dependent(&e) && i + 1 < chain.len() => {
                logger::warn(format!(
                    "yt-dlp video attempt with client {client:?} failed ({e}); trying next client"
                ));
            }
            Err(e) => return Err(e),
        }
    }
    Err(AppError::Other(
        "no yt-dlp client attempts were made".to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn download_video_once(
    app: &HostRef,
    track_id: &str,
    video_url: &str,
    work_dir: &Path,
    container: &str,
    quality: Option<&str>,
    client: Option<&str>,
    cookies: CookieAuth<'_>,
    worker_share: usize,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<PathBuf> {
    let out_template = work_dir.join("video.%(ext)s");

    let height_cap = parse_height_cap(quality);
    let format_selector = video_format_selector(container, height_cap);

    let mut args: Vec<String> = vec![
        "-f".into(),
        format_selector,
        "--merge-output-format".into(),
        container.to_string(),
        "--newline".into(),
        "--no-playlist".into(),
        "--no-mtime".into(),
        "-o".into(),
        out_template.to_string_lossy().into_owned(),
    ];

    append_yt_dlp_rate_args(&mut args, worker_share);
    append_player_client_arg(&mut args, client);
    append_js_runtime_arg(app, &mut args);
    append_ffmpeg_location_arg(app, &mut args);
    cookies.append_to(&mut args);

    args.push("--".into());
    args.push(video_url.to_string());

    let (stderr, exit_code) =
        run_yt_dlp_streaming(app, track_id, args, &["video", "audio"], registry, token).await?;

    if exit_code != Some(0) {
        if is_bot_detected(&stderr) {
            return Err(AppError::YoutubeBotDetected);
        }
        if is_forbidden(&stderr) {
            return Err(AppError::Forbidden);
        }
        return Err(AppError::YtDlpFailed(stderr));
    }

    if stderr.to_lowercase().contains("ffmpeg is not installed") {
        return Err(AppError::YtDlpFailed(
            "yt-dlp could not find ffmpeg, so video and audio streams were not merged".to_string(),
        ));
    }

    let mut unmerged: Vec<String> = Vec::new();
    let mut entries = fs::read_dir(work_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem == "video" {
            return Ok(path);
        }
        if stem.starts_with("video.f") {
            unmerged.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Err(AppError::YtDlpFailed(if unmerged.is_empty() {
        "yt-dlp reported success but no video file was produced".to_string()
    } else {
        format!(
            "yt-dlp left unmerged streams ({}); ffmpeg merge did not run",
            unmerged.join(", ")
        )
    }))
}

pub(super) fn parse_ffmpeg_progress_line(line: &str, duration_us: Option<u64>) -> Option<u8> {
    let trimmed = line.trim();
    if trimmed == "progress=end" {
        return Some(100);
    }
    let total_us = duration_us.filter(|&d| d > 0)?;
    let out_us = trimmed
        .strip_prefix("out_time_us=")
        .or_else(|| trimmed.strip_prefix("out_time_ms="))
        .and_then(|v| v.parse::<u64>().ok())?;
    let pct = ((out_us.saturating_mul(100)) / total_us).min(99) as u8;
    Some(pct)
}

pub(super) async fn run_ffmpeg(
    app: &HostRef,
    track_id: &str,
    progress: Option<(&'static str, &'static str, u32)>,
    args: &[String],
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<()> {
    if token.is_cancelled() {
        return Err(AppError::Cancelled);
    }

    let process = app
        .spawn_stream("sonic-ffmpeg", args.to_vec())
        .map_err(|e| AppError::FfmpegFailed(format!("Failed to spawn ffmpeg sidecar: {e}")))?;
    let mut rx = process.events;
    let child = process.child.clone();
    let child_id = registry.set_child(track_id, process.child);
    if token.is_cancelled() {
        let _ = child.kill();
        registry.clear_child(track_id, child_id);
        return Err(AppError::Cancelled);
    }

    let mut stderr = String::new();
    let mut stdout_buf = String::new();
    let mut exit_code: Option<i32> = None;
    let duration_us =
        progress.and_then(|(_, _, secs)| (secs > 0).then(|| (secs as u64) * 1_000_000));
    let mut last_percent: Option<u8> = Some(0);

    loop {
        let event = tokio::select! {
            _ = token.cancelled() => {
                let _ = child.kill();
                registry.clear_child(track_id, child_id);
                return Err(AppError::Cancelled);
            }
            event = rx.recv() => match event {
                Some(event) => event,
                None => break,
            },
        };
        match event {
            ProcessEvent::Stderr(bytes) => {
                let line = String::from_utf8_lossy(&bytes);
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    logger::proc("ffmpeg", trimmed);
                }
                append_capped_stderr(&mut stderr, &line);
            }
            ProcessEvent::Terminated(code) => {
                exit_code = code;
            }
            ProcessEvent::Error(e) => {
                let _ = child.kill();
                registry.clear_child(track_id, child_id);
                logger::error(format!("ffmpeg process error: {e}"));
                return Err(AppError::FfmpegFailed(format!("ffmpeg process error: {e}")));
            }
            ProcessEvent::Stdout(bytes) => {
                let Some((phase, stream, _)) = progress else {
                    continue;
                };
                stdout_buf.push_str(&String::from_utf8_lossy(&bytes));
                while let Some(pos) = stdout_buf.find('\n') {
                    let line = stdout_buf[..pos].to_string();
                    stdout_buf.drain(..=pos);
                    if let Some(percent) = parse_ffmpeg_progress_line(&line, duration_us) {
                        if last_percent != Some(percent) {
                            last_percent = Some(percent);
                            emit(
                                app,
                                "track-progress",
                                TrackProgressPayload {
                                    track_id: track_id.to_string(),
                                    phase,
                                    percent,
                                    stream,
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    registry.clear_child(track_id, child_id);
    if exit_code != Some(0) {
        logger::error(format!(
            "ffmpeg exited with {exit_code:?} for track {track_id}"
        ));
        return Err(AppError::FfmpegFailed(stderr));
    }
    Ok(())
}

pub(super) async fn write_cookies_file(
    youtube_cookies: Option<&str>,
    work_dir: &Path,
) -> AppResult<Option<String>> {
    match youtube_cookies.filter(|s| !s.trim().is_empty()) {
        Some(raw) => {
            if !looks_like_netscape_cookies(raw) {
                return Err(AppError::Other(
                    "YouTube cookies must be in Netscape cookies.txt format (tab-separated)."
                        .to_string(),
                ));
            }
            let p = work_dir.join("cookies.txt");
            fs::write(&p, raw).await?;
            Ok(Some(p.to_string_lossy().into_owned()))
        }
        None => Ok(None),
    }
}
