use super::*;

pub(super) async fn artist_browse_id(
    client: &YtmClient,
    artist: &str,
) -> AppResult<(String, String)> {
    let data = client
        .api("search", serde_json::json!({ "query": artist }))
        .await?;
    let mut nodes = Vec::new();
    walk_dicts(&data, &mut nodes);
    let want_norm = normkey(artist, "");
    let mut cards: Vec<(String, Vec<String>)> = Vec::new();

    for node in nodes {
        let Some(card) = node.get("musicCardShelfRenderer") else {
            continue;
        };
        let title = flatten_text(card.get("title")).trim().to_string();
        let card_norm = normkey(&title, "");
        if card_norm != want_norm && !card_norm.contains(&want_norm) {
            continue;
        }
        let mut inner_nodes = Vec::new();
        walk_dicts(card, &mut inner_nodes);
        let mut bids = Vec::new();
        for inner in inner_nodes {
            if let Some(bid) = inner
                .get("browseEndpoint")
                .and_then(|be| be.get("browseId"))
                .and_then(Value::as_str)
            {
                if (bid.starts_with("UC") || bid.starts_with("MPREb"))
                    && !bids.iter().any(|b| b == bid)
                {
                    bids.push(bid.to_string());
                }
            }
        }
        cards.push((title, bids));
    }

    for (title, bids) in &cards {
        if let Some(uc) = bids.iter().find(|b| b.starts_with("UC")) {
            return Ok((uc.clone(), title.clone()));
        }
    }
    if let Some((title, bids)) = cards.first() {
        if let Some(first) = bids.first() {
            return Ok((first.clone(), title.clone()));
        }
    }
    Err(AppError::Other(format!(
        "No YouTube Music artist card found for '{artist}'"
    )))
}

pub(super) async fn fetch_continuation(
    client: &YtmClient,
    next: &NextPage,
    label: &str,
) -> AppResult<Value> {
    let body_res = client
        .api("browse", serde_json::json!({ "continuation": next.token }))
        .await;
    match &body_res {
        Ok(page) if has_continuation_payload(page) => return body_res,
        Ok(_) => log_warn(format!(
            "{label}: body-style continuation returned no continuation payload (legacy={})",
            next.legacy
        )),
        Err(e) => log_warn(format!("{label}: body-style continuation failed: {e:?}")),
    }
    let encoded: String = url::form_urlencoded::byte_serialize(next.token.as_bytes()).collect();
    let query = format!("&ctoken={encoded}&continuation={encoded}&type=next");
    match client.api_q("browse", serde_json::json!({}), &query).await {
        Ok(page) => {
            log_detail(format!("[Catalog] {label}: query-style continuation used"));
            Ok(page)
        }
        Err(e) => {
            log_warn(format!("{label}: query-style continuation failed: {e:?}"));
            body_res.or(Err(e))
        }
    }
}

pub(super) async fn release_entries_chain(
    client: &YtmClient,
    first_page: &Value,
    artist: &str,
    default_kind: &str,
    label: &str,
) -> AppResult<Vec<(String, YtmReleaseEntry)>> {
    let mut page_no = 1usize;
    let mut entries = extract_releases_labeled(
        first_page,
        artist,
        default_kind,
        &format!("{label} p{page_no}"),
    );
    let mut seen = HashSet::new();
    let mut next = next_page(first_page);
    let mut exit = "no further continuation token";
    while let Some(n) = next.take() {
        if page_no >= MAX_CONTINUATION_PAGES {
            exit = "page cap reached";
            break;
        }
        if !seen.insert(n.token.clone()) {
            exit = "repeated token";
            break;
        }
        page_no += 1;
        let page_label = format!("{label} p{page_no}");
        let page = match fetch_continuation(client, &n, &page_label).await {
            Ok(p) => p,
            Err(e) => {
                log_warn(format!(
                    "{page_label}: continuation failed, keeping {} tile(s) so far: {e:?}",
                    entries.len()
                ));
                exit = "request error";
                break;
            }
        };
        entries.extend(extract_releases_labeled(
            &page,
            artist,
            default_kind,
            &page_label,
        ));
        next = next_page(&page);
    }
    log_detail(format!(
        "[Catalog] {label}: {page_no} page(s), {} tile(s) kept, stopped: {exit}",
        entries.len()
    ));
    Ok(entries)
}

