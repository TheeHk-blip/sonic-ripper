use super::*;

pub(super) async fn fetch_pathfinder_playlist_page(
    playlist_uri: &str,
    offset: u32,
    limit: u32,
    access_token: &str,
    client_token: &str,
) -> Option<Value> {
    let c = http::client();
    let body = serde_json::json!({
        "variables": {
            "uri": playlist_uri,
            "offset": offset,
            "limit": limit,
            "enableWatchFeedEntrypoint": true,
            "includeEpisodeContentRatingsV2": true
        },
        "operationName": "fetchPlaylist",
        "extensions": {
            "persistedQuery": {
                "version": 1,
                "sha256Hash": pathfinder_hash()
            }
        }
    });

    let res = c
        .post("https://api-partner.spotify.com/pathfinder/v2/query")
        .header("authorization", format!("Bearer {access_token}"))
        .header("client-token", client_token)
        .header("accept", "application/json")
        .header("content-type", "application/json;charset=UTF-8")
        .header("app-platform", "WebPlayer")
        .json(&body)
        .send()
        .await
        .ok()?;

    if !res.status().is_success() {
        logger::warn(format!(
            "[Spotify Scraper] pathfinder fetchPlaylist HTTP {} (offset {offset})",
            res.status()
        ));
        return None;
    }
    match res.json::<Value>().await {
        Ok(v) => Some(v),
        Err(e) => {
            logger::warn(format!(
                "[Spotify Scraper] pathfinder fetchPlaylist: bad JSON: {e}"
            ));
            None
        }
    }
}

pub(super) struct PathfinderPage {
    pub(super) total_count: u32,
    pub(super) raw_items_len: usize,
    pub(super) tracks: Vec<ScrapedTrackItem>,
}

pub(super) fn parse_pathfinder_playlist_page(page: &Value) -> Option<PathfinderPage> {
    let content = page.pointer("/data/playlistV2/content")?;
    let total_count = content
        .get("totalCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let items = content.get("items")?.as_array()?;
    let raw_items_len = items.len();

    let mut tracks = Vec::with_capacity(items.len());
    for item in items {
        let Some(data) = item.pointer("/itemV2/data") else {
            continue;
        };

        if data.get("__typename").and_then(|v| v.as_str()) != Some("Track") {
            continue;
        }

        let title = data
            .get("name")
            .and_then(|v| v.as_str())
            .map(decode_html)
            .unwrap_or_else(|| "Unknown Track".to_string());
        let artist = track_artists(data).unwrap_or_else(|| "Unknown Artist".to_string());
        let album = data
            .pointer("/albumOfTrack/name")
            .and_then(|v| v.as_str())
            .map(decode_html);
        let duration = data
            .pointer("/trackDuration/totalMilliseconds")
            .and_then(|v| v.as_u64())
            .map(|ms| (ms as f64 / 1000.0).round() as u32);
        let cover_url = best_cover_url(data);
        let release_year = extract_release_year(data);

        tracks.push(ScrapedTrackItem {
            title,
            artist,
            album,
            album_artist: None,
            duration,
            cover_url,
            preview_url: None,
            release_year,
        });
    }

    Some(PathfinderPage {
        total_count,
        raw_items_len,
        tracks,
    })
}

pub(super) async fn resolve_playlist_via_pathfinder(
    entity_id: &str,
    access_token: &str,
    client_token: &str,
) -> Option<Vec<ScrapedTrackItem>> {
    let playlist_uri = format!("spotify:playlist:{entity_id}");
    let first_page = fetch_pathfinder_playlist_page(
        &playlist_uri,
        0,
        PATHFINDER_PAGE_SIZE,
        access_token,
        client_token,
    )
    .await?;
    let first_parsed = parse_pathfinder_playlist_page(&first_page)?;
    let total_count = first_parsed.total_count;
    let first_raw_len = first_parsed.raw_items_len;
    let mut tracks = first_parsed.tracks;
    logger::info(format!(
        "[Spotify Scraper] pathfinder page 0: +{} tracks ({}/{})",
        tracks.len(),
        tracks.len(),
        total_count
    ));

    if PATHFINDER_PAGE_SIZE < total_count && first_raw_len > 0 {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut handles = Vec::new();
        for page_num in 1..PATHFINDER_MAX_PAGES {
            let offset = page_num * PATHFINDER_PAGE_SIZE;
            if offset >= total_count {
                break;
            }
            let sem = sem.clone();
            let uri = playlist_uri.clone();
            let access = access_token.to_string();
            let client = client_token.to_string();
            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let page = fetch_pathfinder_playlist_page(
                    &uri,
                    offset,
                    PATHFINDER_PAGE_SIZE,
                    &access,
                    &client,
                )
                .await?;
                parse_pathfinder_playlist_page(&page).map(|p| (page_num, p))
            }));
        }
        for handle in handles {
            if let Ok(Some((page_num, parsed))) = handle.await {
                let got = parsed.tracks.len();
                tracks.extend(parsed.tracks);
                logger::info(format!(
                    "[Spotify Scraper] pathfinder page {page_num}: +{got} tracks ({}/{})",
                    tracks.len(),
                    total_count
                ));
            }
        }
    }

    if tracks.is_empty() {
        None
    } else {
        Some(tracks)
    }
}

