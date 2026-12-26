use super::*;

pub(super) fn extract_release_year(entity: &Value) -> Option<String> {
    let candidates: Vec<Option<&Value>> = vec![
        entity.pointer("/releaseDate/isoString"),
        entity.pointer("/releaseDate/year"),
        entity.get("releaseDate"),
        entity.pointer("/album/releaseDate/isoString"),
        entity.pointer("/album/releaseDate/year"),
        entity.pointer("/album/releaseDate"),
        entity.pointer("/album/date"),
        entity.pointer("/albumOfTrack/date/isoString"),
        entity.pointer("/albumOfTrack/date"),
        entity.get("date"),
        entity.get("year"),
    ];

    for c in candidates.into_iter().flatten() {
        if c.is_null() {
            continue;
        }
        if let Some(n) = c.as_object() {
            if let Some(y) = n.get("year") {
                let y_str = if let Some(s) = y.as_str() {
                    s.to_string()
                } else if y.is_number() {
                    y.to_string()
                } else {
                    String::new()
                };
                if y_str.len() == 4 && y_str.chars().all(|c| c.is_ascii_digit()) {
                    return Some(y_str);
                }
            }
            if let Some(iso) = n.get("isoString").and_then(|v| v.as_str()) {
                if let Some(m) = YEAR_RE.find(iso) {
                    return Some(m.as_str().to_string());
                }
            }
            continue;
        }
        let s = if let Some(raw) = c.as_str() {
            raw.to_string()
        } else {
            c.to_string()
        };
        if let Some(m) = YEAR_RE.find(&s) {
            return Some(m.as_str().to_string());
        }
    }
    None
}

pub(super) fn best_cover_url(entity: &Value) -> Option<String> {
    let mut candidates: Vec<(u64, String)> = Vec::new();

    let mut push_source = |src: &Value| {
        let url = match src.get("url").and_then(|v| v.as_str()) {
            Some(u) if !u.is_empty() => u.to_string(),
            _ => return,
        };
        let dim = src
            .get("width")
            .or_else(|| src.get("maxWidth"))
            .or_else(|| src.get("height"))
            .or_else(|| src.get("maxHeight"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0);
        candidates.push((dim, url));
    };

    if let Some(sources) = entity
        .pointer("/coverArt/sources")
        .and_then(|v| v.as_array())
    {
        for s in sources {
            push_source(s);
        }
    }
    if let Some(images) = entity
        .pointer("/visualIdentity/image")
        .and_then(|v| v.as_array())
    {
        for s in images {
            push_source(s);
        }
    }
    // Nested album cover
    if let Some(sources) = entity
        .pointer("/album/coverArt/sources")
        .and_then(|v| v.as_array())
    {
        for s in sources {
            push_source(s);
        }
    }
    // Pathfinder ("albumOfTrack") schema, e.g. fetchPlaylist's itemV2.data.albumOfTrack
    if let Some(sources) = entity
        .pointer("/albumOfTrack/coverArt/sources")
        .and_then(|v| v.as_array())
    {
        for s in sources {
            push_source(s);
        }
    }

    candidates
        .into_iter()
        .max_by_key(|(dim, _)| *dim)
        .map(|(_, url)| url)
}

pub(super) struct TrackPageFallback {
    pub(super) cover_url: Option<String>,
}

pub(super) async fn fetch_track_page_fallback(track_url: &str) -> TrackPageFallback {
    let empty = TrackPageFallback { cover_url: None };
    let c = http::client();
    let res = match c
        .get(track_url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return empty,
    };
    let html = match res.text().await {
        Ok(h) => h,
        Err(_) => return empty,
    };
    TrackPageFallback {
        cover_url: OG_IMAGE_RE.captures(&html).map(|c| decode_html(&c[1])),
    }
}

pub(super) async fn fetch_album_page_fallback(album_url: &str) -> (Option<String>, Option<String>) {
    let c = http::client();
    let res = match c.get(album_url).send().await {
        Ok(r) if r.status().is_success() => r,
        _ => return (None, None),
    };
    let html = match res.text().await {
        Ok(h) => h,
        Err(_) => return (None, None),
    };

    let mut year = MUSIC_DATE_RE
        .captures(&html)
        .and_then(|c| YEAR_RE.find(&c[1]).map(|m| m.as_str().to_string()));

    if year.is_none() {
        let title = OG_TITLE_RE
            .captures(&html)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let desc = OG_DESC_RE
            .captures(&html)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let blob = format!("{title} {desc}");
        year = YEAR_RE.find(&blob).map(|m| m.as_str().to_string());
    }

    let cover_url = OG_IMAGE_RE.captures(&html).map(|c| decode_html(&c[1]));
    (year, cover_url)
}

pub(super) async fn fetch_page_og_image(url: &str) -> Option<String> {
    let c = http::client();
    let res = c.get(url).send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    let html = res.text().await.ok()?;
    OG_IMAGE_RE.captures(&html).map(|c| decode_html(&c[1]))
}

pub(super) const PLAYLIST_CONCURRENCY: usize = 4;

// Artist name(s) from either the embed schema (`artists: [{name}]`) or the
// Pathfinder schema (`artists: {items: [{profile: {name}}]}`).
pub(super) fn track_artists(data: &Value) -> Option<String> {
    if let Some(items) = data.pointer("/artists/items").and_then(|v| v.as_array()) {
        let names: Vec<&str> = items
            .iter()
            .filter_map(|a| a.pointer("/profile/name").and_then(|v| v.as_str()))
            .collect();
        if !names.is_empty() {
            return Some(decode_html(&names.join(", ")));
        }
    }
    if let Some(arr) = data.get("artists").and_then(|v| v.as_array()) {
        let names: Vec<&str> = arr
            .iter()
            .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
            .collect();
        if !names.is_empty() {
            return Some(decode_html(&names.join(", ")));
        }
    }
    None
}

pub(super) fn track_id_from_entry(t: &Value) -> Option<String> {
    if let Some(uri) = t.get("uri").and_then(|v| v.as_str()) {
        let id = uri.rsplit(':').next().unwrap_or("");
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(id.to_string());
        }
    }
    t.get("id").and_then(|v| v.as_str()).map(String::from)
}

