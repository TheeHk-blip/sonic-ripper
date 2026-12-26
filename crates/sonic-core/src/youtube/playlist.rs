use super::*;

pub(super) const YOUTUBE_ENRICH_CONCURRENCY: usize = 6;

// Applies one video's album-level data to every track of an album playlist.
// Official album playlists (`OLAK5uy...`) share album, release year and cover
// across all tracks, so the per-track lookups only repeated the same answer.
// The album artist is the playlist's single artist; for a compilation (track
// artists differ) it is "Various Artists" rather than whoever is listed first.
pub(super) fn apply_album_metadata(
    tracks: &mut [Track],
    info: &YtDlpFullEntry,
    playlist_album: &str,
    hints: &[String],
) {
    let album = info
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .unwrap_or(playlist_album)
        .to_string();
    let year = year_from_full_entry(info);
    let cover = pick_best_thumbnail(&info.thumbnails, &info.thumbnail);

    let first_artist = tracks.first().map(|t| t.artist.clone());
    let uniform = tracks
        .iter()
        .all(|t| Some(&t.artist) == first_artist.as_ref());
    let clean_entry_artist = {
        let title = info
            .track
            .as_deref()
            .or(info.title.as_deref())
            .unwrap_or("");
        let filtered = performer_credits(info, hints, title);
        (!filtered.is_empty()).then_some(filtered)
    };
    let album_artist = if uniform {
        clean_entry_artist.or_else(|| first_artist.filter(|a| a != "Unknown Artist"))
    } else {
        Some("Various Artists".to_string())
    };

    for track in tracks.iter_mut() {
        track.album = album.clone();
        if track.year.is_empty() {
            if let Some(year) = &year {
                track.year = year.clone();
            }
        }
        if track.album_artist.is_none() {
            track.album_artist = album_artist.clone();
        }
        if let Some(cover) = &cover {
            track.cover_url = cover.clone();
        }
    }
}

// Backfills release year, album and cover (plus a clean artist/title where
// YouTube Music catalogues the song) for tracks resolved straight from YouTube
// — i.e. when there's no Spotify metadata to draw on at all, such as a pasted
// YouTube playlist link. The track list displays these fields, so this runs at
// analyze time. Needs a non-flat yt-dlp call per track, so it's only worth
// paying for on tracks that are actually going to be used — not disposable
// search-result candidates (see `direct_search_tracks`, which skips this).
//
// `album_name` is `Some` for an album playlist: then ONE lookup (the first
// track) supplies album, year and cover for all of them (`apply_album_metadata`).
// Every lookup is cached by video id (see `fetch_full_video_info`), so the
// download step does not repeat it.
//
// Emits the second half of the combined analyze-progress bar (see
// `run_yt_dlp_streaming`'s `has_second_phase`): listing filled 0–N, this fills N–2N,
// so the bar keeps moving smoothly instead of freezing at "N of N" while this runs.
pub(super) async fn enrich_tracks_with_youtube_metadata(
    app: &HostRef,
    tracks: &mut [Track],
    album_name: Option<&str>,
    hints: &[String],
    ytm_credits: &[String],
) {
    let listing_total = tracks.len() as u32;
    let overall_total = (listing_total * 2).max(1);
    let emit_progress = |done: u32| {
        emit(
            app,
            "analyze-progress",
            AnalyzeProgress {
                completed: listing_total + done,
                total: overall_total,
            },
        );
    };

    let mut album_applied = false;
    if let (Some(album_name), Some(first)) = (album_name, tracks.first()) {
        let (first_id, first_title) = (first.id.clone(), first.title.clone());
        if let Some(info) = fetch_full_video_info(app, &first_id, &first_title).await {
            apply_album_metadata(tracks, &info, album_name, hints);
            album_applied = true;
        }
    }

    let semaphore = Arc::new(Semaphore::new(YOUTUBE_ENRICH_CONCURRENCY));
    let mut handles = Vec::with_capacity(tracks.len());
    for (i, track) in tracks.iter().enumerate() {
        let video_id = track.id.clone();
        let title = track.title.clone();
        let sem = semaphore.clone();
        let app = app.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let info = fetch_full_video_info(&app, &video_id, &title).await;
            (i, info)
        }));
    }

    let mut enrich_completed: u32 = 0;
    for handle in handles {
        if let Ok((i, Some(info))) = handle.await {
            logger::info(format!(
              "[Enrich] \"{}\": artist={:?}, artists={:?}, uploader={:?}, current track.artist={:?}",
              info.title.as_deref().unwrap_or("?"),
              info.artist,
              info.artists,
              info.uploader,
              tracks.get(i).map(|t| t.artist.as_str()),
            ));
            if let Some(track) = tracks.get_mut(i) {
                let raw_title = track.title.clone();
                let info_artist = full_entry_artist(&info);
                let info_performers =
                    performer_credits_with_ytm(&info, hints, ytm_credits, &raw_title);
                let info_track = info
                    .track
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_string);

                if !album_applied {
                    if track.year.is_empty() {
                        if let Some(year) = year_from_full_entry(&info) {
                            track.year = year;
                        }
                    }
                    if let Some(album) = info
                        .album
                        .as_deref()
                        .map(str::trim)
                        .filter(|a| !a.is_empty())
                    {
                        track.album = album.to_string();
                        if track.album_artist.is_none() {
                            track.album_artist = info_artist.clone();
                        }
                    }
                    if let Some(song) = info_track {
                        track.title = song;
                    }
                    if let Some(cover) = pick_best_thumbnail(&info.thumbnails, &info.thumbnail) {
                        track.cover_url = cover;
                    }
                }

                if !info_performers.is_empty() {
                    track.artist = info_performers;
                }
                track.artist = merge_featured_artists(&track.artist, &raw_title);
                track.artist = merge_featured_artists(&track.artist, &track.title);
            }
        }

        enrich_completed += 1;
        emit_progress(enrich_completed);
    }
}