pub(super) async fn fetch_pathfinder_album_page(
    album_uri: &str,
    offset: u32,
    limit: u32,
    access_token: &str,
    client_token: &str,
) -> Option<Value> {
    let c = http::client();
    let body = serde_json::json!({
        "variables": {
            "uri": album_uri,
            "locale": "",
            "offset": offset,
            "limit": limit
        },
        "operationName": "getAlbum",
        "extensions": {
            "persistedQuery": {
                "version": 1,
                "sha256Hash": get_album_hash()
            }
        }
    });

    let res = c
        .post("https://api-partner.spotify.com/pathfinder/v2/query")
        .header("authorization", format!("Bearer {access_token}"))
        .header("client-token", client_token)
        .header("accept", "application/json")
        .header("content-type", "application/json;charset=UTF-8")
        .header("app-platform", "WebPlayer")
        .json(&body)
        .send()
        .await
        .ok()?;

    if !res.status().is_success() {
        logger::warn(format!(
            "[Spotify Scraper] pathfinder getAlbum HTTP {} (offset {offset})",
            res.status()
        ));
        return None;
    }
    match res.json::<Value>().await {
        Ok(v) => Some(v),
        Err(e) => {
            logger::warn(format!(
                "[Spotify Scraper] pathfinder getAlbum: bad JSON: {e}"
            ));
            None
        }
    }
}

pub(super) struct PathfinderAlbumPage {
    pub(super) album_name: Option<String>,
    pub(super) total_count: u32,
    pub(super) tracks: Vec<ScrapedTrackItem>,
}