pub(super) async fn song_entries_chain(
    client: &YtmClient,
    first_page: Value,
    artist: &str,
) -> AppResult<Vec<SongTuple>> {
    let mut page_no = 1usize;
    let mut entries = extract_songs(&first_page, artist);
    log_detail(format!("[Catalog] songs p1: {} row(s)", entries.len()));
    let mut seen = HashSet::new();
    let mut next = next_page(&first_page);
    let mut exit = "no further continuation token";
    while let Some(n) = next.take() {
        if page_no >= MAX_CONTINUATION_PAGES {
            exit = "page cap reached";
            break;
        }
        if !seen.insert(n.token.clone()) {
            exit = "repeated token";
            break;
        }
        page_no += 1;
        let page_label = format!("songs p{page_no}");
        let page = match fetch_continuation(client, &n, &page_label).await {
            Ok(p) => p,
            Err(e) => {
                log_warn(format!(
                    "{page_label}: continuation failed, keeping {} row(s) so far: {e:?}",
                    entries.len()
                ));
                exit = "request error";
                break;
            }
        };
        let rows = extract_songs(&page, artist);
        log_detail(format!("[Catalog] {page_label}: {} row(s)", rows.len()));
        entries.extend(rows);
        next = next_page(&page);
    }
    log_detail(format!(
        "[Catalog] songs: {page_no} page(s), {} row(s), stopped: {exit}",
        entries.len()
    ));
    Ok(entries)
}

pub(super) fn upsert_video(
    videos: &mut BTreeMap<String, YtmVideoEntry>,
    vid: &str,
    update: YtmVideoEntry,
) {
    if vid.is_empty() {
        return;
    }
    let rec = videos
        .entry(vid.to_string())
        .or_insert_with(|| YtmVideoEntry {
            video_id: vid.to_string(),
            ..Default::default()
        });
    if rec.title.is_empty() && !update.title.is_empty() {
        rec.title = update.title;
    }
    if rec.artist.is_empty() && !update.artist.is_empty() {
        rec.artist = update.artist;
    }
    if rec.playlist_id.is_none() && update.playlist_id.is_some() {
        rec.playlist_id = update.playlist_id;
    }
    if rec.year.is_empty() && !update.year.is_empty() {
        rec.year = update.year;
    }
    if rec.release_type.is_empty() && !update.release_type.is_empty() {
        rec.release_type = update.release_type;
    }
    if rec.explicit.is_none() && update.explicit.is_some() {
        rec.explicit = update.explicit;
    }
    if rec.release.is_empty() && !update.release.is_empty() {
        rec.release = update.release;
    }
    if rec.release_key.is_empty() && !update.release_key.is_empty() {
        rec.release_key = update.release_key;
    }
    if rec.cover_url.is_none() && update.cover_url.is_some() {
        rec.cover_url = update.cover_url;
    }
}

pub(super) fn apply_songs(
    entries: Vec<SongTuple>,
    tracks: &mut BTreeMap<String, YtmTrackEntry>,
    videos: &mut BTreeMap<String, YtmVideoEntry>,
) {
    for (key, vid, title, credited, explicit, cover_url) in entries {
        upsert_video(
            videos,
            &vid,
            YtmVideoEntry {
                video_id: vid.clone(),
                title: title.clone(),
                artist: credited.clone(),
                explicit: Some(explicit),
                cover_url: cover_url.clone(),
                ..Default::default()
            },
        );
        if !credited.is_empty() {
            if let Some(rec) = videos.get_mut(&vid) {
                rec.artist = credited.clone();
            }
        }
        // Same title key but a different video is a different song: keep both.
        let existing_vid = tracks.get(&key).map(|t| t.video_id.clone());
        let slot = match existing_vid {
            None => key,
            Some(v) if v == vid => continue,
            Some(_) => format!("{key} ~{vid}"),
        };
        tracks.entry(slot).or_insert(YtmTrackEntry {
            video_id: vid,
            playlist_id: None,
            title,
            artist: credited,
            year: String::new(),
            release_type: String::new(),
            explicit,
            cover_url,
        });
    }
}

pub fn missing_playlist_keys(index: &YtmIndex) -> Vec<String> {
    index
        .albums
        .iter()
        .filter(|(_, rel)| !rel.browse_id.is_empty() && rel.playlist_id.is_none())
        .map(|(k, _)| k.clone())
        .collect()
}

pub fn release_id_warning(index: &YtmIndex) -> Option<String> {
    if index.albums.is_empty() {
        return None;
    }
    let missing = missing_playlist_keys(index);
    if !missing.is_empty() {
        return Some(format!(
            "{}/{} indexed release(s) have no playlist ID; refresh cookies and rebuild the YTM index.",
            missing.len(),
            index.albums.len()
        ));
    }
    None
}

