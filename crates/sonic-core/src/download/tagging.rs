use std::path::{Path, PathBuf};
use tokio::fs;

use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::models::Track;

use super::cover::{
    build_opus_picture_metadata, mime_type_for_cover, sniff_image_ext, SharedCover,
};
use super::subprocess::{codec_and_extension, parse_sample_rate_hz};
use super::DownloadOptions;

pub(super) fn track_tag_value(track: &Track) -> Option<String> {
    if track.track_number == 0 {
        return None;
    }
    Some(if track.total_tracks > 0 {
        format!("{}/{}", track.track_number, track.total_tracks)
    } else {
        track.track_number.to_string()
    })
}

pub(super) fn escape_ffmetadata_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '=' | ';' | '#' | '\\' | '\n') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Vorbis/Opus comment keys are case-insensitive; write them consistently in
/// lowercase. `METADATA_BLOCK_PICTURE` is a ffmpeg-specific envelope whose name
/// must stay uppercase for cover art to be recognised.
pub(super) fn normalize_tag_key(key: &str) -> String {
    if key.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
        return "METADATA_BLOCK_PICTURE".to_string();
    }
    key.to_ascii_lowercase()
}

pub(super) fn upsert_tag(entries: &mut Vec<(String, String)>, key: String, value: String) {
    let identity = tag_key_identity(&key);
    if let Some(pos) = entries
        .iter()
        .position(|(k, _)| tag_key_identity(k) == identity)
    {
        entries[pos] = (key, value);
    } else {
        entries.push((key, value));
    }
}

/// Effective metadata tags for `track`, letting `--tag` and `--track-tag`
/// overrides replace base fields (such as `artist`) instead of emitting
/// duplicate tag entries.
pub(super) fn effective_track_tags(track: &Track, opts: &DownloadOptions) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    if opts.embed_id3_tags {
        for (key, value) in [
            ("title", track.title.as_str()),
            ("artist", track.artist.as_str()),
            ("album", track.album.as_str()),
            ("date", track.year.as_str()),
        ] {
            if !value.is_empty() {
                upsert_tag(&mut entries, key.to_string(), value.to_string());
            }
        }
        if let Some(tag) = track_tag_value(track) {
            upsert_tag(&mut entries, "track".to_string(), tag);
        }
    }

    let track_extras = opts
        .track_tags
        .get(&track.id)
        .or_else(|| opts.track_tags.get(&track.title));
    for (key, value) in opts
        .extra_tags
        .iter()
        .chain(track_extras.into_iter().flatten())
    {
        upsert_tag(&mut entries, normalize_tag_key(key), value.clone());
    }
    entries
}