// The artist a channel name implies. "<Artist> - Topic" is YouTube's auto
// channel for official audio, so the suffix is not part of the name (tags and
// filenames used to read "Rema - Topic"). Placeholder Topic channels
// ("Release - Topic") imply no artist at all.
pub(crate) fn artist_from_uploader(uploader: &str) -> Option<String> {
    let name = uploader.trim();
    if name.is_empty() || is_placeholder_topic_channel(name) {
        return None;
    }
    if is_topic_channel(name) {
        // The suffix is ASCII; `get` keeps odd Unicode names from panicking.
        let cut = name.len().checked_sub("- topic".len())?;
        let base = name.get(..cut)?.trim_end();
        return (!base.is_empty()).then(|| base.to_string());
    }
    Some(name.to_string())
}

// A track that came straight from YouTube (pasted video/playlist link or a
// direct search result) carries its own source video: `entries_to_tracks` makes
// its id the video id and its preview_url that video's URL. Spotify tracks get
// a random id, so for them this is `None` and the matcher must search.
//
// The user chose this exact video, so downloads use it as-is instead of
// re-searching with a title/artist taken from the video itself ("X - Song
// (Official Video)" by "Y - Topic").
pub fn source_video_match(track: &Track) -> Option<YoutubeMatch> {
    let video_id = extract_youtube_id(track.preview_url.as_deref()?)?;
    if video_id != track.id {
        return None;
    }
    Some(YoutubeMatch {
        url: format!("https://www.youtube.com/watch?v={video_id}"),
        video_id,
        duration: Some(track.duration),
        thumbnail: None,
        title: Some(track.title.clone()),
        uploader: Some(track.artist.clone()),
    })
}

pub(super) fn entries_to_tracks(entries: Vec<YtDlpFlatEntry>, fallback_title: &str) -> Vec<Track> {
    let matches: Vec<YoutubeMatch> = entries.into_iter().filter_map(entry_to_match).collect();
    let total = matches.len() as u32;

    matches
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let title = m.title.unwrap_or_else(|| fallback_title.to_string());
            let base = m
                .uploader
                .as_deref()
                .and_then(artist_from_uploader)
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let artist = if base == "Unknown Artist" {
                base
            } else {
                merge_featured_artists(&base, &title)
            };
            Track {
                id: m.video_id.clone(),
                title,
                artist,
                album: String::new(),
                album_artist: None,
                year: String::new(),
                track_number: (i as u32) + 1,
                total_tracks: total,
                duration: m.duration.unwrap_or(180),
                cover_url: m.thumbnail.unwrap_or_else(|| FALLBACK_COVER.to_string()),
                preview_url: Some(m.url),
                not_found_on_youtube: false,
            }
        })
        .collect()
}

// Multi-result direct search. Returns up to `DIRECT_SEARCH_LIMIT` tracks.
pub async fn direct_search_tracks(app: &HostRef, query: &str) -> Vec<Track> {
    let entries = run_yt_dlp_search_streaming(app, query, DIRECT_SEARCH_LIMIT).await;
    entries_to_tracks(entries, query)
}

pub async fn resolve_youtube_url(app: &HostRef, url: &str, hints: &[String]) -> Vec<Track> {
    resolve_youtube_url_with_credits(app, url, hints, &[]).await
}

pub async fn resolve_youtube_url_with_credits(
    app: &HostRef,
    url: &str,
    hints: &[String],
    ytm_credits: &[String],
) -> Vec<Track> {
    let Some(video_id) = extract_youtube_id(url) else {
        return Vec::new();
    };
    if let Some(mut track) = crate::ytm_index::fetch_single_track(app, &video_id).await {
        logger::info(format!(
            "[YTM] Indexed track \"{}\" — {} in one pass",
            track.title, track.artist
        ));
        if !hints.is_empty() && track.artist == "Unknown Artist" {
            track.artist = hints.join(", ");
        }
        return vec![track];
    }
    let canonical = format!("https://www.youtube.com/watch?v={video_id}");
    let entries = run_yt_dlp_direct(app, &canonical).await;
    let mut tracks = entries_to_tracks(entries, url);
    enrich_tracks_with_youtube_metadata(app, &mut tracks, None, hints, ytm_credits).await;
    tracks
}