/// Build an artist's full YouTube Music index (plus optional merged channel).
pub async fn build_index(
    client: &YtmClient,
    artist: &str,
    channel: Option<&str>,
) -> AppResult<YtmIndex> {
    let channel_id = match channel.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(
            channel_browse_id(raw)
                .ok_or_else(|| AppError::Other(format!("No UC channel ID found in '{raw}'")))?,
        ),
        None => None,
    };

    let (bid, page, display_name, channel_name) = if let Some(ref cid) = channel_id {
        let ch_page = client
            .api("browse", serde_json::json!({ "browseId": cid }))
            .await?;
        let ch_title = header_title(&ch_page);
        let disp = ch_title
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| artist.to_string());
        log_detail(format!(
            "[Catalog] YTM channel (authoritative): {cid} ({disp})"
        ));
        (cid.clone(), ch_page, disp, ch_title)
    } else {
        let (bid, display_name) = artist_browse_id(client, artist).await?;
        log_detail(format!("[Catalog] YTM artist page: {bid} ({display_name})"));
        let page = client
            .api("browse", serde_json::json!({ "browseId": bid }))
            .await?;
        (bid, page, display_name, None)
    };

    let norm_artist = if channel_id.is_some() {
        display_name.as_str()
    } else {
        artist
    };

    let mut albums = BTreeMap::new();
    let mut browse_id_index = HashMap::new();
    for (k, rel) in extract_releases_labeled(&page, norm_artist, "", "artist page") {
        add_release(&mut albums, &mut browse_id_index, k, rel);
    }

    let extra_endpoints = release_endpoints(&page);
    log_detail(format!(
        "[Catalog] {} release listing endpoint(s) on artist page",
        extra_endpoints.len()
    ));
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut endpoint_handles = Vec::with_capacity(extra_endpoints.len());
    for (i, (full_bid, full_params)) in extra_endpoints.into_iter().enumerate() {
        let client = client.clone();
        let norm_artist = norm_artist.to_string();
        let sem = sem.clone();
        endpoint_handles.push(tokio::spawn(async move {
            let label = format!("listing #{} {full_bid}", i + 1);
            let mut extra = serde_json::json!({ "browseId": full_bid });
            if let Some(p) = full_params {
                extra["params"] = Value::String(p);
            }
            let full_page = {
                let _permit = sem.clone().acquire_owned().await.ok();
                match client.api("browse", extra).await {
                    Ok(p) => p,
                    Err(e) => {
                        log_warn(format!("{label}: fetch failed: {e:?}"));
                        return Vec::new();
                    }
                }
            };
            let mut collected = Vec::new();
            match release_entries_chain(&client, &full_page, &norm_artist, "", &label).await {
                Ok(chain) => collected.extend(chain),
                Err(e) => log_warn(format!("{label}: chain failed: {e:?}")),
            }
            let chips = chip_continuations(&full_page);
            log_detail(format!(
                "[Catalog] {label}: {} chip tab(s): {:?}",
                chips.len(),
                chips.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>()
            ));
            let mut chip_handles = Vec::with_capacity(chips.len());
            for (chip_label, token) in chips {
                let client = client.clone();
                let norm_artist = norm_artist.clone();
                let label = label.clone();
                let sem = sem.clone();
                chip_handles.push(tokio::spawn(async move {
                    let _permit = sem.acquire_owned().await.ok();
                    let kind = if chip_label == "albums" { "album" } else { "" };
                    let chip_name = format!("{label} chip '{chip_label}'");
                    let chip_page = match client
                        .api("browse", serde_json::json!({ "continuation": token }))
                        .await
                    {
                        Ok(p) => p,
                        Err(e) => {
                            log_warn(format!("{chip_name}: fetch failed: {e:?}"));
                            return Vec::new();
                        }
                    };
                    match release_entries_chain(&client, &chip_page, &norm_artist, kind, &chip_name)
                        .await
                    {
                        Ok(chain) => chain,
                        Err(e) => {
                            log_warn(format!("{chip_name}: chain failed: {e:?}"));
                            Vec::new()
                        }
                    }
                }));
            }
            for handle in chip_handles {
                if let Ok(chain) = handle.await {
                    collected.extend(chain);
                }
            }
            collected
        }));
    }
    for handle in endpoint_handles {
        if let Ok(chain) = handle.await {
            for (k, rel) in chain {
                add_release(&mut albums, &mut browse_id_index, k, rel);
            }
        }
    }
    {
        let count = |t: &str| albums.values().filter(|r| r.release_type == t).count();
        log_detail(format!(
            "[Catalog] releases indexed: {} total ({} single, {} ep, {} album/other)",
            albums.len(),
            count("single"),
            count("ep"),
            albums.len() - count("single") - count("ep")
        ));
    }

    let mut tracks = BTreeMap::new();
    let mut videos = BTreeMap::new();
    for (key, rel) in &albums {
        let Some(vid) = rel.video_id.clone() else {
            continue;
        };
        tracks.insert(
            key.clone(),
            YtmTrackEntry {
                video_id: vid.clone(),
                playlist_id: rel.playlist_id.clone(),
                title: rel.title.clone(),
                artist: display_name.clone(),
                year: rel.year.clone(),
                release_type: rel.release_type.clone(),
                explicit: rel.explicit,
                cover_url: rel.cover_url.clone(),
            },
        );
        upsert_video(
            &mut videos,
            &vid,
            YtmVideoEntry {
                video_id: vid.clone(),
                title: rel.title.clone(),
                artist: display_name.clone(),
                playlist_id: rel.playlist_id.clone(),
                year: rel.year.clone(),
                release_type: rel.release_type.clone(),
                explicit: Some(rel.explicit),
                release: rel.title.clone(),
                release_key: key.clone(),
                cover_url: rel.cover_url.clone(),
            },
        );
    }

    let songs_ep = songs_playlist_endpoint(&page);
    let songs_playlist = songs_ep.as_ref().map(|(b, _)| b.clone());
    match &songs_playlist {
        Some(b) => log_detail(format!("[Catalog] songs playlist endpoint: {b}")),
        None => log_detail(
            "[Catalog] no songs 'show all' shelf on artist page (songs list skipped; locale text may differ)"
                .to_string(),
        ),
    }
    if let Some((pl_bid, pl_params)) = songs_ep {
        let mut extra = serde_json::json!({ "browseId": pl_bid });
        if let Some(p) = pl_params {
            extra["params"] = Value::String(p);
        }
        match client.api("browse", extra).await {
            Ok(songs_page) => match song_entries_chain(client, songs_page, norm_artist).await {
                Ok(entries) => apply_songs(entries, &mut tracks, &mut videos),
                Err(e) => log_warn(format!("songs chain failed: {e:?}")),
            },
            Err(e) => log_warn(format!("songs playlist fetch failed: {e:?}")),
        }
    }

    logger::info(format!(
        "[Catalog] Index built: {} tracks, {} videos, {} releases",
        tracks.len(),
        videos.len(),
        albums.len()
    ));

    Ok(YtmIndex {
        artist: artist.to_string(),
        artist_name: display_name,
        artist_browse_id: bid,
        channel_browse_id: channel_id,
        channel_name,
        songs_playlist,
        tracks,
        videos,
        albums,
        members: BTreeMap::new(),
        track_owners: BTreeMap::new(),
        excluded_members: BTreeMap::new(),
        flat_dedupe: false,
        fetched: now_unix_secs(),
    })
}

