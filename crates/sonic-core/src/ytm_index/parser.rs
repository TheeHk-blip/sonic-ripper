use super::*;

pub(super) fn flatten_text(obj: Option<&Value>) -> String {
    let Some(val) = obj else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(map) = val.as_object() {
        if let Some(s) = map.get("simpleText").and_then(Value::as_str) {
            return s.to_string();
        }
        if let Some(runs) = map.get("runs").and_then(Value::as_array) {
            return runs
                .iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect::<String>();
        }
    }
    String::new()
}

pub(super) fn walk_dicts<'a>(val: &'a Value, out: &mut Vec<&'a serde_json::Map<String, Value>>) {
    match val {
        Value::Object(map) => {
            out.push(map);
            for v in map.values() {
                walk_dicts(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                walk_dicts(v, out);
            }
        }
        _ => {}
    }
}

pub(super) fn explicit_badge(item: &serde_json::Map<String, Value>) -> bool {
    for key in ["subtitleBadges", "badges"] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for badge in arr {
                if let Some(renderer) = badge.get("musicInlineBadgeRenderer") {
                    let icon = renderer
                        .get("icon")
                        .map(|v| v.to_string().to_uppercase())
                        .unwrap_or_default();
                    let label = renderer
                        .get("accessibilityData")
                        .and_then(|a| a.get("accessibilityData"))
                        .and_then(|a| a.get("label"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if icon.contains("MUSIC_EXPLICIT_BADGE")
                        || label.eq_ignore_ascii_case("explicit")
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub(super) fn credited_artists_from_column(col: Option<&Value>) -> String {
    let text_obj = col
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"));
    if let Some(runs) = text_obj
        .and_then(|t| t.get("runs"))
        .and_then(Value::as_array)
    {
        let mut names = Vec::new();
        for run in runs {
            let chunk = run.get("text").and_then(Value::as_str).unwrap_or("").trim();
            if chunk.is_empty() {
                continue;
            }
            if let Some((before, _)) = chunk.split_once('•') {
                let before = before.trim();
                if !before.is_empty() && !NON_ARTIST_COL_RE.is_match(before) {
                    if run.get("navigationEndpoint").is_some() {
                        register_known_band(before);
                        names.push(before.to_string());
                    } else {
                        names.extend(split_unlinked_artists(before));
                    }
                }
                break;
            }
            if run.get("navigationEndpoint").is_some() {
                if !NON_ARTIST_COL_RE.is_match(chunk) {
                    register_known_band(chunk);
                    names.push(chunk.to_string());
                }
                continue;
            }
            if NON_ARTIST_COL_RE.is_match(chunk) {
                break;
            }
            if RUN_SEP_RE.is_match(chunk) {
                continue;
            }
            names.extend(split_unlinked_artists(chunk));
        }
        return dedupe_artists(names).join(", ");
    }
    dedupe_artists(split_unlinked_artists(&flatten_text(text_obj))).join(", ")
}

pub(super) fn songs_playlist_endpoint(data: &Value) -> Option<(String, Option<String>)> {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(shelf) = node.get("musicShelfRenderer") else {
            continue;
        };
        let bottom = normkey(&flatten_text(shelf.get("bottomText")), "");
        if !bottom.contains("show all") && !bottom.contains("see all") {
            continue;
        }
        let endpoint = shelf
            .get("title")
            .and_then(|t| t.get("runs"))
            .and_then(|r| r.get(0))
            .and_then(|r| r.get("navigationEndpoint"))
            .and_then(|n| n.get("browseEndpoint"));
        if let Some(ep) = endpoint {
            let bid = ep.get("browseId").and_then(Value::as_str).unwrap_or("");
            if bid.starts_with("VLOLAK5uy") {
                let params = ep.get("params").and_then(Value::as_str).map(str::to_string);
                return Some((bid.to_string(), params));
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NextPage {
    pub(super) token: String,
    /// `nextContinuationData` (grid/list continuations) rather than a
    /// `continuationItemRenderer`.
    pub(super) legacy: bool,
}

/// Find the token for the next page, in either continuation shape YTM uses.
pub(super) fn next_page(data: &Value) -> Option<NextPage> {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in &nodes {
        if let Some(token) = node
            .get("continuationItemRenderer")
            .and_then(|i| i.get("continuationEndpoint"))
            .and_then(|c| c.get("continuationCommand"))
            .and_then(|c| c.get("token"))
            .and_then(Value::as_str)
        {
            if !token.is_empty() {
                return Some(NextPage {
                    token: token.to_string(),
                    legacy: false,
                });
            }
        }
    }
    for node in &nodes {
        if let Some(token) = node
            .get("nextContinuationData")
            .and_then(|n| n.get("continuation"))
            .and_then(Value::as_str)
        {
            if !token.is_empty() {
                return Some(NextPage {
                    token: token.to_string(),
                    legacy: true,
                });
            }
        }
    }
    None
}

pub(super) fn has_continuation_payload(page: &Value) -> bool {
    [
        "continuationContents",
        "onResponseReceivedActions",
        "onResponseReceivedEndpoints",
    ]
    .iter()
    .any(|k| page.get(*k).is_some())
}

pub(super) fn header_title(data: &Value) -> Option<String> {
    let header = data.get("header")?;
    for key in [
        "musicImmersiveHeaderRenderer",
        "musicBrowsePageHeaderRenderer",
    ] {
        if let Some(renderer) = header.get(key) {
            let t = flatten_text(renderer.get("title")).trim().to_string();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    None
}

pub(super) fn release_endpoints(data: &Value) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(ep) = node.get("browseEndpoint").and_then(Value::as_object) else {
            continue;
        };
        let bid = ep.get("browseId").and_then(Value::as_str).unwrap_or("");
        if !bid.starts_with("MPADU") {
            continue;
        }
        let item = (
            bid.to_string(),
            ep.get("params").and_then(Value::as_str).map(str::to_string),
        );
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

pub(super) fn chip_continuations(data: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(chips) = node
            .get("chipCloudRenderer")
            .and_then(|c| c.get("chips"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for chip in chips {
            let Some(renderer) = chip.get("chipCloudChipRenderer") else {
                continue;
            };
            let label = normkey(&flatten_text(renderer.get("text")), "");
            let token = renderer
                .get("navigationEndpoint")
                .and_then(|n| n.get("browseSectionListReloadEndpoint"))
                .and_then(|b| b.get("continuation"))
                .and_then(|c| c.get("reloadContinuationData"))
                .and_then(|r| r.get("continuation"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if !label.is_empty() && !token.is_empty() && seen.insert(token.to_string()) {
                out.push((label, token.to_string()));
            }
        }
    }
    out
}

pub(super) fn best_music_thumbnail(val: Option<&Value>) -> Option<String> {
    let val = val?;
    let thumbs = val
        .get("musicThumbnailRenderer")
        .and_then(|r| r.get("thumbnail"))
        .or_else(|| val.get("thumbnail"))
        .unwrap_or(val)
        .get("thumbnails")
        .and_then(Value::as_array)?;
    thumbs
        .iter()
        .filter_map(|t| {
            let url = t.get("url").and_then(Value::as_str)?.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return None;
            }
            let w = t.get("width").and_then(Value::as_u64).unwrap_or(0);
            let h = t.get("height").and_then(Value::as_u64).unwrap_or(0);
            let non_webp = !url.to_ascii_lowercase().contains("webp");
            Some(((w * h, non_webp), url.to_string()))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, url)| url)
}

pub(super) fn extract_header_thumbnail(data: &Value) -> Option<String> {
    if let Some(header) = data.get("header") {
        for key in [
            "musicResponsiveHeaderRenderer",
            "musicDetailHeaderRenderer",
            "musicImmersiveHeaderRenderer",
            "musicVisualHeaderRenderer",
        ] {
            if let Some(renderer) = header.get(key) {
                if let Some(url) = best_music_thumbnail(renderer.get("thumbnail")) {
                    return Some(url);
                }
            }
        }
    }
    if let Some(url) = best_music_thumbnail(data.get("background")) {
        return Some(url);
    }
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        for key in ["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer"] {
            if let Some(renderer) = node.get(key) {
                if let Some(url) = best_music_thumbnail(renderer.get("thumbnail")) {
                    return Some(url);
                }
            }
        }
    }
    None
}

/// Fill gaps in an existing entry from a second sighting of the same release.
pub(super) fn fill_release(prev: &mut YtmReleaseEntry, new: YtmReleaseEntry) {
    if prev.params.is_none() {
        prev.params = new.params;
    }
    if prev.video_id.is_none() {
        prev.video_id = new.video_id;
    }
    if prev.playlist_id.is_none() {
        prev.playlist_id = new.playlist_id;
    }
    if prev.year.is_empty() {
        prev.year = new.year;
    }
    if prev.kind.is_empty() && !new.kind.is_empty() {
        prev.kind = new.kind;
        prev.release_type = new.release_type;
    } else if prev.release_type.is_empty() && !new.release_type.is_empty() {
        prev.release_type = new.release_type;
    }
    if prev.cover_url.is_none() {
        prev.cover_url = new.cover_url;
    }
    prev.explicit |= new.explicit;
}

/// Add a release. No title-based de-duplication: distinct browse IDs always get
/// their own entry, even when their titles normalize to the same key (a `~id`
/// suffix keeps the key unique). The only merge is the *same* browse ID being seen
/// again (e.g. artist-page preview and the full list).
pub(super) fn add_release(
    releases: &mut BTreeMap<String, YtmReleaseEntry>,
    browse_id_index: &mut HashMap<String, String>,
    key: String,
    release: YtmReleaseEntry,
) {
    if !release.browse_id.is_empty() {
        if let Some(existing_key) = browse_id_index.get(&release.browse_id) {
            log_detail(format!(
                "[Catalog] same release seen again, merged: '{}' {}",
                release.title, release.browse_id
            ));
            if let Some(slot) = releases.get_mut(existing_key) {
                fill_release(slot, release);
            }
            return;
        }
    }
    let mut final_key = key.clone();
    if releases.contains_key(&final_key) {
        final_key = format!("{key} ~{}", release.browse_id);
        log_detail(format!(
            "[Catalog] same title key, different release: '{}' {} stored as '{final_key}'",
            release.title, release.browse_id
        ));
    }
    if !release.browse_id.is_empty() {
        browse_id_index.insert(release.browse_id.clone(), final_key.clone());
    }
    releases.insert(final_key, release);
}

#[cfg(test)]
pub(super) fn extract_releases(
    data: &Value,
    artist: &str,
    default_kind: &str,
) -> Vec<(String, YtmReleaseEntry)> {
    extract_releases_labeled(data, artist, default_kind, "page")
}

/// Every album/single/EP tile in `data`, in page order, one entry per tile. Logs
/// each kept tile and each skipped one with the reason.
pub(super) fn extract_releases_labeled(
    data: &Value,
    artist: &str,
    default_kind: &str,
    source: &str,
) -> Vec<(String, YtmReleaseEntry)> {
    let mut out = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    let mut tiles = 0usize;
    let mut skipped = 0usize;

    for node in nodes {
        let Some(item) = node
            .get("musicTwoRowItemRenderer")
            .and_then(Value::as_object)
        else {
            continue;
        };
        tiles += 1;
        let title = flatten_text(item.get("title")).trim().to_string();
        let subtitle = flatten_text(item.get("subtitle")).trim().to_string();
        let Some(endpoint) = item
            .get("navigationEndpoint")
            .and_then(|n| n.get("browseEndpoint"))
        else {
            skipped += 1;
            log_detail(format!(
                "[Catalog] {source}: SKIP '{title}' ({subtitle}): no browseEndpoint"
            ));
            continue;
        };
        let bid = endpoint
            .get("browseId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let page_type = endpoint
            .get("browseEndpointContextSupportedConfigs")
            .and_then(|c| c.get("browseEndpointContextMusicConfig"))
            .and_then(|m| m.get("pageType"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !bid.starts_with("MPREb") || page_type != "MUSIC_PAGE_TYPE_ALBUM" {
            skipped += 1;
            log_detail(format!(
                "[Catalog] {source}: SKIP '{title}' ({subtitle}): browseId='{bid}' pageType='{page_type}'"
            ));
            continue;
        }
        let key = release_key(&title, artist);
        if title.is_empty() || key.is_empty() {
            skipped += 1;
            log_detail(format!("[Catalog] {source}: SKIP {bid}: empty title/key"));
            continue;
        }

        let play = item
            .get("thumbnailOverlay")
            .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
            .and_then(|o| o.get("content"))
            .and_then(|c| c.get("musicPlayButtonRenderer"))
            .and_then(|p| p.get("playNavigationEndpoint"));
        let watch_ep = play.and_then(|p| p.get("watchEndpoint"));
        let watch_pl = play.and_then(|p| p.get("watchPlaylistEndpoint"));
        let video_id = watch_ep
            .and_then(|w| w.get("videoId"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let playlist_id = watch_ep
            .and_then(|w| w.get("playlistId"))
            .or_else(|| watch_pl.and_then(|w| w.get("playlistId")))
            .and_then(Value::as_str)
            .map(str::to_string);
        let cover_url = best_music_thumbnail(item.get("thumbnailRenderer"))
            .or_else(|| best_music_thumbnail(item.get("thumbnail")));

        let year = YEAR_RE
            .find_iter(&subtitle)
            .last()
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let label = subtitle
            .split_once(" • ")
            .map(|(l, _)| l.to_lowercase())
            .unwrap_or_default();
        let rtype = if matches!(label.as_str(), "single" | "ep") {
            label.clone()
        } else {
            default_kind.to_string()
        };

        log_detail(format!(
            "[Catalog] {source}: + '{title}' | {subtitle} | {bid} | key='{key}'"
        ));
        out.push((
            key,
            YtmReleaseEntry {
                title,
                browse_id: bid.to_string(),
                params: endpoint
                    .get("params")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                video_id,
                playlist_id,
                year,
                kind: label,
                release_type: rtype,
                explicit: explicit_badge(item),
                cover_url,
            },
        ));
    }
    if tiles > 0 {
        log_detail(format!(
            "[Catalog] {source}: {tiles} tile(s), {} kept, {skipped} skipped",
            out.len()
        ));
    }
    out
}

pub(super) type SongTuple = (String, String, String, String, bool, Option<String>);

pub(super) fn extract_songs(data: &Value, artist: &str) -> Vec<SongTuple> {
    let mut rows = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node
            .get("musicResponsiveListItemRenderer")
            .and_then(Value::as_object)
        else {
            continue;
        };
        let Some(vid) = item
            .get("playlistItemData")
            .and_then(|p| p.get("videoId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(cols) = item.get("flexColumns").and_then(Value::as_array) else {
            continue;
        };
        if cols.is_empty() {
            continue;
        }
        let title = flatten_text(
            cols[0]
                .get("musicResponsiveListItemFlexColumnRenderer")
                .and_then(|r| r.get("text")),
        )
        .trim()
        .to_string();
        let credited = credited_artists_from_column(cols.get(1));
        let cover_url = best_music_thumbnail(item.get("thumbnail"))
            .or_else(|| best_music_thumbnail(item.get("thumbnailRenderer")));
        let key = release_key(&title, artist);
        if !key.is_empty() {
            rows.push((
                key,
                vid.to_string(),
                title,
                credited,
                explicit_badge(item),
                cover_url,
            ));
        }
    }
    rows
}

pub(super) fn extract_member_rows(data: &Value) -> Vec<YtmMemberRow> {
    let mut rows = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node
            .get("musicResponsiveListItemRenderer")
            .and_then(Value::as_object)
        else {
            continue;
        };
        let Some(vid) = item
            .get("playlistItemData")
            .and_then(|p| p.get("videoId"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let cols = item
            .get("flexColumns")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let title = cols
            .first()
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|r| r.get("text"))
            .map(|t| flatten_text(Some(t)).trim().to_string())
            .unwrap_or_default();
        let artist = credited_artists_from_column(cols.get(1));
        let cover_url = best_music_thumbnail(item.get("thumbnail"))
            .or_else(|| best_music_thumbnail(item.get("thumbnailRenderer")));
        rows.push(YtmMemberRow {
            video_id: Some(vid.to_string()),
            title,
            artist,
            explicit: explicit_badge(item),
            cover_url,
            ..Default::default()
        });
    }
    rows
}

pub(super) fn parse_playlist_duration_secs(text: &str) -> u32 {
    let mut total = 0u32;
    for part in text.trim().split(':') {
        let Ok(n) = part.trim().parse::<u32>() else {
            return 0;
        };
        total = total.saturating_mul(60).saturating_add(n);
    }
    total
}

pub(super) fn extract_playlist_header_title(data: &Value) -> Option<String> {
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        for key in ["musicResponsiveHeaderRenderer", "musicDetailHeaderRenderer"] {
            if let Some(renderer) = node.get(key) {
                let title = flatten_text(renderer.get("title")).trim().to_string();
                if !title.is_empty() {
                    return Some(title);
                }
            }
        }
    }
    None
}

pub(super) fn extract_playlist_tracks_from_page(data: &Value) -> Vec<crate::models::Track> {
    let mut tracks = Vec::new();
    let mut nodes = Vec::new();
    walk_dicts(data, &mut nodes);
    for node in nodes {
        let Some(item) = node
            .get("musicResponsiveListItemRenderer")
            .and_then(Value::as_object)
        else {
            continue;
        };
        let vid = item
            .get("playlistItemData")
            .and_then(|p| p.get("videoId"))
            .and_then(Value::as_str)
            .or_else(|| {
                item.get("overlay")
                    .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                    .and_then(|o| o.get("content"))
                    .and_then(|c| c.get("musicPlayButtonRenderer"))
                    .and_then(|b| b.get("playNavigationEndpoint"))
                    .and_then(|e| e.get("watchEndpoint"))
                    .and_then(|w| w.get("videoId"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("")
            .trim();
        if vid.is_empty() {
            continue;
        }
        let Some(cols) = item.get("flexColumns").and_then(Value::as_array) else {
            continue;
        };
        let title = cols
            .first()
            .map(|c| {
                flatten_text(
                    c.get("musicResponsiveListItemFlexColumnRenderer")
                        .and_then(|r| r.get("text")),
                )
            })
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let artist = credited_artists_from_column(cols.get(1));
        let artist = if artist.is_empty() {
            "Unknown Artist".to_string()
        } else {
            artist
        };
        let album = cols
            .get(2)
            .map(|c| {
                flatten_text(
                    c.get("musicResponsiveListItemFlexColumnRenderer")
                        .and_then(|r| r.get("text")),
                )
            })
            .unwrap_or_default()
            .trim()
            .to_string();
        let duration = item
            .get("fixedColumns")
            .and_then(Value::as_array)
            .and_then(|fc| fc.first())
            .map(|c| {
                flatten_text(
                    c.get("musicResponsiveListItemFixedColumnRenderer")
                        .and_then(|r| r.get("text")),
                )
            })
            .map(|s| parse_playlist_duration_secs(&s))
            .unwrap_or(0);
        let cover_url = best_music_thumbnail(item.get("thumbnail"))
            .or_else(|| best_music_thumbnail(item.get("thumbnailRenderer")))
            .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{vid}/hqdefault.jpg"));

        tracks.push(crate::models::Track {
            id: vid.to_string(),
            title,
            artist,
            album,
            album_artist: None,
            year: String::new(),
            track_number: 0,
            total_tracks: 0,
            duration,
            cover_url,
            preview_url: Some(format!("https://www.youtube.com/watch?v={vid}")),
            not_found_on_youtube: false,
        });
    }
    tracks
}