pub(super) fn album_id_from_track_entity(entity: &Value) -> Option<String> {
    if let Some(uri) = entity.pointer("/album/uri").and_then(|v| v.as_str()) {
        let id = uri.rsplit(':').next().unwrap_or("");
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(id.to_string());
        }
    }
    entity
        .pointer("/album/id")
        .and_then(|v| v.as_str())
        .map(String::from)
}

// Picks the track matching `wanted_title` out of a Pathfinder-resolved
// album's track list. Exact (case/whitespace-insensitive) title match wins;
// if nothing matches but the album has exactly one track — the genuine
// "single" case — that lone track is trusted rather than left unmatched,
// since minor formatting drift (e.g. featured-artist punctuation) between
// the embed page's title and Pathfinder's is more likely than a wrong album.
// Anything more ambiguous than that returns None so the caller can fall
// back to the embed path instead of guessing.
pub(super) fn pick_matching_track(
    tracks: Vec<ScrapedTrackItem>,
    wanted_title: &str,
) -> Option<ScrapedTrackItem> {
    let wanted = wanted_title.trim().to_lowercase();
    if let Some(pos) = tracks
        .iter()
        .position(|t| t.title.trim().to_lowercase() == wanted)
    {
        let mut tracks = tracks;
        return Some(tracks.remove(pos));
    }
    if tracks.len() == 1 {
        let mut tracks = tracks;
        return Some(tracks.remove(0));
    }
    None
}

pub(super) async fn resolve_track_as_single(track_id: &str) -> Option<ScrapedTrackItem> {
    let mut title = String::new();
    let mut artist = String::new();
    let mut album: Option<String> = None;
    let mut cover_url: Option<String> = None;
    let mut release_year: Option<String> = None;
    let mut duration: Option<u32> = None;
    let mut preview_url: Option<String> = None;

    let embed_url = format!("https://open.spotify.com/embed/track/{track_id}");
    {
        let c = http::client();
        match c
            .get(&embed_url)
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
        {
            Ok(res) if res.status().is_success() => {
                if let Ok(html) = res.text().await {
                    if let Some(caps) = NEXT_DATA_RE.captures(&html) {
                        if let Ok(next_data) = serde_json::from_str::<Value>(&caps[1]) {
                            if let Some(entity) =
                                next_data.pointer("/props/pageProps/state/data/entity")
                            {
                                title = decode_html(
                                    entity
                                        .get("name")
                                        .or_else(|| entity.get("title"))
                                        .and_then(|v| v.as_str())
                                        .unwrap_or(""),
                                );
                                artist = if let Some(artists) =
                                    entity.get("artists").and_then(|v| v.as_array())
                                {
                                    decode_html(
                                        &artists
                                            .iter()
                                            .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                                            .collect::<Vec<_>>()
                                            .join(", "),
                                    )
                                } else {
                                    entity
                                        .get("artist")
                                        .or_else(|| entity.get("subtitle"))
                                        .and_then(|v| v.as_str())
                                        .map(decode_html)
                                        .unwrap_or_default()
                                };
                                // Spotify's embed schema doesn't carry album data at
                                // all for most tracks (confirmed by direct testing) —
                                // this extraction is kept in case that ever changes,
                                // but there's no further fallback for it: it's left
                                // blank rather than guessed.
                                album = entity
                                    .pointer("/album/name")
                                    .and_then(|v| v.as_str())
                                    .map(decode_html)
                                    .filter(|s| !s.is_empty());
                                cover_url = best_cover_url(entity);
                                release_year = extract_release_year(entity);
                                duration = entity
                                    .get("duration")
                                    .and_then(|v| v.as_u64())
                                    .map(|ms| (ms as f64 / 1000.0).round() as u32);
                                preview_url = entity
                                    .pointer("/audioPreview/url")
                                    .and_then(|v| v.as_str())
                                    .map(String::from);
                            }
                        }
                    }
                }
            }
            Ok(res) => {
                logger::warn(format!(
                    "[Spotify Scraper] single track embed fetch ({track_id}) HTTP {}",
                    res.status()
                ));
            }
            Err(e) => {
                logger::warn(format!(
                    "[Spotify Scraper] single track embed fetch ({track_id}) request error: {e}"
                ));
            }
        }
    }

    if cover_url.is_none() {
        let open_url = format!("https://open.spotify.com/track/{track_id}");
        cover_url = fetch_track_page_fallback(&open_url).await.cover_url;
    }

    if title.is_empty() {
        return None;
    }

    Some(ScrapedTrackItem {
        title,
        artist: if artist.is_empty() {
            "Unknown Artist".to_string()
        } else {
            artist
        },
        album,
        album_artist: None,
        duration,
        cover_url,
        preview_url,
        release_year,
    })
}