pub async fn refresh_release_members(
    client: &YtmClient,
    index: &mut YtmIndex,
    keys: &[String],
) -> AppResult<()> {
    let targets: Vec<(String, String)> = keys
        .iter()
        .filter_map(|k| {
            index
                .albums
                .get(k)
                .filter(|r| !r.browse_id.is_empty())
                .map(|r| (k.clone(), r.browse_id.clone()))
        })
        .collect();
    if targets.is_empty() {
        return Ok(());
    }

    let mut set = tokio::task::JoinSet::new();
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    for (idx_pos, (key, browse_id)) in targets.into_iter().enumerate() {
        let c = client.clone();
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        set.spawn(async move {
            let _permit = permit;
            let res = c
                .api("browse", serde_json::json!({ "browseId": browse_id }))
                .await
                .map(|data| (extract_member_rows(&data), extract_header_thumbnail(&data)));
            (idx_pos, key, res)
        });
    }

    let mut fetched: Vec<(usize, String, Vec<YtmMemberRow>, Option<String>)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((pos, key, Ok((rows, header_cover)))) = joined {
            fetched.push((pos, key, rows, header_cover));
        }
    }
    fetched.sort_by_key(|(pos, _, _, _)| *pos);

    for (_pos, key, rows, header_cover) in fetched {
        if let Some(cover) = header_cover {
            if let Some(rel) = index.albums.get_mut(&key) {
                if rel.cover_url.is_none() {
                    rel.cover_url = Some(cover);
                }
            }
        }
        let existing_list = index.members.entry(key).or_default();
        let mut by_identity: HashMap<(Option<String>, String), usize> = existing_list
            .iter()
            .enumerate()
            .map(|(i, r)| ((r.video_id.clone(), r.title.clone()), i))
            .collect();
        for row in rows {
            let id = (row.video_id.clone(), row.title.clone());
            if let Some(&pos) = by_identity.get(&id) {
                if existing_list[pos].artist.is_empty() && !row.artist.is_empty() {
                    existing_list[pos].artist = row.artist;
                }
                if existing_list[pos].cover_url.is_none() && row.cover_url.is_some() {
                    existing_list[pos].cover_url = row.cover_url;
                }
            } else {
                let pos = existing_list.len();
                by_identity.insert(id, pos);
                existing_list.push(row);
            }
        }
    }
    Ok(())
}

