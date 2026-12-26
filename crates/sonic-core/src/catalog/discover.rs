use super::*;

/// Discover an artist's YouTube Music catalog, cross-check against Wikipedia
/// and the user's existing local folder, and return selectable items.
pub async fn discover_artist_catalog(
    app: HostRef,
    req: CatalogDiscoverRequest,
) -> AppResult<CatalogDiscoverResult> {
    let raw_artist = req.artist.trim().to_string();
    if raw_artist.is_empty() {
        return Err(AppError::Other(
            "Please enter an artist name, @handle, or UC channel ID.".to_string(),
        ));
    }
    settings::sync_persisted_youtube_cookies(&app).await;

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "discovering",
            completed: 0,
            total: 3,
            current_key: None,
            current_title: &raw_artist,
            item_kind: None,
            item_status: None,
            message: "Loading artist index & state…",
        },
    );

    let explicit_ch = req
        .ytm_channel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let artist_is_channel = explicit_ch.is_none() && looks_like_channel_query(&raw_artist);
    let direct_ch_raw = explicit_ch.or_else(|| artist_is_channel.then_some(raw_artist.as_str()));

    let resolved_direct_ch = match direct_ch_raw {
        Some(raw) => {
            let cid = resolve_channel_argument(&app, raw).await;
            if cid.is_none() {
                return Err(AppError::Other(format!(
                    "Could not resolve YouTube channel '{raw}' to a UC channel ID."
                )));
            }
            cid
        }
        None => None,
    };

    let cache_key = if artist_is_channel {
        resolved_direct_ch
            .clone()
            .unwrap_or_else(|| raw_artist.clone())
    } else {
        raw_artist.clone()
    };

    let state_dir = default_state_dir(Some(&app));
    let artist_slug = slug(&cache_key);
    let state_path = state_dir.join(format!("{artist_slug}.json"));
    let index_path = state_dir.join(format!("{artist_slug}-ytm-index.json"));
    let state = load_artist_state(&state_path).await;

    let max_age_secs = (req.index_age_days.unwrap_or(7) as f64) * 86400.0;
    let mut cached = read_cached_index(&index_path).await;
    if let Some(ref idx) = cached {
        if !idx.artist.eq_ignore_ascii_case(&cache_key) {
            cached = None;
        }
    }

    let channel_id = match resolved_direct_ch {
        Some(cid) => Some(cid),
        None => match cached.as_ref().and_then(|c| c.channel_browse_id.as_deref()) {
            Some(raw) => resolve_channel_argument(&app, raw).await,
            None => None,
        },
    };

    let incomplete_keys = cached
        .as_ref()
        .map(ytm_index::missing_playlist_keys)
        .unwrap_or_default();
    let needs_rebuild = req.refresh_index
        || cached
            .as_ref()
            .map(|idx| !is_fresh(idx, max_age_secs))
            .unwrap_or(true)
        || !incomplete_keys.is_empty()
        || channel_id
            .as_deref()
            .zip(cached.as_ref().and_then(|c| c.channel_browse_id.as_deref()))
            .map(|(want, got)| want != got)
            .unwrap_or(
                channel_id.is_some()
                    && cached
                        .as_ref()
                        .and_then(|c| c.channel_browse_id.as_ref())
                        .is_none(),
            );

    let (mut index, used_cached) = if let Some(idx) = cached.filter(|_| !needs_rebuild) {
        (idx, true)
    } else {
        emit_progress(
            &app,
            CatalogProgressEvent {
                phase: "indexing",
                completed: 1,
                total: 3,
                current_key: None,
                current_title: &raw_artist,
                item_kind: None,
                item_status: None,
                message: "Querying YouTube Music InnerTube catalog…",
            },
        );
        let client = YtmClient::try_load(Some(&app), None).await?;
        let idx = ytm_index::build_index(&client, &cache_key, channel_id.as_deref()).await?;
        let _ = save_cached_index(&index_path, &idx).await;
        (idx, false)
    };

    let artist = if !index.artist_name.is_empty() && (artist_is_channel || channel_id.is_some()) {
        index.artist_name.clone()
    } else {
        raw_artist.clone()
    };
    let artist_folder =
        resolve_artist_folder(&app, &artist, req.artist_folder.as_deref(), &state).await?;

    // Prefetch release members if possible so Singles already on albums are accurately flagged
    let album_member_keys: Vec<String> = index
        .albums
        .iter()
        .filter(|(k, r)| r.release_type != "single" && !index.members.contains_key(*k))
        .map(|(k, _)| k.clone())
        .collect();
    if !album_member_keys.is_empty() {
        if let Ok(client) = YtmClient::try_load(Some(&app), None).await {
            let _ = refresh_release_members(&client, &mut index, &album_member_keys).await;
            let _ = save_cached_index(&index_path, &index).await;
        }
    }

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "wiki",
            completed: 2,
            total: 3,
            current_key: None,
            current_title: &artist,
            item_kind: None,
            item_status: None,
            message: "Checking Wikipedia reference & local artist library…",
        },
    );

    let (wiki_albums, wiki_singles, wiki_summary): (Vec<WikiEntry>, Vec<WikiEntry>, String) =
        match wiki::load_or_fetch_discography(&artist, &state_dir).await {
            Ok((wa, ws)) => {
                let sum = format!(
                    "Wikipedia reference: {} release(s), {} single(s)",
                    wa.len(),
                    ws.len()
                );
                (wa, ws, sum)
            }
            Err(e) => (
                Vec::new(),
                Vec::new(),
                format!("Wikipedia unavailable ({e}); using full YTM catalog"),
            ),
        };

    let wiki_album_keys: HashSet<String> = wiki_albums
        .iter()
        .filter(|w| !is_dub_release(&w.title) && !is_rerelease(&w.title))
        .map(|w| album_index_key(&w.title, &artist))
        .collect();
    let wiki_single_keys: HashSet<String> = wiki_singles
        .iter()
        .filter(|w| !is_dub_release(&w.title) && !is_rerelease(&w.title))
        .map(|w| normkey(&w.title, &artist))
        .collect();

    let wiki_albums_matched_any = index.albums.iter().any(|(k, r)| {
        r.release_type != "single"
            && !is_dub_release(&r.title)
            && !is_rerelease(&r.title)
            && wiki_album_keys.contains(k)
    });
    let wiki_singles_matched_any = index.albums.iter().any(|(k, r)| {
        r.release_type == "single"
            && !is_dub_release(&r.title)
            && !is_rerelease(&r.title)
            && wiki_single_keys.contains(k)
    });

    let disk_album_titles = if artist_folder.is_dir() {
        scan_disk_album_titles(&app, &artist_folder).await
    } else {
        HashSet::new()
    };
    let explicit_pref = req.explicit_preference;
    // Keep the on-disk cached index neutral; apply explicit/clean dedupe only in memory.
    if let Some(prefer_explicit) = explicit_pref.prefer_explicit() {
        ytm_index::prune_duplicate_members_in_memory(&mut index, &artist, Some(prefer_explicit));
    }

    let member_title_map = build_member_title_map(&index);
    let member_vid_map: HashMap<String, (String, String)> = {
        let mut m = HashMap::new();
        for (rkey, rows) in &index.members {
            if let Some(rel) = index.albums.get(rkey) {
                if rel.release_type != "single" {
                    let rt = if rel.release_type.is_empty() {
                        "album"
                    } else {
                        rel.release_type.as_str()
                    };
                    for row in rows {
                        if let Some(vid) = row.video_id.as_deref() {
                            m.entry(vid.to_string())
                                .or_insert_with(|| (rt.to_string(), rel.title.clone()));
                        }
                    }
                }
            }
        }
        m
    };

    let member_explicit_map = build_member_explicit_map(&index);

    let mut albums_out = Vec::new();
    let mut singles_out = Vec::new();

    let disk_scan_root = artist_folder.clone();
    let disk_scan_artist = artist.clone();
    let existing_disk = tokio::task::spawn_blocking(move || {
        scan_existing_disk_catalog(&disk_scan_root, &disk_scan_artist)
    })
    .await
    .unwrap_or_else(|_| ExistingDiskCatalog {
        singles: Vec::new(),
        albums: HashMap::new(),
    });

    for (key, rel) in &index.albums {
        let title = rel.title.trim().to_string();
        if title.is_empty() {
            continue;
        }
        let is_dub_re = is_dub_release(&title) || is_rerelease(&title);
        if rel.release_type == "single" {
            let wiki_matched = wiki_single_keys.contains(key);
            let st_rec = state.singles.get(&title);
            let mut status = st_rec
                .map(|r| r.status.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "pending".to_string());
            let mut disk_loc = st_rec
                .map(|r| r.file.clone())
                .filter(|f| is_safe_rel_path(f) && artist_folder.join("SINGLES").join(f).exists());
            let mut err_msg = st_rec.and_then(|r| r.error.clone());

            if status == "downloaded" && disk_loc.is_none() {
                status = "pending".to_string();
            }
            if status == "pending" || status == "failed" || status == "unresolved" {
                let vid_hit = rel
                    .video_id
                    .as_deref()
                    .and_then(|vid| member_vid_map.get(vid));
                let nk_title = normkey(&title, "");
                let title_hit = member_title_map.get(&nk_title);
                let overrides_album = single_overrides_album_variant(
                    &title,
                    rel.explicit,
                    &member_explicit_map,
                    explicit_pref,
                );
                if let Some((_rt, album_title)) = vid_hit.or(if overrides_album {
                    None
                } else {
                    title_hit
                }) {
                    status = "album_track".to_string();
                    disk_loc = Some(format!("In {album_title}"));
                    err_msg = None;
                } else if !overrides_album && disk_album_titles.contains(&nk_title) {
                    status = "album_track".to_string();
                    disk_loc = Some("Already in an album folder".to_string());
                    err_msg = None;
                } else if !nk_title.is_empty() {
                    if let Some((_, fname)) = existing_disk
                        .singles
                        .iter()
                        .find(|(stem_nk, _)| stem_nk.contains(&nk_title))
                    {
                        status = "on_disk".to_string();
                        disk_loc = Some(fname.clone());
                        err_msg = None;
                    }
                }
            }

            let recommended = !is_dub_re
                && (!wiki_singles_matched_any || wiki_matched)
                && matches!(status.as_str(), "pending" | "failed" | "unresolved");

            let cover_url = rel
                .cover_url
                .clone()
                .or_else(|| {
                    rel.video_id
                        .as_deref()
                        .and_then(|vid| index.videos.get(vid).and_then(|v| v.cover_url.clone()))
                })
                .or_else(|| index.tracks.get(key).and_then(|t| t.cover_url.clone()));

            let video_id = rel
                .video_id
                .clone()
                .or_else(|| {
                    index
                        .tracks
                        .get(key)
                        .map(|t| t.video_id.clone())
                        .filter(|v| !v.is_empty())
                })
                .or_else(|| {
                    index
                        .members
                        .get(key)
                        .and_then(|rows| rows.iter().find_map(|m| m.video_id.clone()))
                });

            singles_out.push(CatalogItem {
                key: key.clone(),
                kind: "single".to_string(),
                title,
                year: rel.year.clone(),
                playlist_id: rel.playlist_id.clone(),
                video_id,
                cover_url,
                explicit: rel.explicit,
                track_count: 1,
                tracks: Vec::new(),
                status,
                disk_location: disk_loc,
                wiki_matched,
                is_dub_or_reissue: is_dub_re,
                recommended,
                error: err_msg,
            });
        } else {
            let kind = if rel.release_type == "ep" {
                "ep".to_string()
            } else {
                "album".to_string()
            };
            let wiki_matched = wiki_album_keys.contains(key);
            let st_rec = state.albums.get(&title);
            let mut status = st_rec
                .map(|r| r.status.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "pending".to_string());
            let mut disk_loc = st_rec
                .map(|r| r.folder.clone())
                .filter(|f| is_safe_rel_path(f) && artist_folder.join(f).is_dir());
            let mut err_msg = st_rec.and_then(|r| r.error.clone());

            if status == "downloaded" && disk_loc.is_none() {
                status = "pending".to_string();
            }
            if status == "pending" || status == "failed" || status == "unresolved" {
                let want = album_key(&title, &artist);
                if let Some(rel_dir) = existing_disk.albums.get(&want) {
                    status = "on_disk".to_string();
                    disk_loc = Some(rel_dir.clone());
                    err_msg = None;
                }
            }
            let member_rows = index.members.get(key);
            let tracks: Vec<CatalogTrackPreview> = member_rows
                .map(|rows| {
                    let excluded = select_variant_exclusion_indices(
                        rows,
                        explicit_pref,
                        |m| m.title.as_str(),
                        |m| m.explicit,
                    );
                    rows.iter()
                        .enumerate()
                        .filter(|(idx, _)| !excluded.contains(idx))
                        .map(|(_, m)| CatalogTrackPreview {
                            title: m.title.clone(),
                            artist: m.artist.clone(),
                            video_id: m.video_id.clone(),
                            explicit: m.explicit,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let track_count = tracks.len();
            let cover_url = rel.cover_url.clone().or_else(|| {
                member_rows.and_then(|rows| rows.iter().find_map(|m| m.cover_url.clone()))
            });
            let recommended = !is_dub_re
                && (!wiki_albums_matched_any || wiki_matched)
                && matches!(status.as_str(), "pending" | "failed" | "unresolved");

            albums_out.push(CatalogItem {
                key: key.clone(),
                kind,
                title,
                year: rel.year.clone(),
                playlist_id: rel.playlist_id.clone(),
                video_id: rel.video_id.clone(),
                cover_url,
                explicit: rel.explicit,
                track_count,
                tracks,
                status,
                disk_location: disk_loc,
                wiki_matched,
                is_dub_or_reissue: is_dub_re,
                recommended,
                error: err_msg,
            });
        }
    }

    if explicit_pref != ExplicitPreference::KeepAll {
        let album_candidates: Vec<AlbumVariantCandidate<'_>> = albums_out
            .iter()
            .map(|a| AlbumVariantCandidate {
                key: a.key.as_str(),
                kind: a.kind.as_str(),
                title: a.title.as_str(),
                year: a.year.as_str(),
                explicit: a.explicit,
                members: index
                    .members
                    .get(&a.key)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            })
            .collect();
        let excluded_albums = select_album_pair_exclusion_keys(&album_candidates, explicit_pref);
        for item in &mut albums_out {
            if excluded_albums.contains(&item.key)
                && matches!(item.status.as_str(), "pending" | "failed" | "unresolved")
            {
                item.status = "skipped_variant".to_string();
                item.recommended = false;
            }
        }

        let single_excluded = select_variant_exclusion_indices(
            &singles_out,
            explicit_pref,
            |s| s.title.as_str(),
            |s| s.explicit,
        );
        for (idx, item) in singles_out.iter_mut().enumerate() {
            if single_excluded.contains(&idx)
                && matches!(item.status.as_str(), "pending" | "failed" | "unresolved")
            {
                item.status = "skipped_variant".to_string();
                item.recommended = false;
            }
        }
    }

    albums_out.sort_by(|a, b| a.year.cmp(&b.year).then_with(|| a.title.cmp(&b.title)));
    singles_out.sort_by(|a, b| a.year.cmp(&b.year).then_with(|| a.title.cmp(&b.title)));

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "ready",
            completed: 3,
            total: 3,
            current_key: None,
            current_title: &artist,
            item_kind: None,
            item_status: None,
            message: "Catalog ready.",
        },
    );

    let index_warning = release_id_warning(&index);
    let display_artist = if index.artist_name.is_empty() {
        artist.clone()
    } else {
        index.artist_name.clone()
    };

    Ok(CatalogDiscoverResult {
        artist: cache_key,
        display_artist,
        artist_folder: artist_folder.to_string_lossy().into_owned(),
        channel_id: index.channel_browse_id,
        channel_name: index.channel_name,
        used_cached_index: used_cached,
        index_warning,
        wiki_summary,
        albums: albums_out,
        singles: singles_out,
    })
}