pub async fn resolve_album_year(
    entity: &Value,
    entity_type: &str,
    entity_id: &str,
) -> Option<String> {
    if let Some(y) = extract_release_year(entity) {
        return Some(y);
    }
    if entity_type != "album" || entity_id.is_empty() {
        return None;
    }

    let open_album_url = format!("https://open.spotify.com/album/{entity_id}");
    let (year, _cover) = fetch_album_page_fallback(&open_album_url).await;
    if let Some(y) = year {
        logger::info(format!(
            "[Spotify Scraper] Album year recovered via page fallback: {y}"
        ));
        return Some(y);
    }

    if let Some(track_list) = entity.get("trackList").and_then(|v| v.as_array()) {
        if let Some(first) = track_list.first() {
            let track_uri = first
                .get("uri")
                .and_then(|v| v.as_str())
                .or_else(|| first.get("id").and_then(|v| v.as_str()));
            if let Some(uri) = track_uri {
                let track_id = uri.rsplit(':').next().unwrap_or("");
                if !track_id.is_empty() && track_id.chars().all(|c| c.is_ascii_alphanumeric()) {
                    let embed_url = format!("https://open.spotify.com/embed/track/{track_id}");
                    {
                        let c = http::client();
                        if let Ok(res) = c
                            .get(&embed_url)
                            .header("Accept-Language", "en-US,en;q=0.9")
                            .send()
                            .await
                        {
                            if res.status().is_success() {
                                if let Ok(html) = res.text().await {
                                    if let Some(caps) = NEXT_DATA_RE.captures(&html) {
                                        if let Ok(next_data) =
                                            serde_json::from_str::<Value>(&caps[1])
                                        {
                                            let track_entity = next_data
                                                .pointer("/props/pageProps/state/data/entity");
                                            if let Some(te) = track_entity {
                                                if let Some(y) = extract_release_year(te) {
                                                    logger::info(format!(
                                                        "[Spotify Scraper] Album year inherited from first track embed: {y}"
                                                    ));
                                                    return Some(y);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    None
}

// Pull the anonymous access token Spotify embeds in `__NEXT_DATA__`.
// Used to call spclient for full playlist track lists (>~100 tracks).
pub(super) fn extract_access_token(next_data: &Value) -> Option<String> {
    const PATHS: &[&str] = &[
        "/props/pageProps/state/settings/session/accessToken",
        "/props/pageProps/settings/session/accessToken",
        "/props/pageProps/session/accessToken",
    ];
    for path in PATHS {
        if let Some(token) = next_data.pointer(path).and_then(|v| v.as_str()) {
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    None
}

// Full ordered track IDs for a playlist via spclient (no 100-track cap).
pub(super) async fn fetch_playlist_track_ids_spclient(
    playlist_id: &str,
    token: &str,
) -> Option<Vec<Option<String>>> {
    let c = http::client();
    let url = format!("https://spclient.wg.spotify.com/playlist/v2/playlist/{playlist_id}");
    let res = c
        .get(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .send()
        .await
        .ok()?;
    if !res.status().is_success() {
        logger::warn(format!(
            "[Spotify Scraper] spclient playlist fetch HTTP {}",
            res.status()
        ));
        return None;
    }
    let data: Value = res.json().await.ok()?;
    let items = data.pointer("/contents/items")?.as_array()?;
    let mut ids = Vec::with_capacity(items.len());
    let mut has_any = false;
    for item in items {
        let uri = item.get("uri").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(id) = uri
            .strip_prefix("spotify:track:")
            .filter(|id| !id.is_empty())
        {
            ids.push(Some(id.to_string()));
            has_any = true;
        } else {
            ids.push(None);
        }
    }
    if !has_any {
        None
    } else {
        Some(ids)
    }
}
