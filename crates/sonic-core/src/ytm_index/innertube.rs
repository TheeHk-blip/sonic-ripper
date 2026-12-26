use super::*;

pub(super) const SONGS_SEARCH_PARAMS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";

pub(super) fn extract_yt_thumbs(val: Option<&Value>) -> Option<Vec<youtube::YtThumb>> {
    let val = val?;
    let thumbs = val
        .get("thumbnails")
        .or_else(|| {
            val.get("musicThumbnailRenderer")
                .and_then(|r| r.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
        })
        .and_then(Value::as_array)?;
    let out: Vec<youtube::YtThumb> = thumbs
        .iter()
        .filter_map(|t| {
            let url = t.get("url").and_then(Value::as_str)?.trim();
            if url.is_empty() {
                return None;
            }
            let width = t.get("width").and_then(Value::as_u64).map(|v| v as u32);
            let height = t.get("height").and_then(Value::as_u64).map(|v| v as u32);
            Some(youtube::YtThumb {
                url: url.to_string(),
                width,
                height,
            })
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

pub(super) fn parse_search_item_metadata(
    item: &serde_json::Map<String, Value>,
) -> (Option<String>, Option<String>, Option<f64>) {
    let mut title: Option<String> = None;
    let mut artists: Vec<String> = Vec::new();
    let mut fallback_uploader: Option<String> = None;
    let mut duration: Option<f64> = None;

    let Some(cols) = item.get("flexColumns").and_then(Value::as_array) else {
        return (title, None, duration);
    };

    if let Some(col0) = cols
        .first()
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
    {
        let t = flatten_text(col0.get("text")).trim().to_string();
        if !t.is_empty() {
            title = Some(t);
        }
    }

    for col in cols.iter().skip(1) {
        let Some(runs) = col
            .get("musicResponsiveListItemFlexColumnRenderer")
            .and_then(|r| r.get("text"))
            .and_then(|t| t.get("runs"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        let mut segment_idx = 0usize;
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            if text == "•" {
                segment_idx += 1;
                continue;
            }
            if text == "," || text == "&" {
                continue;
            }
            let browse_id = run
                .get("navigationEndpoint")
                .and_then(|e| e.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if browse_id.starts_with("UC") {
                push_unique_credit(&mut artists, text.to_string());
                continue;
            }
            if browse_id.starts_with("MPREb") || browse_id.starts_with("OLAK5uy") {
                continue;
            }
            let secs = parse_playlist_duration_secs(text);
            if secs > 0 && text.contains(':') {
                duration = Some(secs as f64);
                continue;
            }
            if NON_ARTIST_COL_RE.is_match(text) || YEAR_RE.is_match(text) && text.len() <= 6 {
                continue;
            }
            if segment_idx == 0 && fallback_uploader.is_none() {
                fallback_uploader = Some(text.to_string());
            }
        }
    }

    let uploader = if !artists.is_empty() {
        Some(artists.join(", "))
    } else {
        fallback_uploader
    };
    (title, uploader, duration)
}

pub(super) fn search_item_video_id(item: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(vid) = item
        .get("playlistItemData")
        .and_then(|d| d.get("videoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(vid.to_string());
    }
    if let Some(vid) = item
        .get("overlay")
        .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
        .and_then(|o| o.get("content"))
        .and_then(|c| c.get("musicPlayButtonRenderer"))
        .and_then(|b| b.get("playNavigationEndpoint"))
        .and_then(|e| e.get("watchEndpoint"))
        .and_then(|w| w.get("videoId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(vid.to_string());
    }
    if let Some(runs) = item
        .get("flexColumns")
        .and_then(Value::as_array)
        .and_then(|cols| cols.first())
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
    {
        for run in runs {
            if let Some(vid) = run
                .get("navigationEndpoint")
                .and_then(|e| e.get("watchEndpoint"))
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(vid.to_string());
            }
        }
    }
    None
}

pub(super) fn extract_music_search_entries(
    data: &Value,
    seen: &mut HashSet<String>,
    out: &mut Vec<youtube::YtDlpFlatEntry>,
    limit: usize,
) {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        if out.len() >= limit {
            break;
        }
        let Some(item) = node
            .get("musicResponsiveListItemRenderer")
            .and_then(Value::as_object)
        else {
            continue;
        };
        let Some(video_id) = search_item_video_id(item) else {
            continue;
        };
        if !seen.insert(video_id.clone()) {
            continue;
        }
        let (title, uploader, duration) = parse_search_item_metadata(item);
        let thumbnails = extract_yt_thumbs(item.get("thumbnail"));
        let thumbnail = thumbnails
            .as_ref()
            .and_then(|ts| ts.last().map(|t| t.url.clone()));
        out.push(youtube::YtDlpFlatEntry {
            id: Some(video_id.clone()),
            webpage_url: Some(format!("https://www.youtube.com/watch?v={video_id}")),
            duration,
            thumbnail,
            thumbnails,
            title,
            uploader,
            playlist_title: None,
            playlist_count: None,
        });
    }
}

/// Request the next page of a `search` response using the `search` endpoint
/// (rather than `browse`, which is used for artist/album/playlist listings).
pub(super) async fn fetch_search_continuation(
    client: &YtmClient,
    next: &NextPage,
) -> AppResult<Value> {
    let encoded: String = url::form_urlencoded::byte_serialize(next.token.as_bytes()).collect();
    let query = format!("&ctoken={encoded}&continuation={encoded}&type=next");
    let body_res = client
        .api("search", serde_json::json!({ "continuation": next.token }))
        .await;
    if matches!(&body_res, Ok(page) if has_continuation_payload(page)) {
        return body_res;
    }
    client.api_q("search", serde_json::json!({}), &query).await
}

/// Search YouTube Music directly via InnerTube `search` (Songs filter first,
/// paged via continuation up to `limit`, plus the first unfiltered `search`
/// page merged in so non-ATV uploads/videos are never missed).
pub(crate) async fn search_music_innertube(
    client: &YtmClient,
    query: &str,
    limit: u32,
) -> AppResult<Vec<youtube::YtDlpFlatEntry>> {
    let limit = (limit as usize).max(1);
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let (songs_res, unfiltered_res) = tokio::join!(
        client.api(
            "search",
            serde_json::json!({
                "query": query,
                "params": SONGS_SEARCH_PARAMS,
            }),
        ),
        client.api("search", serde_json::json!({ "query": query })),
    );

    let mut page = match songs_res {
        Ok(p) => p,
        Err(e) => match unfiltered_res {
            Ok(u) => {
                extract_music_search_entries(&u, &mut seen, &mut out, limit);
                return Ok(out);
            }
            Err(_) => return Err(e),
        },
    };
    extract_music_search_entries(&page, &mut seen, &mut out, limit);

    // Follow Songs continuations up to `limit` (reserving a little room for unfiltered hits
    // if there is a cap hit, or simply merging unfiltered right after).
    let mut seen_tokens = HashSet::new();
    for _ in 0..5usize {
        if out.len() >= limit {
            break;
        }
        let Some(next) = next_page(&page) else {
            break;
        };
        if !seen_tokens.insert(next.token.clone()) {
            break;
        }
        match fetch_search_continuation(client, &next).await {
            Ok(next_json) => {
                let before = out.len();
                extract_music_search_entries(&next_json, &mut seen, &mut out, limit);
                if out.len() == before {
                    break;
                }
                page = next_json;
            }
            Err(_) => break,
        }
    }

    if let Ok(ref unfiltered) = unfiltered_res {
        // Merge any unique video IDs from unfiltered search (top result / videos shelf)
        // that were not in the Songs filter pool.
        extract_music_search_entries(unfiltered, &mut seen, &mut out, limit.saturating_add(15));
    }

    Ok(out)
}

/// Build a [`youtube::YtDlpFullEntry`] directly from InnerTube `next` and
/// `player` responses. Returns `None` if core matcher fields (`title`,
/// `duration`, and `uploader`/`channel`) are incomplete so callers fall back
/// to `yt-dlp`.
pub(crate) async fn fetch_video_info_innertube(
    client: &YtmClient,
    video_id: &str,
) -> Option<youtube::YtDlpFullEntry> {
    let video_id = video_id.trim();
    if video_id.is_empty() {
        return None;
    }

    let (next_res, player_res) = tokio::join!(
        client.api(
            "next",
            serde_json::json!({ "videoId": video_id, "isAudioOnly": true }),
        ),
        client.api("player", serde_json::json!({ "videoId": video_id })),
    );

    let mut entry = youtube::YtDlpFullEntry::default();
    let mut linked_artists: Vec<String> = Vec::new();
    let mut panel_duration: Option<f64> = None;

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
            let title = flatten_text(renderer.get("title")).trim().to_string();
            if !title.is_empty() {
                entry.track = Some(title.clone());
                entry.title = Some(title);
            }
            let secs = parse_playlist_duration_secs(&flatten_text(renderer.get("lengthText")));
            if secs > 0 {
                panel_duration = Some(secs as f64);
            }
            if let Some(thumbs) = extract_yt_thumbs(renderer.get("thumbnail")) {
                entry.thumbnail = thumbs.last().map(|t| t.url.clone());
                entry.thumbnails = Some(thumbs);
            }
            if let Some(runs) = renderer
                .get("longBylineText")
                .and_then(|b| b.get("runs"))
                .and_then(Value::as_array)
            {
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
                        if entry.album.is_none() {
                            entry.album = Some(text.to_string());
                        }
                    } else if browse_id.starts_with("UC") {
                        push_unique_credit(&mut linked_artists, text.to_string());
                    } else if entry.release_year.is_none()
                        && YEAR_RE.is_match(text)
                        && text.len() <= 6
                    {
                        if let Some(m) = YEAR_RE.find(text) {
                            if let Ok(y) = m.as_str().parse::<i64>() {
                                entry.release_year = Some(y);
                            }
                        }
                    }
                }
            }
            if linked_artists.is_empty() {
                let short = flatten_text(renderer.get("shortBylineText"));
                let split = split_unlinked_artists(&short);
                for a in split {
                    push_unique_credit(&mut linked_artists, a);
                }
            }
            break;
        }
    }

    if let Ok(ref player_json) = player_res {
        if let Some(details) = player_json.get("videoDetails").and_then(Value::as_object) {
            let returned_id = details
                .get("videoId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if returned_id.is_empty() || returned_id == video_id {
                if let Some(t) = details
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if entry.album.is_none() || entry.title.is_none() {
                        entry.title = Some(t.to_string());
                    }
                    if entry.album.is_none() || entry.track.is_none() {
                        entry.track = Some(t.to_string());
                    }
                }
                if let Some(author) = details
                    .get("author")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    entry.uploader = Some(author.to_string());
                    entry.channel = Some(author.to_string());
                }
                if let Some(secs) = details
                    .get("lengthSeconds")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|&d| d > 0.0)
                {
                    entry.duration = Some(secs);
                }
                if let Some(desc) = details
                    .get("shortDescription")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    entry.description = Some(desc.to_string());
                }
                if entry.thumbnails.is_none() {
                    if let Some(thumbs) = extract_yt_thumbs(details.get("thumbnail")) {
                        entry.thumbnail = thumbs.last().map(|t| t.url.clone());
                        entry.thumbnails = Some(thumbs);
                    }
                }
            }
        }
        if let Some(mf) = player_json
            .get("microformat")
            .and_then(|m| m.get("microformatDataRenderer"))
            .and_then(Value::as_object)
        {
            let date_opt = mf
                .get("publishDate")
                .or_else(|| mf.get("uploadDate"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(raw_date) = date_opt {
                if let Some(date_prefix) = raw_date.get(..10) {
                    entry.release_date = Some(date_prefix.replace('-', ""));
                }
                if entry.release_year.is_none() {
                    if let Some(m) = YEAR_RE.find(raw_date) {
                        if let Ok(y) = m.as_str().parse::<i64>() {
                            entry.release_year = Some(y);
                        }
                    }
                }
            }
        }
    }

    if entry.duration.is_none() {
        entry.duration = panel_duration;
    }
    if entry.album.is_some() && !linked_artists.is_empty() {
        entry.artist = Some(linked_artists.join(", "));
        entry.artists = Some(linked_artists);
    } else if let Some(ref uploader) = entry.uploader {
        let stripped = uploader
            .strip_suffix(" - Topic")
            .unwrap_or(uploader)
            .trim()
            .to_string();
        if !stripped.is_empty() {
            entry.artist = Some(stripped.clone());
            entry.artists = Some(vec![stripped]);
        }
    }
    if entry.uploader.is_none() {
        entry.uploader = entry.artist.clone();
    }
    if entry.channel.is_none() {
        entry.channel = entry.uploader.clone();
    }

    // Require core matcher verification fields before trusting InnerTube over yt-dlp.
    if entry.title.is_none() || entry.duration.is_none() || entry.uploader.is_none() {
        return None;
    }

    Some(entry)
}
