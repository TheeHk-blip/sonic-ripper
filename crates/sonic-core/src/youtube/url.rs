use super::*;

pub fn looks_like_youtube_link(input: &str) -> bool {
    extract_youtube_id(input).is_some()
}

pub fn looks_like_url(input: &str) -> bool {
    match Url::parse(input.trim()) {
        Ok(u) => u.scheme() == "http" || u.scheme() == "https",
        Err(_) => false,
    }
}

pub(super) fn extract_youtube_playlist_id(input: &str) -> Option<String> {
    let parsed = Url::parse(input.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .trim_start_matches("m.");

    match host {
        "youtube.com" | "music.youtube.com" => {
            if parsed.path() == "/playlist" {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "list")
                    .map(|(_, v)| v.into_owned())
                    .filter(|id| !id.is_empty())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn looks_like_youtube_playlist(input: &str) -> bool {
    extract_youtube_playlist_id(input).is_some()
}

pub(super) fn extract_youtube_id(input: &str) -> Option<String> {
    let parsed = Url::parse(input.trim()).ok()?;
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .trim_start_matches("m.");

    match host {
        "youtu.be" => parsed
            .path_segments()?
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
        "youtube.com" | "music.youtube.com" => {
            if parsed.path() == "/watch" {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "v")
                    .map(|(_, v)| v.into_owned())
                    .filter(|id| !id.is_empty())
            } else if parsed.path().starts_with("/shorts/") || parsed.path().starts_with("/embed/")
            {
                parsed
                    .path_segments()?
                    .nth(1)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn is_youtube_video_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with("UC")
        && !id.starts_with("MPREb")
        && !id.starts_with("OLAK5uy")
        && !id.starts_with("PL")
}