pub async fn album_playlist(
    client: &YtmClient,
    browse_id: &str,
) -> Option<(String, Vec<String>, Vec<String>)> {
    let data = client
        .api("browse", serde_json::json!({ "browseId": browse_id }))
        .await
        .ok()?;
    let mut nodes = Vec::new();
    walk_dicts(&data, &mut nodes);
    let mut pid: Option<String> = None;
    for node in &nodes {
        for v in node.values() {
            if let Some(s) = v.as_str() {
                if s.starts_with("OLAK5uy") {
                    pid = Some(s.to_string());
                    break;
                }
            }
        }
        if pid.is_some() {
            break;
        }
    }
    let pid = pid?;
    let rows = extract_member_rows(&data);
    let titles: Vec<String> = rows
        .iter()
        .filter(|r| !r.title.is_empty())
        .map(|r| r.title.clone())
        .collect();
    if titles.is_empty() {
        return None;
    }
    let vids: Vec<String> = rows.into_iter().filter_map(|r| r.video_id).collect();
    Some((pid, titles, vids))
}

/// Resolve a single release's video ID (and credited artist / cover / explicit
/// metadata) by browsing its `MPREb...` album page or falling back to its
/// `OLAK5uy...` playlist page when the artist index tile lacked a `videoId`.
pub async fn resolve_single_release(
    client: &YtmClient,
    browse_id: &str,
    playlist_id: Option<&str>,
    title: &str,
) -> Option<YtmMemberRow> {
    let want_key = normkey(title, "");

    if !browse_id.is_empty() {
        if let Ok(data) = client
            .api("browse", serde_json::json!({ "browseId": browse_id }))
            .await
        {
            let header_cover = extract_header_thumbnail(&data);
            let rows: Vec<YtmMemberRow> = extract_member_rows(&data)
                .into_iter()
                .filter(|r| r.video_id.as_deref().is_some_and(|v| !v.is_empty()))
                .collect();
            let picked = (!want_key.is_empty())
                .then(|| {
                    rows.iter()
                        .position(|r| normkey(&r.title, "") == want_key)
                })
                .flatten()
                .unwrap_or(0);
            if let Some(mut row) = rows.into_iter().nth(picked) {
                if row.cover_url.is_none() {
                    row.cover_url = header_cover;
                }
                return Some(row);
            }
        }
    }

    if let Some(pid) = playlist_id.filter(|p| !p.is_empty()) {
        let pl_browse_id = if pid.starts_with("VL") {
            pid.to_string()
        } else {
            format!("VL{pid}")
        };
        if let Ok(data) = client
            .api("browse", serde_json::json!({ "browseId": pl_browse_id }))
            .await
        {
            let tracks: Vec<crate::models::Track> = extract_playlist_tracks_from_page(&data)
                .into_iter()
                .filter(|t| !t.id.is_empty())
                .collect();
            let picked = (!want_key.is_empty())
                .then(|| {
                    tracks
                        .iter()
                        .position(|t| normkey(&t.title, "") == want_key)
                })
                .flatten()
                .unwrap_or(0);
            if let Some(t) = tracks.into_iter().nth(picked) {
                return Some(YtmMemberRow {
                    video_id: Some(t.id),
                    title: t.title,
                    artist: t.artist,
                    explicit: false,
                    cover_url: (!t.cover_url.is_empty()).then_some(t.cover_url),
                    ..Default::default()
                });
            }
        }
    }

    None
}

