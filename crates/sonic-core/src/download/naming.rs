use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::fs;

use crate::error::{AppError, AppResult};
use crate::models::Track;

const MAX_COMPONENT_BYTES: usize = 200;

#[derive(Default)]
pub(super) struct OutputNames(Mutex<HashSet<String>>);

impl OutputNames {
    pub(super) fn claim(&self, dir: &Path, filename: &str) -> PathBuf {
        let mut claimed = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let first = dir.join(filename);
        if claimed.insert(first.to_string_lossy().to_lowercase()) {
            return first;
        }

        let as_path = Path::new(filename);
        let stem = as_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(filename);
        let ext = as_path.extension().and_then(|e| e.to_str());
        let mut n: u32 = 2;
        loop {
            let name = match ext {
                Some(ext) => format!("{stem} ({n}).{ext}"),
                None => format!("{stem} ({n})"),
            };
            let candidate = dir.join(name);
            if claimed.insert(candidate.to_string_lossy().to_lowercase()) {
                return candidate;
            }
            n += 1;
        }
    }
}

// `/music/Song.mp3` -> `/music/.Song.partial.mp3`. The real extension is kept
// at the end because ffmpeg picks the muxer from it.
pub(super) fn partial_path(out_path: &Path) -> PathBuf {
    let stem = out_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let ext = out_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("tmp");
    out_path.with_file_name(format!(".{stem}.partial.{ext}"))
}

pub(super) async fn finalize_output(partial: &Path, final_path: &Path) -> AppResult<()> {
    if let Err(e) = fs::rename(partial, final_path).await {
        let _ = fs::remove_file(partial).await;
        return Err(AppError::from(e));
    }
    Ok(())
}

pub(super) fn truncate_to_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(super) fn is_windows_reserved_name(s: &str) -> bool {
    let base = s.split('.').next().unwrap_or("").trim_end().to_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit()))
}

pub(super) fn clean_path_component(name: &str) -> Option<String> {
    let replaced: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    let trimmed = replaced.trim().trim_end_matches(['.', ' ']);
    let truncated = truncate_to_bytes(trimmed, MAX_COMPONENT_BYTES).trim_end_matches(['.', ' ']);
    if truncated.is_empty() || is_windows_reserved_name(truncated) {
        None
    } else {
        Some(truncated.to_string())
    }
}

pub(super) fn resolve_naming_template(pattern: &str) -> &str {
    match pattern {
        "number_artist_title" => "{trackNumber} - {artist} - {title}",
        "number_title" => "{trackNumber} - {title}",
        "artist_title" => "{artist} - {title}",
        "title_artist" => "{title} - {artist}",
        "title" => "{title}",
        other => other,
    }
}

pub(super) fn resolve_folder_naming_template(pattern: &str) -> &str {
    match pattern {
        "year_album" => "{year} - {album}",
        "album" => "{album}",
        _ => "{album} - {artist}",
    }
}

pub(super) fn render_folder_name(
    pattern: &str,
    album: &str,
    artist: &str,
    year: &str,
    default: &str,
) -> String {
    let template = resolve_folder_naming_template(pattern);

    let rendered = template
        .replace("{album}", album.trim())
        .replace("{artist}", artist.trim())
        .replace("{year}", year.trim());

    let mut clean_rendered = rendered;
    loop {
        let trimmed_once = clean_rendered.trim();
        let stripped = trimmed_once
            .trim_start_matches('-')
            .trim_start()
            .trim_end_matches('-')
            .trim_end();
        if stripped == trimmed_once {
            clean_rendered = trimmed_once.to_string();
            break;
        }
        clean_rendered = stripped.to_string();
    }

    if clean_rendered.is_empty() {
        sanitize_path_component(default, "Unknown Album")
    } else {
        sanitize_path_component(&clean_rendered, default)
    }
}

pub(super) fn render_filename(pattern: &str, track: &Track, extension: &str) -> String {
    let template = resolve_naming_template(pattern);
    let track_number = format!("{:02}", track.track_number);
    let rendered = template
        .replace("{artist}", &track.artist)
        .replace("{title}", &track.title)
        .replace("{album}", &track.album)
        .replace("{year}", &track.year)
        .replace("{trackNumber}", &track_number);

    let fallback = format!("{} - {}", track.artist, track.title);
    let base = sanitize_path_component(&rendered, &fallback);
    format!("{base}.{extension}")
}

pub(super) fn default_folder_naming_pattern() -> String {
    "album_artist".to_string()
}

pub fn compute_collection_display_name(
    playlist_name: &str,
    is_album: bool,
    folder_naming_pattern: &str,
    album_title: Option<&str>,
    album_artist: Option<&str>,
    year: Option<&str>,
) -> String {
    if is_album {
        let mut clean_playlist_name = playlist_name.trim().to_string();
        for prefix in &["Album - ", "album - ", "Playlist - ", "playlist - "] {
            if let Some(rest) = clean_playlist_name.strip_prefix(prefix) {
                clean_playlist_name = rest.trim().to_string();
                break;
            }
        }

        let resolved_album_title = album_title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(clean_playlist_name);

        let resolved_album_artist = album_artist
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_default()
            .to_string();

        let resolved_year = year
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_default()
            .to_string();

        render_folder_name(
            folder_naming_pattern,
            &resolved_album_title,
            &resolved_album_artist,
            &resolved_year,
            &resolved_album_title,
        )
    } else {
        let mut clean_name = playlist_name.trim().to_string();
        if clean_name.starts_with("Playlist - ") || clean_name.starts_with("playlist - ") {
            clean_name = clean_name[11..].trim().to_string();
        }
        clean_name
    }
}

pub(super) fn sanitize_path_component(name: &str, default: &str) -> String {
    clean_path_component(name)
        .or_else(|| clean_path_component(default))
        .unwrap_or_else(|| "untitled".to_string())
}