pub(super) fn drop_excluded_tracks(tracks: Vec<Track>, excluded_ids: &[String]) -> Vec<Track> {
    if excluded_ids.is_empty() {
        return tracks;
    }
    let excluded: HashSet<String> = excluded_ids.iter().cloned().collect();
    let mut kept: Vec<Track> = tracks
        .into_iter()
        .filter(|track| !excluded.contains(&track.id))
        .collect();
    let total = kept.len() as u32;
    for (position, track) in kept.iter_mut().enumerate() {
        track.track_number = position as u32 + 1;
        track.total_tracks = total;
    }
    kept
}

pub async fn resolve_youtube_playlist(
    app: &HostRef,
    url: &str,
    hints: &[String],
    excluded_ids: &[String],
) -> (String, bool, Vec<Track>) {
    resolve_youtube_playlist_with_credits(app, url, hints, excluded_ids, &[]).await
}

pub(super) async fn build_flat_playlist_tracks(
    app: &HostRef,
    url: &str,
    excluded_ids: &[String],
) -> (String, bool, Vec<Track>) {
    let Some(playlist_id) = extract_youtube_playlist_id(url) else {
        return (url.to_string(), false, Vec::new());
    };
    let canonical = format!("https://www.youtube.com/playlist?list={playlist_id}");
    let entries = run_yt_dlp_direct_streaming(app, &canonical).await;

    let is_album = playlist_id.starts_with("OLAK5uy");
    let raw_title = entries
        .first()
        .and_then(|e| e.playlist_title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "YouTube Playlist".to_string());
    let playlist_name = raw_title
        .strip_prefix("Album - ")
        .map(str::to_string)
        .unwrap_or(raw_title);

    let tracks = entries_to_tracks(entries, &playlist_name);
    // Filter before any downstream work so duplicate album tracks never get
    // looked up or downloaded.
    let tracks = drop_excluded_tracks(tracks, excluded_ids);
    (playlist_name, is_album, tracks)
}

/// Resolve a YouTube playlist using only `--flat-playlist`, skipping per-track
/// `fetch_full_video_info` lookups.
pub async fn resolve_youtube_playlist_flat(
    app: &HostRef,
    url: &str,
    excluded_ids: &[String],
) -> (String, bool, Vec<Track>) {
    build_flat_playlist_tracks(app, url, excluded_ids).await
}

pub async fn resolve_youtube_playlist_with_credits(
    app: &HostRef,
    url: &str,
    hints: &[String],
    excluded_ids: &[String],
    ytm_credits: &[String],
) -> (String, bool, Vec<Track>) {
    if let Some(playlist_id) = extract_youtube_playlist_id(url) {
        let is_album = playlist_id.starts_with("OLAK5uy");
        if let Some((playlist_name, tracks)) =
            crate::ytm_index::fetch_playlist_tracks(app, &playlist_id).await
        {
            let tracks = drop_excluded_tracks(tracks, excluded_ids);
            if !tracks.is_empty() {
                logger::info(format!(
                    "[YTM] Indexed playlist \"{playlist_name}\" ({} track(s)) in one pass",
                    tracks.len()
                ));
                return (playlist_name, is_album, tracks);
            }
        }
    }

    let (playlist_name, is_album, mut tracks) =
        build_flat_playlist_tracks(app, url, excluded_ids).await;
    // An album playlist shares album/year/cover across tracks: one lookup, not N.
    let album_name = is_album.then_some(playlist_name.as_str());
    enrich_tracks_with_youtube_metadata(app, &mut tracks, album_name, hints, ytm_credits).await;
    (playlist_name, is_album, tracks)
}

pub async fn enrich_track(
    app: &HostRef,
    item: &ScrapedTrackItem,
    id: String,
    track_number: u32,
    total_tracks: u32,
) -> Track {
    let album = item.album.clone().unwrap_or_default();
    let album_artist = item.album_artist.clone();
    let year = item.release_year.clone().unwrap_or_default();

    match search_youtube(app, &item.title, &item.artist).await {
        Some(m) => Track {
            id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            album,
            album_artist,
            year,
            track_number,
            total_tracks,
            duration: item.duration.or(m.duration).unwrap_or(180),
            cover_url: item
                .cover_url
                .clone()
                .or(m.thumbnail)
                .unwrap_or_else(|| FALLBACK_COVER.to_string()),
            preview_url: Some(m.url),
            not_found_on_youtube: false,
        },
        None => Track {
            id,
            title: item.title.clone(),
            artist: item.artist.clone(),
            album,
            album_artist,
            year,
            track_number,
            total_tracks,
            duration: item.duration.unwrap_or(180),
            cover_url: item
                .cover_url
                .clone()
                .unwrap_or_else(|| FALLBACK_COVER.to_string()),
            preview_url: None,
            not_found_on_youtube: true,
        },
    }
}