/// Fetch a YouTube / YouTube Music playlist in one InnerTube `browse` pass
/// (plus any continuation pages) instead of per-track yt-dlp resolution.
pub async fn fetch_playlist_tracks(
    app: &HostRef,
    playlist_id: &str,
) -> Option<(String, Vec<crate::models::Track>)> {
    let client = YtmClient::try_load_or_anonymous(Some(app)).await;
    let browse_id = if playlist_id.starts_with("VL") {
        playlist_id.to_string()
    } else {
        format!("VL{playlist_id}")
    };
    let first_page = client
        .api("browse", serde_json::json!({ "browseId": browse_id }))
        .await
        .ok()?;
    let playlist_title = extract_playlist_header_title(&first_page)
        .map(|t| t.strip_prefix("Album - ").map(str::to_string).unwrap_or(t))
        .unwrap_or_else(|| "YouTube Playlist".to_string());

    let mut tracks = extract_playlist_tracks_from_page(&first_page);
    let mut seen_tokens = HashSet::new();
    let mut next = next_page(&first_page);
    let mut page_no = 1usize;
    while let Some(n) = next.take() {
        if page_no >= MAX_CONTINUATION_PAGES || !seen_tokens.insert(n.token.clone()) {
            break;
        }
        page_no += 1;
        let Ok(page) =
            fetch_continuation(&client, &n, &format!("playlist {browse_id} p{page_no}")).await
        else {
            break;
        };
        tracks.extend(extract_playlist_tracks_from_page(&page));
        next = next_page(&page);
    }

    if tracks.is_empty() {
        return None;
    }
    let total = tracks.len() as u32;
    for (idx, t) in tracks.iter_mut().enumerate() {
        t.track_number = (idx as u32) + 1;
        t.total_tracks = total;
        if t.album.is_empty() && playlist_id.starts_with("OLAK5uy") {
            t.album = playlist_title.clone();
        }
    }
    Some((playlist_title, tracks))
}