pub(super) async fn write_ffmetadata_file(
    work_dir: &Path,
    track: &Track,
    opts: &DownloadOptions,
    picture_b64: Option<&str>,
) -> AppResult<PathBuf> {
    let mut content = String::from(";FFMETADATA1\n");
    for (key, value) in effective_track_tags(track, opts) {
        content.push_str(&format!(
            "{}={}\n",
            escape_ffmetadata_value(&key),
            escape_ffmetadata_value(&value)
        ));
    }

    if let Some(pic) = picture_b64 {
        content.push_str(&format!(
            "METADATA_BLOCK_PICTURE={}\n",
            escape_ffmetadata_value(pic)
        ));
    }
    let path = work_dir.join("cover.ffmetadata");
    fs::write(&path, content).await?;
    Ok(path)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn build_ffmpeg_args(
    work_dir: &Path,
    audio_in: &Path,
    cover_in: Option<&Path>,
    cover_shared: Option<&SharedCover>,
    out_path: &Path,
    track: &Track,
    opts: &DownloadOptions,
    copy_audio: bool,
) -> AppResult<Vec<String>> {
    let (codec, ext) = codec_and_extension(&opts.format);
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-threads".into(),
        "0".into(),
        "-i".into(),
        audio_in.to_string_lossy().into(),
    ];

    let has_art =
        opts.embed_id3_tags && (cover_in.is_some() || cover_shared.is_some()) && ext != "wav";
    let use_video_stream_art = has_art && ext != "opus" && cover_in.is_some();
    let use_metadata_file_art = has_art && ext == "opus";

    if use_video_stream_art {
        args.push("-i".into());
        args.push(cover_in.unwrap().to_string_lossy().into());
        args.push("-map".into());
        args.push("0:a".into());
        args.push("-map".into());
        args.push("1:0".into());
        args.push("-c:v".into());
        args.push("mjpeg".into());
        args.push("-pix_fmt".into());
        args.push("yuvj420p".into());
        args.push("-disposition:v".into());
        args.push("attached_pic".into());
    }

    let mut metadata_file_index: Option<usize> = None;
    if use_metadata_file_art {
        let picture_b64 = match cover_shared {
            Some(shared) => {
                let bytes = shared.bytes.clone();
                let mime = mime_type_for_cover(Path::new(&format!("cover.{}", shared.ext)));
                tokio::task::spawn_blocking(move || build_opus_picture_metadata(&bytes, mime))
                    .await
                    .ok()
            }
            None => match cover_in {
                Some(path) => match fs::read(path).await {
                    Ok(bytes) => {
                        let mime = mime_type_for_cover(path);
                        tokio::task::spawn_blocking(move || {
                            build_opus_picture_metadata(&bytes, mime)
                        })
                        .await
                        .ok()
                    }
                    Err(_) => None,
                },
                None => None,
            },
        };
        let meta_path =
            write_ffmetadata_file(work_dir, track, opts, picture_b64.as_deref()).await?;
        args.push("-i".into());
        args.push(meta_path.to_string_lossy().into());
        metadata_file_index = Some(1); // 0 = audio, 1 = metadata file
    }

    args.push("-c:a".into());
    args.push(if copy_audio { "copy" } else { codec }.to_string());

    if !copy_audio && matches!(codec, "libmp3lame" | "aac" | "libopus") {
        let numeric = opts.bitrate.trim_end_matches(['k', 'K']);
        if numeric.parse::<u32>().is_ok() {
            args.push("-b:a".into());
            args.push(format!("{numeric}k"));
        }
    }
    if let Some(sr) = opts
        .sample_rate
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !copy_audio)
    {
        if let Some(hz) = parse_sample_rate_hz(sr) {
            let supported = ext != "opus" || matches!(hz, 8000 | 12000 | 16000 | 24000 | 48000);
            if supported {
                args.push("-ar".into());
                args.push(hz.to_string());
            } else {
                logger::warn(format!(
                    "Ignoring sample rate \"{sr}\": Opus supports only 8/12/16/24/48 kHz"
                ));
            }
        }
    }

    if let Some(idx) = metadata_file_index {
        args.push("-map_metadata".into());
        args.push(idx.to_string());
    } else if opts.embed_id3_tags {
        if ext != "opus" {
            args.push("-id3v2_version".into());
            args.push("3".into());
        }
        for (key, value) in effective_track_tags(track, opts) {
            args.push("-metadata".into());
            args.push(format!("{key}={value}"));
        }
    }

    args.push(out_path.to_string_lossy().into());
    Ok(args)
}

pub(super) fn build_ffmpeg_video_args(
    video_in: &Path,
    out_path: &Path,
    track: &Track,
    opts: &DownloadOptions,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-i".into(),
        video_in.to_string_lossy().into(),
    ];
    args.push("-c".into());
    args.push("copy".into());

    if opts.embed_id3_tags {
        for (key, value) in effective_track_tags(track, opts) {
            args.push("-metadata".into());
            args.push(format!("{key}={value}"));
        }
    }

    args.push(out_path.to_string_lossy().into());
    args
}

/// Case/separator-insensitive identity for a metadata key, so an override for
/// `ALBUMARTIST` also replaces an existing `album_artist` tag instead of
/// producing duplicates.
pub(super) fn tag_key_identity(key: &str) -> String {
    key.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub(super) fn merge_probed_tags(probe_json: &serde_json::Value) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut push_obj = |obj: Option<&serde_json::Map<String, serde_json::Value>>| {
        if let Some(map) = obj {
            for (key, value) in map {
                if let Some(value) = value.as_str() {
                    upsert_tag(&mut entries, key.clone(), value.to_string());
                }
            }
        }
    };
    // Read container/format tags first (MP3/M4A/FLAC/WAV), then let stream
    // tags (Opus/Ogg) take precedence when both exist.
    push_obj(
        probe_json
            .get("format")
            .and_then(|f| f.get("tags"))
            .and_then(|t| t.as_object()),
    );
    push_obj(
        probe_json
            .get("streams")
            .and_then(|s| s.get(0))
            .and_then(|s| s.get("tags"))
            .and_then(|t| t.as_object()),
    );
    entries
}