pub(super) fn parse_pathfinder_album_page(page: &Value) -> Option<PathfinderAlbumPage> {
    // "/data/albumUnion" confirmed via a real captured response;
    // the others are kept as fallbacks in case Spotify varies this by
    // album/region/client version.
    const CANDIDATE_ROOTS: &[&str] = &[
        "/data/albumUnion",
        "/data/albumUnionV2",
        "/data/album",
        "/data/albumV2",
    ];

    let mut container = None;
    for path in CANDIDATE_ROOTS {
        if let Some(c) = page.pointer(path) {
            logger::info(format!(
                "[Spotify Scraper] pathfinder getAlbum: matched root {path}"
            ));
            container = Some(c);
            break;
        }
    }
    let Some(container) = container else {
        if let Some(data) = page.get("data") {
            if let Some(obj) = data.as_object() {
                logger::info(format!(
                    "[Spotify Scraper] pathfinder getAlbum: none of {:?} matched; \
                     top-level keys under /data were: {:?}",
                    CANDIDATE_ROOTS,
                    obj.keys().collect::<Vec<_>>()
                ));
            }
        } else {
            logger::info(format!(
                "[Spotify Scraper] pathfinder getAlbum: response had no /data at all — \
                 raw response: {page}"
            ));
        }
        return None;
    };

    let album_name = container
        .get("name")
        .and_then(|v| v.as_str())
        .map(decode_html);
    let album_cover = best_cover_url(container);
    let album_year = extract_release_year(container);
    let album_artist = track_artists(container);

    // Track list container: try a couple of plausible keys/shapes.
    let tracks_container = container
        .get("tracksV2")
        .or_else(|| container.get("tracks"));
    let Some(tracks_container) = tracks_container else {
        logger::info(format!(
            "[Spotify Scraper] pathfinder getAlbum: matched album root but no tracks/tracksV2 \
             key — album-level keys were: {:?}",
            container.as_object().map(|o| o.keys().collect::<Vec<_>>())
        ));
        return None;
    };

    let total_count = tracks_container
        .get("totalCount")
        .or_else(|| tracks_container.get("total"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let items = tracks_container
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut tracks = Vec::with_capacity(items.len());
    for item in &items {
        // Some Pathfinder list shapes wrap the real object under a "track"
        // (or "itemV2"/"data") key; fall back to the item itself if not.
        let data = item
            .get("track")
            .or_else(|| item.pointer("/itemV2/data"))
            .unwrap_or(item);

        let title = data
            .get("name")
            .and_then(|v| v.as_str())
            .map(decode_html)
            .unwrap_or_else(|| "Unknown Track".to_string());
        let artist = track_artists(data).unwrap_or_else(|| "Unknown Artist".to_string());

        let duration = data
            .pointer("/duration/totalMilliseconds")
            .or_else(|| data.pointer("/trackDuration/totalMilliseconds"))
            .and_then(|v| v.as_u64())
            .or_else(|| data.get("durationMs").and_then(|v| v.as_u64()))
            .or_else(|| data.get("duration_ms").and_then(|v| v.as_u64()))
            .or_else(|| item.get("duration_ms").and_then(|v| v.as_u64()))
            .map(|ms| (ms as f64 / 1000.0).round() as u32);

        let cover_url = best_cover_url(data).or_else(|| album_cover.clone());

        tracks.push(ScrapedTrackItem {
            title,
            artist,
            album: album_name.clone(),
            album_artist: album_artist.clone(),
            duration,
            cover_url,
            preview_url: None,
            release_year: album_year.clone(),
        });
    }

    Some(PathfinderAlbumPage {
        album_name,
        total_count,
        tracks,
    })
}

pub(super) async fn resolve_album_via_pathfinder(
    entity_id: &str,
    access_token: &str,
    client_token: &str,
) -> Option<(String, Vec<ScrapedTrackItem>)> {
    let album_uri = format!("spotify:album:{entity_id}");
    let first_page = fetch_pathfinder_album_page(
        &album_uri,
        0,
        PATHFINDER_PAGE_SIZE,
        access_token,
        client_token,
    )
    .await?;
    let first_parsed = parse_pathfinder_album_page(&first_page)?;
    let album_name = first_parsed.album_name;
    let total_count = first_parsed.total_count;
    let mut tracks = first_parsed.tracks;
    let first_got = tracks.len() as u32;
    logger::info(format!(
        "[Spotify Scraper] pathfinder getAlbum page 0: +{first_got} tracks ({}/{})",
        tracks.len(),
        total_count
    ));

    if PATHFINDER_PAGE_SIZE < total_count && first_got > 0 {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut handles = Vec::new();
        for page_num in 1..PATHFINDER_MAX_PAGES {
            let offset = page_num * PATHFINDER_PAGE_SIZE;
            if offset >= total_count {
                break;
            }
            let sem = sem.clone();
            let uri = album_uri.clone();
            let access = access_token.to_string();
            let client = client_token.to_string();
            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let page = fetch_pathfinder_album_page(
                    &uri,
                    offset,
                    PATHFINDER_PAGE_SIZE,
                    &access,
                    &client,
                )
                .await?;
                parse_pathfinder_album_page(&page).map(|p| (page_num, p))
            }));
        }
        for handle in handles {
            if let Ok(Some((page_num, parsed))) = handle.await {
                let got = parsed.tracks.len();
                tracks.extend(parsed.tracks);
                logger::info(format!(
                    "[Spotify Scraper] pathfinder getAlbum page {page_num}: +{got} tracks ({}/{})",
                    tracks.len(),
                    total_count
                ));
            }
        }
    }

    if tracks.is_empty() {
        None
    } else {
        Some((
            album_name.unwrap_or_else(|| "Unknown Album".to_string()),
            tracks,
        ))
    }
}