/// Fetch a single YouTube / YouTube Music track in one parallel InnerTube
/// `next` + `player` pass instead of spawning yt-dlp.
pub async fn fetch_single_track(app: &HostRef, video_id: &str) -> Option<crate::models::Track> {
    let video_id = video_id.trim();
    if video_id.is_empty() {
        return None;
    }
    let client = YtmClient::try_load_or_anonymous(Some(app)).await;
    let (next_res, player_res) = tokio::join!(
        client.api(
            "next",
            serde_json::json!({ "videoId": video_id, "isAudioOnly": true })
        ),
        client.api("player", serde_json::json!({ "videoId": video_id })),
    );

    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    let mut year = String::new();
    let mut duration: u32 = 0;
    let mut cover_url = String::new();

    if let Ok(ref next_json) = next_res {
        let mut nodes = Vec::new();
        walk_dicts(next_json, &mut nodes);
        for node in nodes {
            let Some(renderer) = node
                .get("playlistPanelVideoRenderer")
                .and_then(Value::as_object)
            else {
                continue;
            };
            let vid = renderer
                .get("videoId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if vid != video_id {
                continue;
            }
            title = flatten_text(renderer.get("title")).trim().to_string();
            duration = parse_playlist_duration_secs(&flatten_text(renderer.get("lengthText")));
            if let Some(thumb) = best_music_thumbnail(renderer.get("thumbnail")) {
                cover_url = thumb;
            }
            if let Some(runs) = renderer
                .get("longBylineText")
                .and_then(|b| b.get("runs"))
                .and_then(Value::as_array)
            {
                let mut artists = Vec::new();
                for run in runs {
                    let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
                    if text.is_empty() || text == "•" || text == "," || text == "&" {
                        continue;
                    }
                    let browse_id = run
                        .get("navigationEndpoint")
                        .and_then(|e| e.get("browseEndpoint"))
                        .and_then(|b| b.get("browseId"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if browse_id.starts_with("MPREb") || browse_id.starts_with("OLAK5uy") {
                        if album.is_empty() {
                            album = text.to_string();
                        }
                    } else if browse_id.starts_with("UC") {
                        push_unique_credit(&mut artists, text.to_string());
                    } else if year.is_empty() && YEAR_RE.is_match(text) && text.len() <= 6 {
                        if let Some(m) = YEAR_RE.find(text) {
                            year = m.as_str().to_string();
                        }
                    }
                }
                if !artists.is_empty() {
                    artist = artists.join(", ");
                } else {
                    let short = flatten_text(renderer.get("shortBylineText"));
                    let split = split_unlinked_artists(&short);
                    if !split.is_empty() {
                        artist = split.join(", ");
                    }
                }
            }
            break;
        }
    }

    if let Ok(ref player_json) = player_res {
        if let Some(details) = player_json.get("videoDetails").and_then(Value::as_object) {
            if title.is_empty() {
                title = details
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            if artist.is_empty() {
                artist = details
                    .get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            if duration == 0 {
                duration = details
                    .get("lengthSeconds")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
            }
            if cover_url.is_empty() {
                if let Some(thumb) = best_music_thumbnail(details.get("thumbnail")) {
                    cover_url = thumb;
                }
            }
        }
    }

    if title.is_empty() {
        return None;
    }
    if artist.is_empty() {
        artist = "Unknown Artist".to_string();
    }
    if cover_url.is_empty() {
        cover_url = format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg");
    }

    Some(crate::models::Track {
        id: video_id.to_string(),
        title,
        artist,
        album,
        album_artist: None,
        year,
        track_number: 1,
        total_tracks: 1,
        duration,
        cover_url,
        preview_url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
        not_found_on_youtube: false,
    })
}

pub(super) fn release_year_sort_key(
    index: &YtmIndex,
    key: &str,
    artist: &str,
) -> (u32, String, String) {
    let entry = index.albums.get(key);
    let year = entry
        .and_then(|e| YEAR_RE.find(&e.year))
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(9999);
    let title = normkey(entry.map(|e| e.title.as_str()).unwrap_or(key), artist);
    (year, title, key.to_string())
}

pub(super) fn restore_excluded_members(index: &mut YtmIndex) {
    for (release_key, entries) in &index.excluded_members {
        let rows = index.members.entry(release_key.clone()).or_default();
        let mut seen: HashSet<(Option<String>, String)> = rows
            .iter()
            .map(|r| (r.video_id.clone(), r.title.clone()))
            .collect();
        for entry in entries {
            let (row_val, position_opt) = if let Some(inner) = entry.get("row") {
                (inner.clone(), entry.get("index").and_then(Value::as_u64))
            } else {
                (entry.clone(), None)
            };
            let Ok(mut row) = serde_json::from_value::<YtmMemberRow>(row_val) else {
                continue;
            };
            row.owner_key = None;
            row.owner_release = None;
            row.owner_year = None;
            if row.video_id.is_none() && row.title.is_empty() {
                continue;
            }
            let id = (row.video_id.clone(), row.title.clone());
            if !seen.insert(id) {
                continue;
            }
            let pos = position_opt
                .map(|p| (p as usize).min(rows.len()))
                .unwrap_or(rows.len());
            rows.insert(pos, row);
        }
    }
}

pub(super) fn find_token(parent: &mut HashMap<String, String>, token: &str) -> String {
    let mut root = token.to_string();
    while let Some(p) = parent.get(&root) {
        if p == &root {
            break;
        }
        root = p.clone();
    }
    let mut cur = token.to_string();
    while let Some(p) = parent.get(&cur).cloned() {
        if p == root {
            break;
        }
        parent.insert(cur, root.clone());
        cur = p;
    }
    root
}

pub(super) fn union_tokens(parent: &mut HashMap<String, String>, a: &str, b: &str) {
    let ra = find_token(parent, a);
    let rb = find_token(parent, b);
    if ra != rb {
        parent.insert(rb, ra);
    }
}

/// Assign duplicated album/EP member tracks to their earliest album/EP release.
pub async fn prune_duplicate_members(
    client: Option<&YtmClient>,
    index: &mut YtmIndex,
    artist: &str,
    fetch_missing: bool,
) -> AppResult<()> {
    if fetch_missing {
        if let Some(c) = client {
            let keys: Vec<String> = index
                .albums
                .iter()
                .filter(|(_, r)| r.release_type.as_str() != "single")
                .map(|(k, _)| k.clone())
                .collect();
            let missing: Vec<String> = keys
                .iter()
                .filter(|k| !index.members.contains_key(*k))
                .cloned()
                .collect();
            if !missing.is_empty() {
                let _ = refresh_release_members(c, index, &missing).await;
            }
        }
    }

    prune_duplicate_members_in_memory(index, artist, None);
    Ok(())
}

/// Re-run duplicate member pruning completely in memory without network calls.
///
/// When `prefer_explicit` is `None`, behavior matches the default earliest-year
/// dedupe using loose [`normkey`]. When `prefer_explicit` is `Some(want_explicit)`,
/// union-find uses [`variant_base_title`] (so musical variants like `(Acoustic)`,
/// `(Live)`, and `(Remix)` stay distinct) and each duplicate group chooses the
/// preferred explicit/clean side before breaking ties by earliest release year.
/// If a group has only explicit or only non-explicit copies, it still keeps the
/// earliest copy (never drops all versions).
pub fn prune_duplicate_members_in_memory(
    index: &mut YtmIndex,
    artist: &str,
    prefer_explicit: Option<bool>,
) {
    restore_excluded_members(index);
    let keys: Vec<String> = index
        .albums
        .iter()
        .filter(|(_, r)| r.release_type.as_str() != "single")
        .map(|(k, _)| k.clone())
        .collect();

    let mut parent: HashMap<String, String> = HashMap::new();
    let member_tokens = |row: &YtmMemberRow| -> Vec<String> {
        let mut t = Vec::new();
        if let Some(vid) = row.video_id.as_deref().filter(|v| !v.is_empty()) {
            t.push(format!("v:{vid}"));
        }
        let tk = if prefer_explicit.is_some() {
            variant_base_title(&row.title)
        } else {
            normkey(&row.title, artist)
        };
        if !tk.is_empty() {
            t.push(format!("t:{tk}"));
        }
        t
    };

    for key in &keys {
        if let Some(rows) = index.members.get(key) {
            for row in rows {
                let tokens = member_tokens(row);
                for tok in &tokens {
                    parent.entry(tok.clone()).or_insert_with(|| tok.clone());
                }
                if let Some(first) = tokens.first() {
                    for rest in &tokens[1..] {
                        union_tokens(&mut parent, first, rest);
                    }
                }
            }
        }
    }

    let mut sorted_keys = keys;
    sorted_keys.sort_by_key(|k| release_year_sort_key(index, k, artist));

    struct CandidateRow {
        rel_key: String,
        pos: usize,
        year_rank: (u32, String, String),
        row: YtmMemberRow,
    }

    let mut grouped: BTreeMap<String, Vec<CandidateRow>> = BTreeMap::new();
    for key in sorted_keys {
        let year_rank = release_year_sort_key(index, &key, artist);
        let Some(rows) = index.members.get(&key).cloned() else {
            continue;
        };
        for (pos, row) in rows.into_iter().enumerate() {
            let tokens = member_tokens(&row);
            let Some(first_tok) = tokens.first() else {
                continue;
            };
            let canonical = find_token(&mut parent, first_tok);
            grouped.entry(canonical).or_default().push(CandidateRow {
                rel_key: key.clone(),
                pos,
                year_rank: year_rank.clone(),
                row,
            });
        }
    }

    let mut owners: BTreeMap<String, YtmTrackOwner> = BTreeMap::new();
    let mut duplicates: BTreeMap<String, Vec<(usize, Value)>> = BTreeMap::new();

    for (canonical, mut cands) in grouped {
        if let Some(want_explicit) = prefer_explicit {
            let has_explicit = cands
                .iter()
                .any(|c| is_explicit_variant(&c.row.title, c.row.explicit));
            let has_clean = cands
                .iter()
                .any(|c| !is_explicit_variant(&c.row.title, c.row.explicit));
            if has_explicit && has_clean {
                cands.sort_by(|a, b| {
                    let a_pref = is_explicit_variant(&a.row.title, a.row.explicit) == want_explicit;
                    let b_pref = is_explicit_variant(&b.row.title, b.row.explicit) == want_explicit;
                    b_pref
                        .cmp(&a_pref)
                        .then_with(|| a.year_rank.cmp(&b.year_rank))
                        .then_with(|| a.pos.cmp(&b.pos))
                });
            }
        }

        let mut iter = cands.into_iter();
        let Some(winner) = iter.next() else {
            continue;
        };
        let Some(winner_rel) = index.albums.get(&winner.rel_key).cloned() else {
            continue;
        };
        let owner = YtmTrackOwner {
            key: winner.rel_key.clone(),
            title: winner_rel.title.clone(),
            year: winner_rel.year.clone(),
            release_type: if winner_rel.release_type.is_empty() {
                "album".to_string()
            } else {
                winner_rel.release_type.clone()
            },
            playlist_id: winner_rel.playlist_id.clone().unwrap_or_default(),
            video_id: winner.row.video_id.unwrap_or_default(),
            track_title: winner.row.title,
            owner_key: canonical.clone(),
        };

        for dup_cand in iter {
            let mut dup = dup_cand.row;
            dup.owner_key = Some(canonical.clone());
            dup.owner_release = Some(owner.title.clone());
            dup.owner_year = Some(owner.year.clone());
            if let Ok(val) = serde_json::to_value(&dup) {
                duplicates
                    .entry(dup_cand.rel_key)
                    .or_default()
                    .push((dup_cand.pos, val));
            }
        }
        owners.insert(canonical, owner);
    }

    index.excluded_members.clear();
    for (rel_key, mut list) in duplicates {
        list.sort_by_key(|(pos, _)| *pos);
        let drop_pos: HashSet<usize> = list.iter().map(|(p, _)| *p).collect();
        if let Some(rows) = index.members.get_mut(&rel_key) {
            let mut idx_pos = 0usize;
            rows.retain(|_| {
                let keep = !drop_pos.contains(&idx_pos);
                idx_pos += 1;
                keep
            });
        }
        index.excluded_members.insert(
            rel_key,
            list.into_iter()
                .map(|(pos, v)| serde_json::json!({ "row": v, "index": pos }))
                .collect(),
        );
    }
    index.track_owners = owners;
    index.flat_dedupe = true;
}