pub(super) fn is_line_continued(s: &str) -> bool {
    s.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

pub(super) fn parse_ffmetadata_tags(raw: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut current_key: Option<String> = None;
    let mut current_val = String::new();
    let mut in_section = false;

    for raw_line in raw.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(key) = current_key.take() {
            let continued = is_line_continued(line);
            let piece = if continued {
                &line[..line.len() - 1]
            } else {
                line
            };
            current_val.push('\n');
            current_val.push_str(&unescape_ffmetadata(piece));
            if continued {
                current_key = Some(key);
            } else {
                upsert_tag(&mut entries, key, std::mem::take(&mut current_val));
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = true;
            continue;
        }
        if in_section {
            continue;
        }
        if let Some(eq_idx) = find_unescaped_equals(line) {
            let key = unescape_ffmetadata(&line[..eq_idx]);
            let rest = &line[eq_idx + 1..];
            let continued = is_line_continued(rest);
            let piece = if continued {
                &rest[..rest.len() - 1]
            } else {
                rest
            };
            let val = unescape_ffmetadata(piece);
            if key.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") || key.trim().is_empty() {
                continue;
            }
            if continued {
                current_key = Some(key);
                current_val = val;
            } else {
                upsert_tag(&mut entries, key, val);
            }
        }
    }
    if let Some(key) = current_key {
        upsert_tag(&mut entries, key, current_val);
    }
    entries
}

pub(super) fn find_unescaped_equals(s: &str) -> Option<usize> {
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '=' {
            return Some(idx);
        }
    }
    None
}

pub(super) fn unescape_ffmetadata(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Probe metadata tags from an audio file using `ffprobe` if installed, or
/// falling back to the bundled `sonic-ffmpeg` sidecar (`-f ffmetadata -`).
pub async fn probe_audio_tags(app: &HostRef, path: &Path) -> AppResult<Vec<(String, String)>> {
    let path_str = path.to_string_lossy().to_string();
    if let Ok(probe) = tokio::process::Command::new("ffprobe")
        .stdin(std::process::Stdio::null())
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream_tags:format_tags",
            "-of",
            "json",
            &path_str,
        ])
        .output()
        .await
    {
        if probe.status.success() {
            if let Ok(probe_json) = serde_json::from_slice::<serde_json::Value>(&probe.stdout) {
                return Ok(merge_probed_tags(&probe_json));
            }
        }
    }

    let ffmpeg = app
        .resolve_binary("sonic-ffmpeg")
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let meta_out = tokio::process::Command::new(&ffmpeg)
        .stdin(std::process::Stdio::null())
        .args([
            "-nostdin",
            "-v",
            "error",
            "-i",
            &path_str,
            "-f",
            "ffmetadata",
            "-",
        ])
        .output()
        .await?;
    if !meta_out.status.success() {
        return Err(AppError::FfmpegFailed(
            String::from_utf8_lossy(&meta_out.stderr).trim().to_string(),
        ));
    }
    Ok(parse_ffmetadata_tags(&String::from_utf8_lossy(
        &meta_out.stdout,
    )))
}

