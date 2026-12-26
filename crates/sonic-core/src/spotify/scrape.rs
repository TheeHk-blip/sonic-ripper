use super::*;

pub async fn scrape_spotify(input: &str) -> AppResult<Option<ScrapedResult>> {
    let query = input.trim();

    if looks_like_spotify_link(query) {
        logger::info(format!("[Scrape Spotify]: {query}"));
        let result = scrape_spotify_url(query).await;
        match &result {
            Ok(Some(ScrapedResult::Track(track))) => {
                logger::info(format!(
                    "[Resolved]: found track \"{}\" by {}",
                    track.title, track.artist
                ));
            }
            Ok(Some(ScrapedResult::Playlist { tracks, .. })) => {
                logger::info(format!("[Resolved]: {} track(s)", tracks.len()));
                for t in tracks {
                    logger::info(format!("  Found track \"{}\" by {}", t.title, t.artist));
                }
            }
            Ok(None) => logger::warn(format!("No result for {query}")),
            Err(e) => logger::error(format!("Scrape failed: {e}")),
        }
        result
    } else {
        Ok(None)
    }
}

pub(super) async fn scrape_spotify_url(input_url: &str) -> AppResult<Option<ScrapedResult>> {
    let mut url = input_url.trim().to_string();

    if is_short_spotify_url(&url) {
        let c = http::client();
        if let Ok(res) = c.head(&url).send().await {
            url = res.url().to_string();
        }
    }

    let (entity_type, entity_id) = if let Some(caps) = URI_RE.captures(&url) {
        (caps[1].to_lowercase(), caps[2].to_string())
    } else if let Some(caps) = URL_RE.captures(&url) {
        (caps[1].to_lowercase(), caps[2].to_string())
    } else {
        (String::new(), String::new())
    };

    logger::info(format!("[Spotify Scraper] Processing entityType=\"{entity_type}\", entityId=\"{entity_id}\" from \"{url}\""));

    if entity_type.is_empty() || entity_id.is_empty() {
        return Ok(None);
    }

    let embed_url = format!("https://open.spotify.com/embed/{entity_type}/{entity_id}");
    let c = http::client();
    let embed_res = match c
        .get(&embed_url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return Ok(None),
    };
    let html = embed_res.text().await?;

    let caps = match NEXT_DATA_RE.captures(&html) {
        Some(c) => c,
        None => return Ok(None),
    };
    let next_data: Value = serde_json::from_str(&caps[1])?;
    let entity = match next_data.pointer("/props/pageProps/state/data/entity") {
        Some(e) => e,
        None => return Ok(None),
    };

    let anon_access_token = extract_access_token(&next_data).map(Arc::new);

    if entity_type == "track" {
        let title = decode_html(
            entity
                .get("name")
                .or_else(|| entity.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        );

        // Preferred path: Spotify has no dedicated single-track Pathfinder
        // query — a single is just a one-track album — so resolving via the
        // same getAlbum call used for full albums and picking the matching
        // track out of its list gets real album metadata (name/cover/year)
        // that the embed page's track entity mostly can't provide (see the
        // "Left blank rather than guessed" comment below). Falls through to
        // the existing embed-scraping logic on any failure.
        if !title.is_empty() {
            if let Some(album_id) = album_id_from_track_entity(entity) {
                match (anon_access_token.as_deref(), spotify_client_token()) {
                    (Some(token), Some(client_token)) => {
                        match resolve_album_via_pathfinder(&album_id, token, &client_token).await {
                            Some((_album_name, tracks)) => {
                                match pick_matching_track(tracks, &title) {
                                    Some(track) => {
                                        logger::info(format!(
                                            "[Spotify Scraper] resolved track via pathfinder \
                                             getAlbum (parent album {album_id})"
                                        ));
                                        return Ok(Some(ScrapedResult::Track(track)));
                                    }
                                    None => {
                                        logger::info(format!(
                                            "[Spotify Scraper] pathfinder getAlbum resolved parent \
                                             album {album_id} but no track matched \"{title}\" \
                                             unambiguously — falling back to embed path"
                                        ));
                                    }
                                }
                            }
                            None => {
                                logger::info(format!(
                                    "[Spotify Scraper] pathfinder getAlbum unavailable/failed for \
                                     parent album {album_id} — falling back to embed path"
                                ));
                            }
                        }
                    }
                    (None, _) => {
                        logger::info(
                            "[Spotify Scraper] pathfinder skipped: no anon access token extracted \
                             from embed page __NEXT_DATA__ — falling back to embed path"
                                .to_string(),
                        );
                    }
                    (_, None) => {
                        logger::info(
                            "[Spotify Scraper] pathfinder skipped: no client token set — \
                             falling back to embed path"
                                .to_string(),
                        );
                    }
                }
            } else {
                logger::info(
                    "[Spotify Scraper] pathfinder skipped: no album id found on track entity \
                     (tried /album/uri, /album/id) — falling back to embed path"
                        .to_string(),
                );
            }
        }

        let artist = if let Some(artists) = entity.get("artists").and_then(|v| v.as_array()) {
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
                .unwrap_or_else(|| "Unknown Artist".to_string())
        };
        let entity_album = decode_html(
            entity
                .pointer("/album/name")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        );
        let entity_cover = best_cover_url(entity);
        let entity_year = extract_release_year(entity);

        // Cover-only fallback: album and year aren't recoverable from the full page
        // (no __NEXT_DATA__, no og:description on it, confirmed by direct testing),
        let canonical_page_url = format!("https://open.spotify.com/{entity_type}/{entity_id}");
        let cover_url = if entity_cover.is_some() {
            entity_cover
        } else {
            fetch_track_page_fallback(&canonical_page_url)
                .await
                .cover_url
        };

        // Left blank rather than guessed: Spotify's embed schema doesn't carry album
        // data for most tracks, and defaulting to the track title is only right for singles
        let album = if entity_album.is_empty() {
            None
        } else {
            Some(entity_album)
        };
        let release_year = entity_year;
        let preview_url = entity
            .pointer("/audioPreview/url")
            .and_then(|v| v.as_str())
            .map(String::from);
        let duration = entity
            .get("duration")
            .and_then(|v| v.as_u64())
            .map(|ms| (ms as f64 / 1000.0).round() as u32);

        if title.is_empty() {
            return Ok(None);
        }

        return Ok(Some(ScrapedResult::Track(ScrapedTrackItem {
            title,
            artist,
            album,
            album_artist: None,
            duration,
            cover_url,
            preview_url,
            release_year,
        })));
    }

    // Playlist / album path
    let playlist_name = decode_html(
        entity
            .get("name")
            .or_else(|| entity.get("title"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Spotify Collection"),
    );

    // Preferred path for playlists: one paginated Pathfinder call instead of
    // one embed-page fetch per track. Falls through to the existing
    // embed+spclient path below if the token, client-token, or response shape aren't there
    if entity_type == "playlist" {
        match (anon_access_token.as_deref(), spotify_client_token()) {
            (Some(token), Some(client_token)) => {
                match resolve_playlist_via_pathfinder(&entity_id, token, &client_token).await {
                    Some(tracks) => {
                        logger::info(format!(
                            "[Spotify Scraper] resolved {} tracks via pathfinder fetchPlaylist",
                            tracks.len()
                        ));
                        return Ok(Some(ScrapedResult::Playlist {
                            playlist_name,
                            is_album: false,
                            tracks,
                        }));
                    }
                    None => {
                        logger::info(
                            "[Spotify Scraper] pathfinder fetchPlaylist unavailable/failed — \
                             falling back to embed+spclient path"
                                .to_string(),
                        );
                    }
                }
            }
            (None, _) => {
                logger::info(
                    "[Spotify Scraper] pathfinder skipped: no anon access token extracted \
                     from embed page __NEXT_DATA__ — falling back to embed+spclient path"
                        .to_string(),
                );
            }
            (_, None) => {
                logger::info(
                    "[Spotify Scraper] pathfinder skipped: no client token set (pass \
                     --spotify-client-token or paste one in Settings) — falling back to \
                     embed+spclient path"
                        .to_string(),
                );
            }
        }
    }

    if entity_type == "album" {
        // Preferred path: one paginated Pathfinder getAlbum call. Tried here,
        // before any of the embed-page-derived fallback data (year, cover)
        // below is computed, so a successful resolution never pays for the
        // resolve_album_year/og:image network calls it doesn't need —
        // parse_pathfinder_album_page already sets release_year/cover_url
        // per track from the Pathfinder response itself.
        match (anon_access_token.as_deref(), spotify_client_token()) {
            (Some(token), Some(client_token)) => {
                match resolve_album_via_pathfinder(&entity_id, token, &client_token).await {
                    Some((album_name, tracks)) => {
                        logger::info(format!(
                            "[Spotify Scraper] resolved {} tracks via pathfinder getAlbum",
                            tracks.len()
                        ));
                        return Ok(Some(ScrapedResult::Playlist {
                            playlist_name: album_name,
                            is_album: true,
                            tracks,
                        }));
                    }
                    None => {
                        logger::info(
                            "[Spotify Scraper] pathfinder getAlbum unavailable/failed — \
                             falling back to embed+page-fallback path"
                                .to_string(),
                        );
                    }
                }
            }
            (None, _) => {
                logger::info(
                    "[Spotify Scraper] pathfinder skipped: no anon access token extracted \
                     from embed page __NEXT_DATA__ — falling back to embed+page-fallback path"
                        .to_string(),
                );
            }
            (_, None) => {
                logger::info(
                    "[Spotify Scraper] pathfinder skipped: no client token set (pass \
                     --spotify-client-token or paste one in Settings) — falling back to \
                     embed+page-fallback path"
                        .to_string(),
                );
            }
        }
    }

    let raw_tracks = entity
        .get("trackList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let playlist_level_year = resolve_album_year(entity, &entity_type, &entity_id).await;

    let canonical_page_url = format!("https://open.spotify.com/{entity_type}/{entity_id}");
    // Shared cover — largest from coverArt / visualIdentity, else og:image
    let entity_cover_url = match best_cover_url(entity) {
        Some(u) => Some(u),
        None => fetch_page_og_image(&canonical_page_url).await,
    };

    if raw_tracks.is_empty() {
        return Ok(None);
    }

    if entity_type == "album" {
        // Same album-level artist extraction as the pathfinder path above,
        // `track_artists` already handles this exact embed schema shape
        // (`artists: [{name}]`) since the entity itself is the album here.
        let album_artist = track_artists(entity);
        let mut tracks = Vec::with_capacity(raw_tracks.len());
        for t in &raw_tracks {
            let t_title = decode_html(
                t.get("title")
                    .or_else(|| t.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown Track"),
            );
            let t_artist = if let Some(sub) = t.get("subtitle").and_then(|v| v.as_str()) {
                decode_html(sub)
            } else if let Some(artists) = t.get("artists").and_then(|v| v.as_array()) {
                decode_html(
                    &artists
                        .iter()
                        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(", "),
                )
            } else {
                "Unknown Artist".to_string()
            };
            let duration = t
                .get("duration")
                .and_then(|v| v.as_u64())
                .map(|ms| (ms as f64 / 1000.0).round() as u32);
            let preview_url = t
                .pointer("/audioPreview/url")
                .and_then(|v| v.as_str())
                .map(String::from);
            let cover_url = best_cover_url(t).or_else(|| entity_cover_url.clone());

            tracks.push(ScrapedTrackItem {
                title: t_title,
                artist: t_artist,
                album: Some(playlist_name.clone()),
                album_artist: album_artist.clone(),
                duration,
                cover_url,
                preview_url,
                release_year: playlist_level_year.clone(),
            });
        }

        return Ok(Some(ScrapedResult::Playlist {
            playlist_name,
            is_album: true,
            tracks,
        }));
    }

    let mut track_ids: Vec<Option<String>> = Vec::with_capacity(raw_tracks.len());
    for t in &raw_tracks {
        let track_id = track_id_from_entry(t);
        if track_id.is_none() {
            let t_title = decode_html(
                t.get("title")
                    .or_else(|| t.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown Track"),
            );
            logger::info(format!(
                "[Spotify Scraper] Playlist entry \"{t_title}\": could not extract a track id \
                 (no usable uri/id) — will fall back to playlist-level data for this entry"
            ));
        }
        track_ids.push(track_id);
    }

    if entity_type == "playlist" {
        if let Some(token) = anon_access_token.as_deref() {
            if let Some(all_ids) = fetch_playlist_track_ids_spclient(&entity_id, token).await {
                if all_ids.len() > track_ids.len() {
                    logger::info(format!(
                        "[Spotify Scraper] Embed had {} tracks; spclient reports {} — resolving all of them",
                        track_ids.len(),
                        all_ids.len()
                    ));
                    track_ids = all_ids;
                }
            }
        }
    }

    let semaphore = Arc::new(Semaphore::new(PLAYLIST_CONCURRENCY));
    let mut handles = Vec::with_capacity(track_ids.len());
    for (i, track_id) in track_ids.iter().cloned().enumerate() {
        let Some(id) = track_id else { continue };
        let sem = semaphore.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let resolved = resolve_track_as_single(&id).await;
            (i, resolved)
        }));
    }
    let mut single_resolved: Vec<Option<ScrapedTrackItem>> = vec![None; track_ids.len()];
    for handle in handles {
        if let Ok((i, item)) = handle.await {
            single_resolved[i] = item;
        }
    }

    let mut tracks = Vec::with_capacity(track_ids.len());
    for (i, _track_id) in track_ids.iter().enumerate() {
        let raw = raw_tracks.get(i);
        let single = single_resolved[i].take();

        let title = raw
            .and_then(|t| t.get("title").or_else(|| t.get("name")))
            .and_then(|v| v.as_str())
            .map(decode_html)
            .or_else(|| single.as_ref().map(|s| s.title.clone()))
            .unwrap_or_else(|| "Unknown Track".to_string());
        let artist = raw
            .and_then(|t| t.get("subtitle").and_then(|v| v.as_str()))
            .map(decode_html)
            .or_else(|| single.as_ref().map(|s| s.artist.clone()))
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let duration = raw
            .and_then(|t| t.get("duration"))
            .and_then(|v| v.as_u64())
            .map(|ms| (ms as f64 / 1000.0).round() as u32)
            .or_else(|| single.as_ref().and_then(|s| s.duration));
        let preview_url = raw
            .and_then(|t| t.pointer("/audioPreview/url"))
            .and_then(|v| v.as_str())
            .map(String::from)
            .or_else(|| single.as_ref().and_then(|s| s.preview_url.clone()));

        let album = single.as_ref().and_then(|s| s.album.clone());
        let cover_url = single
            .as_ref()
            .and_then(|s| s.cover_url.clone())
            .or_else(|| entity_cover_url.clone());
        let release_year = single
            .as_ref()
            .and_then(|s| s.release_year.clone())
            .or_else(|| playlist_level_year.clone());

        if single.is_none() {
            logger::info(format!(
                "[Spotify Scraper] Track {i} ({title}): per-track resolution failed — \
                 using playlist-level fallback for cover/year, album left blank"
            ));
        }

        tracks.push(ScrapedTrackItem {
            title,
            artist,
            album,
            album_artist: None,
            duration,
            cover_url,
            preview_url,
            release_year,
        });
    }

    if tracks.is_empty() {
        return Ok(None);
    }

    Ok(Some(ScrapedResult::Playlist {
        playlist_name,
        is_album: false,
        tracks,
    }))
}