/// Rewrite tags on an existing file using the same ffmetadata path as the
/// download pipeline, so Opus cover art survives the remux.
pub async fn retag_file(app: HostRef, path: PathBuf, tags: Vec<(String, String)>) -> AppResult<()> {
    if tags.is_empty() {
        return Ok(());
    }
    let ffmpeg = app
        .resolve_binary("sonic-ffmpeg")
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let path_str = path.to_string_lossy().to_string();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let original_perms = fs::metadata(&path).await.ok().map(|m| m.permissions());

    let existing = probe_audio_tags(&app, &path).await?;

    let overrides: std::collections::HashSet<String> =
        tags.iter().map(|(key, _)| tag_key_identity(key)).collect();
    let mut meta = String::from(";FFMETADATA1\n");
    for (key, value) in &existing {
        if overrides.contains(&tag_key_identity(key)) {
            continue;
        }
        meta.push_str(&format!(
            "{}={}\n",
            escape_ffmetadata_value(&normalize_tag_key(key)),
            escape_ffmetadata_value(value)
        ));
    }
    for (key, value) in &tags {
        meta.push_str(&format!(
            "{}={}\n",
            escape_ffmetadata_value(&normalize_tag_key(key)),
            escape_ffmetadata_value(value)
        ));
    }

    let is_opus = ext.eq_ignore_ascii_case(".opus");
    if is_opus {
        // Opus stores its cover in METADATA_BLOCK_PICTURE, which ffprobe does
        // not expose as a tag. Pull the attached picture back out and re-add
        // it to the ffmetadata file so the remux keeps the artwork.
        let cover = tokio::process::Command::new(&ffmpeg)
            .stdin(std::process::Stdio::null())
            .args([
                "-nostdin",
                "-v",
                "error",
                "-i",
                &path_str,
                "-map",
                "0:v:0",
                "-c",
                "copy",
                "-f",
                "image2pipe",
                "-",
            ])
            .output()
            .await;
        if let Ok(cover) = cover {
            if cover.status.success() && !cover.stdout.is_empty() {
                let mime = match sniff_image_ext(&cover.stdout) {
                    Some("png") => "image/png",
                    Some("webp") => "image/webp",
                    Some("gif") => "image/gif",
                    _ => "image/jpeg",
                };
                meta.push_str(&format!(
                    "METADATA_BLOCK_PICTURE={}\n",
                    escape_ffmetadata_value(&build_opus_picture_metadata(&cover.stdout, mime))
                ));
            }
        }
    }

    let work =
        tokio::task::spawn_blocking(|| tempfile::Builder::new().prefix("sonic-retag-").tempdir())
            .await
            .map_err(|e| AppError::Other(format!("Tempdir task join error: {e}")))?
            .map_err(AppError::from)?;
    let meta_path = work.path().join("tags.ffmetadata");
    fs::write(&meta_path, meta).await?;

    let parent = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let ext_owned = ext.clone();
    let out = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new()
            .prefix(".sonic-retag-")
            .suffix(&ext_owned)
            .tempfile_in(&parent)
    })
    .await
    .map_err(|e| AppError::Other(format!("Tempfile task join error: {e}")))?
    .map_err(AppError::from)?
    .into_temp_path();
    let out_path = out.to_string_lossy().to_string();
    let meta_str = meta_path.to_string_lossy().to_string();

    let mut args: Vec<String> = vec![
        "-nostdin".into(),
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        path_str,
        "-i".into(),
        meta_str,
        // Do not copy the source stream's tags: they would override the
        // replacement values from the ffmetadata input.
        "-map_metadata".into(),
        "-1".into(),
        "-map_metadata".into(),
        "1".into(),
    ];
    if ext.eq_ignore_ascii_case(".opus") {
        args.extend(["-map".into(), "0:a:0".into()]);
    } else {
        args.extend(["-map".into(), "0".into()]);
    }
    args.extend(["-c".into(), "copy".into(), out_path]);

    let result = tokio::process::Command::new(&ffmpeg)
        .stdin(std::process::Stdio::null())
        .args(&args)
        .output()
        .await?;
    if !result.status.success() {
        return Err(AppError::FfmpegFailed(
            String::from_utf8_lossy(&result.stderr).trim().to_string(),
        ));
    }
    let target_path = path.clone();
    tokio::task::spawn_blocking(move || out.persist(&target_path))
        .await
        .map_err(|e| AppError::Other(format!("Persist task join error: {e}")))?
        .map_err(|e| AppError::Io(e.to_string()))?;
    if let Some(perms) = original_perms {
        let _ = fs::set_permissions(&path, perms).await;
    }
    Ok(())
}
