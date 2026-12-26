use super::*;

pub(super) async fn fix_album_year_and_tags(
    app: &HostRef,
    folder: PathBuf,
    year: &str,
    title: &str,
) -> PathBuf {
    if year.trim().is_empty() {
        return folder;
    }
    let clean_name = sanitize_filename(title);
    let target = folder
        .parent()
        .map(|p| p.join(format!("{year} - {clean_name}")))
        .unwrap_or_else(|| folder.clone());
    let mut current = folder;
    if current != target && !target.exists() && tokio::fs::rename(&current, &target).await.is_ok() {
        current = target;
    }
    let current_for_scan = current.clone();
    let files = tokio::task::spawn_blocking(move || collect_audio_files_shallow(&current_for_scan))
        .await
        .unwrap_or_default();
    for file in files {
        if let Ok(tags) = probe_audio_tags(app, &file).await {
            if probe_tag_value(&tags, "date").as_deref() != Some(year) {
                let _ = retag_file(
                    app.clone(),
                    file,
                    vec![("date".to_string(), year.to_string())],
                )
                .await;
            }
        }
    }
    current
}

/// Download selected albums, EPs, and singles for an artist catalog directly into
/// `<artist_folder>` with YTM credits, flat duplicate pruning, and incremental state.
pub async fn download_artist_catalog(
    app: HostRef,
    req: CatalogDownloadRequest,
) -> AppResult<CatalogDownloadResult> {
    settings::sync_persisted_youtube_cookies(&app).await;
    let artist = req.artist.trim().to_string();
    let root = PathBuf::from(req.artist_folder.trim());
    tokio::fs::create_dir_all(&root).await?;
    let root_for_cleanup = root.clone();
    let stale_removed =
        tokio::task::spawn_blocking(move || cleanup_stale_work_dirs(&root_for_cleanup))
            .await
            .unwrap_or(0);
    if stale_removed > 0 {
        crate::logger::info(format!(
            "[Catalog] Cleaned up {stale_removed} stale .download-* staging folder(s) in {}",
            root.display()
        ));
    }

    let token = CancellationToken::new();
    register_catalog_token(token.clone());
    let _catalog_guard = CatalogTokenGuard;

    let state_dir = default_state_dir(Some(&app));
    let artist_slug = slug(&artist);
    let state_path = state_dir.join(format!("{artist_slug}.json"));
    let index_path = state_dir.join(format!("{artist_slug}-ytm-index.json"));

    let mut state = load_artist_state(&state_path).await;
    state.root = Some(root.to_string_lossy().into_owned());
    let mut index = read_cached_index(&index_path).await.ok_or_else(|| {
        AppError::Other("YTM artist index cache missing; run Discover first.".to_string())
    })?;

    let display_artist = req
        .display_artist
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!index.artist_name.is_empty()).then_some(index.artist_name.as_str()))
        .unwrap_or(&artist)
        .to_string();

    let total_items = req.selected_album_keys.len() + req.selected_single_keys.len();
    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: "downloading",
            completed: 0,
            total: total_items,
            current_key: None,
            current_title: &display_artist,
            item_kind: None,
            item_status: None,
            message: "Preparing catalog download…",
        },
    );

    // Only fetch release members missing from the cached index, overlapped
    // with the local disk scan so downloads start without redundant waits.
    let missing_member_keys: Vec<String> = req
        .selected_album_keys
        .iter()
        .filter(|k| !index.members.contains_key(*k))
        .cloned()
        .collect();
    let (ytm_client, disk_album_titles) = tokio::join!(
        async {
            if missing_member_keys.is_empty() && index.flat_dedupe {
                None
            } else {
                YtmClient::try_load(Some(&app), None).await.ok()
            }
        },
        scan_disk_album_titles(&app, &root)
    );
    let mut index_dirty = false;
    if !missing_member_keys.is_empty() {
        if let Some(ref client) = ytm_client {
            if refresh_release_members(client, &mut index, &missing_member_keys)
                .await
                .is_ok()
            {
                index_dirty = true;
            }
        }
    }
    if index_dirty || !index.flat_dedupe {
        let _ = prune_duplicate_members(ytm_client.as_ref(), &mut index, &artist, false).await;
        let _ = save_cached_index(&index_path, &index).await;
    }

    let selected_album_set: HashSet<String> = req.selected_album_keys.iter().cloned().collect();
    let explicit_pref = req.explicit_preference;
    // Keep the on-disk cached index neutral; apply explicit/clean dedupe only in memory.
    if let Some(prefer_explicit) = explicit_pref.prefer_explicit() {
        ytm_index::prune_duplicate_members_in_memory(&mut index, &artist, Some(prefer_explicit));
    }
    let member_title_map = build_member_title_map(&index);
    let member_explicit_map = build_member_explicit_map(&index);

    let excluded_album_keys: HashSet<String> = if explicit_pref != ExplicitPreference::KeepAll {
        let candidates: Vec<AlbumVariantCandidate<'_>> = req
            .selected_album_keys
            .iter()
            .filter_map(|k| {
                let rel = index.albums.get(k)?;
                let kind = if rel.release_type == "ep" {
                    "ep"
                } else {
                    "album"
                };
                Some(AlbumVariantCandidate {
                    key: k.as_str(),
                    kind,
                    title: rel.title.as_str(),
                    year: rel.year.as_str(),
                    explicit: rel.explicit,
                    members: index.members.get(k).map(Vec::as_slice).unwrap_or(&[]),
                })
            })
            .collect();
        select_album_pair_exclusion_keys(&candidates, explicit_pref)
    } else {
        HashSet::new()
    };

    let concurrency = settings::resolve_batch_concurrency(&app, req.concurrency)
        .await
        .max(1)
        .min(DEFAULT_BATCH_CONCURRENCY.max(8));
    let embed_id3_tags = req.embed_id3_tags.unwrap_or(true);
    let auto_fix_year = req.auto_fix_year.unwrap_or(true);

    let mut completed_items = 0usize;
    let mut albums_downloaded = 0usize;
    let mut albums_skipped = 0usize;
    let mut albums_failed = 0usize;
    let mut singles_downloaded = 0usize;
    let mut singles_skipped = 0usize;
    let mut singles_failed = 0usize;
    let mut outcomes = Vec::new();

    // 1. Download selected Albums & EPs
    for rel_key in &req.selected_album_keys {
        if token.is_cancelled() {
            break;
        }
        let Some(rel) = index.albums.get(rel_key).cloned() else {
            continue;
        };
        let rtype = if rel.release_type == "ep" {
            "ep"
        } else {
            "album"
        };
        if excluded_album_keys.contains(rel_key) {
            albums_skipped += 1;
            completed_items += 1;
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some("skipped_variant"),
                    message: &format!(
                        "Skipped {} '{}' (duplicate explicit/clean edition)",
                        rtype.to_uppercase(),
                        rel.title
                    ),
                },
            );
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: "skipped_variant".into(),
                location: None,
                error: None,
            });
            continue;
        }
        let album_root = if rtype == "ep" {
            root.join("EP")
        } else {
            root.clone()
        };
        let _ = tokio::fs::create_dir_all(&album_root).await;

        emit_progress(
            &app,
            CatalogProgressEvent {
                phase: "downloading",
                completed: completed_items,
                total: total_items,
                current_key: Some(rel_key),
                current_title: &rel.title,
                item_kind: Some(rtype),
                item_status: Some("downloading"),
                message: &format!("Preparing {} '{}'…", rtype.to_uppercase(), rel.title),
            },
        );

        if let Some(existing) = find_existing_album(&root, &rel.title, &artist) {
            let final_dir = if auto_fix_year {
                fix_album_year_and_tags(&app, existing, &rel.year, &rel.title).await
            } else {
                existing
            };
            let rel_folder = final_dir
                .strip_prefix(&root)
                .unwrap_or(&final_dir)
                .to_string_lossy()
                .replace('\\', "/");
            state.albums.insert(
                rel.title.clone(),
                AlbumStateRecord {
                    status: "downloaded".into(),
                    year: rel.year.clone(),
                    release_type: rtype.into(),
                    folder: rel_folder.clone(),
                    playlist: rel.playlist_id.clone().unwrap_or_default(),
                    release_key: rel_key.clone(),
                    explicit: Some(rel.explicit),
                    error: None,
                },
            );
            let _ = save_artist_state(&state_path, &state).await;
            albums_skipped += 1;
            completed_items += 1;
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some("on_disk"),
                    message: &format!("{} '{}' already on disk", rtype.to_uppercase(), rel.title),
                },
            );
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: "on_disk".into(),
                location: Some(rel_folder),
                error: None,
            });
            continue;
        }

        let mut playlist_id = rel.playlist_id.clone();
        if playlist_id.is_none() && !rel.browse_id.is_empty() {
            let lazy_client = match &ytm_client {
                Some(c) => Some(c.clone()),
                None => YtmClient::try_load(Some(&app), None).await.ok(),
            };
            if let Some(ref client) = lazy_client {
                if let Some((pid, _, _)) = ytm_index::album_playlist(client, &rel.browse_id).await {
                    playlist_id = Some(pid);
                }
            }
        }
        let Some(pid) = playlist_id else {
            albums_failed += 1;
            completed_items += 1;
            let msg = "No playlist ID found for release".to_string();
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some("failed"),
                    message: &format!("{} '{}': {}", rtype.to_uppercase(), rel.title, msg),
                },
            );
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: "failed".into(),
                location: None,
                error: Some(msg),
            });
            continue;
        };

        // Compute flat duplicate exclusions + explicit flags for this album
        let mut exclude_vids: Vec<String> = Vec::new();
        if let Some(excluded_rows) = index.excluded_members.get(rel_key) {
            for val in excluded_rows {
                let row_opt = val
                    .get("row")
                    .and_then(|r| serde_json::from_value::<ytm_index::YtmMemberRow>(r.clone()).ok())
                    .or_else(|| {
                        serde_json::from_value::<ytm_index::YtmMemberRow>(val.clone()).ok()
                    });
                if let Some(row) = row_opt {
                    let owner_key = row
                        .owner_key
                        .as_deref()
                        .and_then(|ok| index.track_owners.get(ok))
                        .map(|o| o.key.as_str());
                    let on_disk = disk_album_titles.contains(&normkey(&row.title, ""));
                    if owner_key
                        .map(|k| selected_album_set.contains(k))
                        .unwrap_or(false)
                        || on_disk
                    {
                        if let Some(vid) = row.video_id {
                            if !exclude_vids.contains(&vid) {
                                exclude_vids.push(vid);
                            }
                        }
                    }
                }
            }
        }
        let members = index.members.get(rel_key).cloned().unwrap_or_default();
        for m in &members {
            if disk_album_titles.contains(&normkey(&m.title, "")) {
                if let Some(ref vid) = m.video_id {
                    if !exclude_vids.contains(vid) {
                        exclude_vids.push(vid.clone());
                    }
                }
            }
        }

        let variant_excluded_idxs = select_variant_exclusion_indices(
            &members,
            explicit_pref,
            |m| m.title.as_str(),
            |m| m.explicit,
        );
        let non_variant_kept: Vec<usize> = {
            let base_exclude: HashSet<&str> = exclude_vids.iter().map(String::as_str).collect();
            members
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    let vid_str = m.video_id.as_deref().unwrap_or("");
                    vid_str.is_empty() || !base_exclude.contains(vid_str)
                })
                .map(|(idx, _)| idx)
                .collect()
        };
        let active_variant_excluded: HashSet<usize> = {
            let remaining = non_variant_kept
                .iter()
                .filter(|idx| !variant_excluded_idxs.contains(idx))
                .count();
            // Safety guard: never drop every remaining track on an album.
            if remaining == 0 && !non_variant_kept.is_empty() {
                HashSet::new()
            } else {
                variant_excluded_idxs
            }
        };
        for &idx in &active_variant_excluded {
            if let Some(ref vid) = members[idx].video_id {
                if !vid.is_empty() && !exclude_vids.contains(vid) {
                    exclude_vids.push(vid.clone());
                }
            }
        }

        let exclude_set: HashSet<&str> = exclude_vids.iter().map(String::as_str).collect();
        let mut track_tags: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (idx, m) in members.iter().enumerate() {
            if active_variant_excluded.contains(&idx) {
                continue;
            }
            let vid_str = m.video_id.as_deref().unwrap_or("");
            if !vid_str.is_empty() && exclude_set.contains(vid_str) {
                continue;
            }
            let key = if !vid_str.is_empty() {
                vid_str
            } else {
                m.title.as_str()
            };
            if !key.is_empty() {
                track_tags.insert(
                    key.to_string(),
                    vec![
                        ("explicit".into(), if m.explicit { "1" } else { "0" }.into()),
                        (
                            "itunesadvisory".into(),
                            if m.explicit { "1" } else { "0" }.into(),
                        ),
                    ],
                );
            }
        }

        let hints = vec![display_artist.clone(), artist.clone()];
        let kept_members: Vec<&ytm_index::YtmMemberRow> = members
            .iter()
            .enumerate()
            .filter(|(idx, m)| {
                if active_variant_excluded.contains(idx) {
                    return false;
                }
                let vid_str = m.video_id.as_deref().unwrap_or("");
                vid_str.is_empty() || !exclude_set.contains(vid_str)
            })
            .map(|(_, m)| m)
            .collect();

        let had_excluded_members = index
            .excluded_members
            .get(rel_key)
            .is_some_and(|v| !v.is_empty());
        let mut tracks: Vec<Track> = if !members.is_empty()
            && kept_members
                .iter()
                .all(|m| m.video_id.as_deref().is_some_and(|v| !v.is_empty()))
        {
            let total = kept_members.len() as u32;
            kept_members
                .into_iter()
                .enumerate()
                .map(|(idx, m)| {
                    let vid = m.video_id.clone().unwrap_or_default();
                    let raw_artist = if !m.artist.is_empty() {
                        m.artist.clone()
                    } else {
                        index
                            .videos
                            .get(&vid)
                            .map(|v| v.artist.clone())
                            .filter(|a| !a.is_empty())
                            .unwrap_or_else(|| display_artist.clone())
                    };
                    let cover_url = m
                        .cover_url
                        .clone()
                        .or_else(|| index.videos.get(&vid).and_then(|v| v.cover_url.clone()))
                        .or_else(|| rel.cover_url.clone())
                        .unwrap_or_default();
                    Track {
                        id: vid.clone(),
                        title: if m.title.is_empty() {
                            rel.title.clone()
                        } else {
                            m.title.clone()
                        },
                        artist: raw_artist,
                        album: rel.title.clone(),
                        album_artist: Some(display_artist.clone()),
                        year: rel.year.clone(),
                        track_number: (idx as u32) + 1,
                        total_tracks: total,
                        duration: 0,
                        cover_url,
                        preview_url: Some(format!("https://www.youtube.com/watch?v={vid}")),
                        not_found_on_youtube: false,
                    }
                })
                .collect()
        } else if (!members.is_empty() || had_excluded_members) && kept_members.is_empty() {
            Vec::new()
        } else {
            // Fallback when the index has no member list for this release:
            // list the playlist flat without running fetch_full_video_info.
            let pl_url = format!("https://music.youtube.com/playlist?list={pid}");
            let (_, _, mut flat_tracks) =
                crate::youtube::resolve_youtube_playlist_flat(&app, &pl_url, &exclude_vids).await;
            for t in &mut flat_tracks {
                if t.album.is_empty() {
                    t.album = rel.title.clone();
                }
                if t.year.is_empty() {
                    t.year = rel.year.clone();
                }
                if t.album_artist.is_none() {
                    t.album_artist = Some(display_artist.clone());
                }
                if t.cover_url.is_empty() {
                    if let Some(ref cover) = rel.cover_url {
                        t.cover_url = cover.clone();
                    }
                }
            }
            flat_tracks
        };
        if tracks.is_empty() {
            albums_skipped += 1;
            completed_items += 1;
            continue;
        }
        for t in &mut tracks {
            register_catalog_track(&t.id);
        }

        let mut extra_tags = vec![
            ("release_type".to_string(), rtype.to_string()),
            ("musicbrainz_albumtype".to_string(), rtype.to_string()),
            (
                "explicit".to_string(),
                if rel.explicit { "1" } else { "0" }.to_string(),
            ),
            (
                "itunesadvisory".to_string(),
                if rel.explicit { "1" } else { "0" }.to_string(),
            ),
        ];
        if !rel.year.is_empty() {
            extra_tags.push(("date".to_string(), rel.year.clone()));
        }

        let folder_label = if rel.year.is_empty() {
            sanitize_filename(&rel.title)
        } else {
            format!("{} - {}", rel.year, sanitize_filename(&rel.title))
        };
        let target_dir = album_root.join(&folder_label);
        let work_dir = match tempfile::Builder::new()
            .prefix(".download-")
            .tempdir_in(&album_root)
        {
            Ok(d) => d,
            Err(e) => {
                albums_failed += 1;
                completed_items += 1;
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "failed".into(),
                    location: None,
                    error: Some(e.to_string()),
                });
                continue;
            }
        };
        let _work_dir_guard = ActiveWorkDirGuard::new(work_dir.path().to_path_buf());

        let sem = Arc::new(Semaphore::new(concurrency));
        let mut join_set = tokio::task::JoinSet::new();
        let total_tracks = tracks.len();
        let worker_share = concurrency.min(total_tracks.max(1)).max(1);
        emit_progress(
            &app,
            CatalogProgressEvent {
                phase: "downloading",
                completed: completed_items,
                total: total_items,
                current_key: Some(rel_key),
                current_title: &rel.title,
                item_kind: Some(rtype),
                item_status: Some("downloading"),
                message: &format!("{}: 0/{total_tracks} track(s) done", rel.title),
            },
        );
        for track in tracks {
            let app_c = app.clone();
            let sem_c = sem.clone();
            let opts = DownloadTrackArgs {
                format: req.format.clone(),
                bitrate: req.bitrate.clone(),
                sample_rate: req.sample_rate.clone(),
                video_quality: req.video_quality.clone(),
                ytdlp_clients: None,
                naming_pattern: "number_title".to_string(),
                embed_id3_tags,
                album_folder: None,
                folder_naming_pattern: None,
                is_album: true,
                album_name: Some(rel.title.clone()),
                extra_tags: extra_tags.clone(),
                track_tags: track_tags.clone(),
                output_dir_override: Some(work_dir.path().to_path_buf()),
                worker_share: Some(worker_share),
                clean_credits: true,
                performer_hints: hints.clone(),
                skip_metadata_lookup: true,
            };
            let tok_c = token.clone();
            join_set.spawn(async move {
                let Ok(_permit) = sem_c.acquire_owned().await else {
                    return Err(AppError::Cancelled);
                };
                if tok_c.is_cancelled() {
                    return Err(AppError::Cancelled);
                }
                download_track(app_c, track, opts).await
            });
        }

        let mut ok_count = 0usize;
        let mut last_err: Option<String> = None;
        let mut auth_err: Option<AppError> = None;
        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(_)) => ok_count += 1,
                Ok(Err(e)) => {
                    if e.is_auth_error() {
                        auth_err = Some(e);
                        token.cancel();
                        join_set.abort_all();
                        break;
                    }
                    last_err = Some(e.to_string());
                }
                Err(e) => last_err = Some(e.to_string()),
            }
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some("downloading"),
                    message: &format!("{}: {ok_count}/{total_tracks} track(s) done", rel.title),
                },
            );
        }
        if let Some(err) = auth_err {
            return Err(err);
        }

        let work_path = work_dir.path().to_path_buf();
        let downloaded_files =
            tokio::task::spawn_blocking(move || collect_audio_files_shallow(&work_path))
                .await
                .unwrap_or_default();
        if !token.is_cancelled() && !downloaded_files.is_empty() {
            if target_dir.exists()
                || tokio::fs::rename(work_dir.path(), &target_dir)
                    .await
                    .is_err()
            {
                let _ = tokio::fs::create_dir_all(&target_dir).await;
                for f in downloaded_files {
                    if let Some(name) = f.file_name() {
                        let dest = target_dir.join(name);
                        if !dest.exists() {
                            let _ = tokio::fs::rename(&f, &dest).await;
                        }
                    }
                }
            }
            let final_dir = if auto_fix_year {
                fix_album_year_and_tags(&app, target_dir.clone(), &rel.year, &rel.title).await
            } else {
                target_dir.clone()
            };
            let rel_folder = final_dir
                .strip_prefix(&root)
                .unwrap_or(&final_dir)
                .to_string_lossy()
                .replace('\\', "/");
            if ok_count == total_tracks {
                state.albums.insert(
                    rel.title.clone(),
                    AlbumStateRecord {
                        status: "downloaded".into(),
                        year: rel.year.clone(),
                        release_type: rtype.into(),
                        folder: rel_folder.clone(),
                        playlist: pid,
                        release_key: rel_key.clone(),
                        explicit: Some(rel.explicit),
                        error: None,
                    },
                );
                let _ = save_artist_state(&state_path, &state).await;
                albums_downloaded += 1;
                completed_items += 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(rel_key),
                        current_title: &rel.title,
                        item_kind: Some(rtype),
                        item_status: Some("downloaded"),
                        message: &format!("Downloaded {} '{}'", rtype.to_uppercase(), rel.title),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "downloaded".into(),
                    location: Some(rel_folder),
                    error: None,
                });
            } else {
                let failed_count = total_tracks.saturating_sub(ok_count);
                let err_str = format!(
                    "Partial download ({failed_count}/{total_tracks} track(s) failed){}",
                    last_err
                        .as_deref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                );
                state.albums.insert(
                    rel.title.clone(),
                    AlbumStateRecord {
                        status: "failed".into(),
                        year: rel.year.clone(),
                        release_type: rtype.into(),
                        folder: rel_folder.clone(),
                        playlist: pid,
                        release_key: rel_key.clone(),
                        explicit: Some(rel.explicit),
                        error: Some(err_str.clone()),
                    },
                );
                let _ = save_artist_state(&state_path, &state).await;
                albums_failed += 1;
                completed_items += 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(rel_key),
                        current_title: &rel.title,
                        item_kind: Some(rtype),
                        item_status: Some("failed"),
                        message: &format!("{} '{}': {}", rtype.to_uppercase(), rel.title, err_str),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: rel_key.clone(),
                    title: rel.title.clone(),
                    kind: rtype.into(),
                    status: "failed".into(),
                    location: Some(rel_folder),
                    error: Some(err_str),
                });
            }
        } else {
            albums_failed += 1;
            completed_items += 1;
            let err_str = last_err.unwrap_or_else(|| "Download failed".to_string());
            let fail_status = if token.is_cancelled() {
                "cancelled"
            } else {
                "failed"
            };
            emit_progress(
                &app,
                CatalogProgressEvent {
                    phase: "downloading",
                    completed: completed_items,
                    total: total_items,
                    current_key: Some(rel_key),
                    current_title: &rel.title,
                    item_kind: Some(rtype),
                    item_status: Some(fail_status),
                    message: &format!("{} '{}': {}", rtype.to_uppercase(), rel.title, err_str),
                },
            );
            state.albums.insert(
                rel.title.clone(),
                AlbumStateRecord {
                    status: fail_status.into(),
                    year: rel.year.clone(),
                    release_type: rtype.into(),
                    playlist: pid,
                    release_key: rel_key.clone(),
                    error: Some(err_str.clone()),
                    ..Default::default()
                },
            );
            let _ = save_artist_state(&state_path, &state).await;
            outcomes.push(CatalogItemOutcome {
                key: rel_key.clone(),
                title: rel.title.clone(),
                kind: rtype.into(),
                status: fail_status.into(),
                location: None,
                error: Some(err_str),
            });
        }
    }

    // 2. Download selected Singles (filtering duplicates that belong to albums)
    if !token.is_cancelled() && !req.selected_single_keys.is_empty() {
        let singles_dir = root.join("SINGLES");
        let _ = tokio::fs::create_dir_all(&singles_dir).await;
        let updated_disk_titles = scan_disk_album_titles(&app, &root).await;
        let root_for_singles = root.clone();
        let existing_singles =
            tokio::task::spawn_blocking(move || list_existing_singles(&root_for_singles))
                .await
                .unwrap_or_default();

        let sem = Arc::new(Semaphore::new(concurrency));
        let completed_counter = Arc::new(AtomicUsize::new(completed_items));
        let needs_single_resolve = req.selected_single_keys.iter().any(|k| {
            let Some(rel) = index.albums.get(k) else {
                return false;
            };
            rel.video_id.as_deref().is_none_or(str::is_empty)
                && index.tracks.get(k).is_none_or(|t| t.video_id.is_empty())
                && index.members.get(k).is_none_or(|rows| {
                    !rows
                        .iter()
                        .any(|m| m.video_id.as_deref().is_some_and(|v| !v.is_empty()))
                })
        });
        let single_ytm_client = if needs_single_resolve {
            Some(match ytm_client.clone() {
                Some(c) => c,
                None => YtmClient::try_load_or_anonymous(Some(&app)).await,
            })
        } else {
            None
        };
        const SINGLES_INDEX_FLUSH_INTERVAL: usize = 10;
        let mut unsaved_resolved = 0usize;
        let mut flushed_on_cancel = false;

        enum SingleTaskOutcome {
            Downloaded {
                url: String,
                vid: String,
                final_name: String,
            },
            Unresolved(String),
            Failed(AppError),
        }

        let excluded_single_keys: HashSet<String> = if explicit_pref != ExplicitPreference::KeepAll
        {
            let candidates: Vec<(String, String, bool)> = req
                .selected_single_keys
                .iter()
                .filter_map(|k| {
                    let rel = index.albums.get(k)?;
                    Some((k.clone(), rel.title.clone(), rel.explicit))
                })
                .collect();
            let idxs = select_variant_exclusion_indices(
                &candidates,
                explicit_pref,
                |(_, t, _)| t.as_str(),
                |(_, _, e)| *e,
            );
            idxs.into_iter().map(|i| candidates[i].0.clone()).collect()
        } else {
            HashSet::new()
        };

        let mut single_tasks = tokio::task::JoinSet::new();

        for single_key in &req.selected_single_keys {
            if token.is_cancelled() {
                break;
            }
            let Some(rel) = index.albums.get(single_key).cloned() else {
                continue;
            };
            let title = rel.title.clone();

            if excluded_single_keys.contains(single_key) {
                singles_skipped += 1;
                completed_items = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(single_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some("skipped_variant"),
                        message: &format!(
                            "Skipped single '{title}' (duplicate explicit/clean variant)"
                        ),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "skipped_variant".into(),
                    location: None,
                    error: None,
                });
                continue;
            }

            // Skip singles already belonging to an album (unless overriding a disallowed variant)
            let overrides_album = single_overrides_album_variant(
                &title,
                rel.explicit,
                &member_explicit_map,
                explicit_pref,
            );
            if !overrides_album
                && (member_title_map.contains_key(&normkey(&title, ""))
                    || updated_disk_titles.contains(&normkey(&title, "")))
            {
                singles_skipped += 1;
                completed_items = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(single_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some("album_track"),
                        message: &format!("Skipped single '{title}' (in album)"),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "album_track".into(),
                    location: None,
                    error: None,
                });
                continue;
            }
            let want_single = normkey(&title, "");
            if let Some((_, existing)) = (!want_single.is_empty())
                .then(|| {
                    existing_singles
                        .iter()
                        .find(|(stem_nk, _)| stem_nk.contains(&want_single))
                })
                .flatten()
            {
                let fname = existing
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                singles_skipped += 1;
                completed_items = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(single_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some("on_disk"),
                        message: &format!("Single '{title}' already on disk"),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "on_disk".into(),
                    location: Some(fname),
                    error: None,
                });
                continue;
            }

            let known_vid = rel
                .video_id
                .clone()
                .filter(|v| !v.is_empty())
                .or_else(|| {
                    index
                        .tracks
                        .get(single_key)
                        .map(|t| t.video_id.clone())
                        .filter(|v| !v.is_empty())
                })
                .or_else(|| {
                    index.members.get(single_key).and_then(|rows| {
                        rows.iter()
                            .find_map(|m| m.video_id.clone().filter(|v| !v.is_empty()))
                    })
                });
            if known_vid.is_none()
                && rel.browse_id.is_empty()
                && rel.playlist_id.as_deref().is_none_or(str::is_empty)
            {
                singles_failed += 1;
                completed_items = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(single_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some("unresolved"),
                        message: &format!("Single '{title}': no video ID in index"),
                    },
                );
                outcomes.push(CatalogItemOutcome {
                    key: single_key.clone(),
                    title,
                    kind: "single".into(),
                    status: "unresolved".into(),
                    location: None,
                    error: Some("No video ID in index".into()),
                });
                continue;
            }

            let known_credit = known_vid
                .as_deref()
                .and_then(|vid| index.videos.get(vid).map(|v| v.artist.clone()))
                .filter(|a| !a.is_empty())
                .or_else(|| {
                    index.members.get(single_key).and_then(|rows| {
                        rows.iter()
                            .find(|m| !m.artist.is_empty())
                            .map(|m| m.artist.clone())
                    })
                });
            let known_cover = rel
                .cover_url
                .clone()
                .or_else(|| {
                    known_vid
                        .as_deref()
                        .and_then(|vid| index.videos.get(vid).and_then(|v| v.cover_url.clone()))
                })
                .or_else(|| {
                    index
                        .tracks
                        .get(single_key)
                        .and_then(|t| t.cover_url.clone())
                })
                .or_else(|| {
                    index
                        .members
                        .get(single_key)
                        .and_then(|rows| rows.iter().find_map(|m| m.cover_url.clone()))
                })
                .unwrap_or_default();

            let app_c = app.clone();
            let tok_c = token.clone();
            let sem_c = sem.clone();
            let counter_c = completed_counter.clone();
            let client_c = single_ytm_client.clone();
            let s_key = single_key.clone();
            let disp_art = display_artist.clone();
            let art_c = artist.clone();
            let req_c = req.clone();
            let singles_dir_c = singles_dir.clone();
            let browse_id_c = rel.browse_id.clone();
            let playlist_id_c = rel.playlist_id.clone();
            let rel_explicit = rel.explicit;

            single_tasks.spawn(async move {
                let Ok(_permit) = sem_c.acquire_owned().await else {
                    return (
                        s_key,
                        title,
                        rel_explicit,
                        None,
                        SingleTaskOutcome::Failed(AppError::Cancelled),
                    );
                };
                if tok_c.is_cancelled() {
                    return (
                        s_key,
                        title,
                        rel_explicit,
                        None,
                        SingleTaskOutcome::Failed(AppError::Cancelled),
                    );
                }

                let mut resolved_row = None;
                let mut explicit = rel_explicit;
                let mut raw_credit = known_credit.unwrap_or_else(|| disp_art.clone());
                let mut cover_url = known_cover;

                let vid = match known_vid {
                    Some(v) => v,
                    None => {
                        emit_progress(
                            &app_c,
                            CatalogProgressEvent {
                                phase: "downloading",
                                completed: counter_c.load(Ordering::Relaxed),
                                total: total_items,
                                current_key: Some(&s_key),
                                current_title: &title,
                                item_kind: Some("single"),
                                item_status: Some("resolving"),
                                message: &format!("Resolving single '{title}'…"),
                            },
                        );
                        let Some(ref client) = client_c else {
                            return (
                                s_key,
                                title,
                                explicit,
                                None,
                                SingleTaskOutcome::Unresolved("No video ID in index".into()),
                            );
                        };
                        let Some(row) = ytm_index::resolve_single_release(
                            client,
                            &browse_id_c,
                            playlist_id_c.as_deref(),
                            &title,
                        )
                        .await
                        else {
                            return (
                                s_key,
                                title,
                                explicit,
                                None,
                                SingleTaskOutcome::Unresolved(
                                    "Could not resolve video ID from YouTube Music".into(),
                                ),
                            );
                        };
                        let Some(v) = row.video_id.clone().filter(|v| !v.is_empty()) else {
                            return (
                                s_key,
                                title,
                                explicit,
                                None,
                                SingleTaskOutcome::Unresolved(
                                    "Could not resolve video ID from YouTube Music".into(),
                                ),
                            );
                        };
                        explicit = explicit || row.explicit;
                        if !row.artist.is_empty() {
                            raw_credit = row.artist.clone();
                        }
                        if cover_url.is_empty() {
                            if let Some(ref c) = row.cover_url {
                                cover_url = c.clone();
                            }
                        }
                        resolved_row = Some(row);
                        v
                    }
                };

                if tok_c.is_cancelled() {
                    return (
                        s_key,
                        title,
                        explicit,
                        resolved_row,
                        SingleTaskOutcome::Failed(AppError::Cancelled),
                    );
                }

                emit_progress(
                    &app_c,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: counter_c.load(Ordering::Relaxed),
                        total: total_items,
                        current_key: Some(&s_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some("downloading"),
                        message: &format!("Downloading single '{title}'…"),
                    },
                );
                let url = format!("https://music.youtube.com/watch?v={vid}");
                let hints = vec![disp_art.clone(), art_c];
                let track = Track {
                    id: vid.clone(),
                    title: title.clone(),
                    artist: raw_credit,
                    album: title.clone(),
                    album_artist: Some(disp_art.clone()),
                    year: rel.year.clone(),
                    track_number: 1,
                    total_tracks: 1,
                    duration: 0,
                    cover_url,
                    preview_url: Some(url.clone()),
                    not_found_on_youtube: false,
                };
                if tok_c.is_cancelled() {
                    return (
                        s_key,
                        title,
                        explicit,
                        resolved_row,
                        SingleTaskOutcome::Failed(AppError::Cancelled),
                    );
                }
                register_catalog_track(&track.id);
                if tok_c.is_cancelled() {
                    return (
                        s_key,
                        title,
                        explicit,
                        resolved_row,
                        SingleTaskOutcome::Failed(AppError::Cancelled),
                    );
                }
                let work = match tempfile::Builder::new()
                    .prefix(".download-")
                    .tempdir_in(&singles_dir_c)
                {
                    Ok(w) => w,
                    Err(e) => {
                        return (
                            s_key,
                            title,
                            explicit,
                            resolved_row,
                            SingleTaskOutcome::Failed(AppError::from(e)),
                        );
                    }
                };
                let _work_guard = ActiveWorkDirGuard::new(work.path().to_path_buf());
                let extra_tags = vec![
                    ("release_type".into(), "single".into()),
                    ("musicbrainz_albumtype".into(), "single".into()),
                    ("album".into(), title.clone()),
                    ("explicit".into(), if explicit { "1" } else { "0" }.into()),
                    (
                        "itunesadvisory".into(),
                        if explicit { "1" } else { "0" }.into(),
                    ),
                ];
                let opts = DownloadTrackArgs {
                    format: req_c.format.clone(),
                    bitrate: req_c.bitrate.clone(),
                    sample_rate: req_c.sample_rate.clone(),
                    video_quality: req_c.video_quality.clone(),
                    ytdlp_clients: None,
                    naming_pattern: "artist_title".into(),
                    embed_id3_tags: req_c.embed_id3_tags.unwrap_or(true),
                    album_folder: None,
                    folder_naming_pattern: None,
                    is_album: false,
                    album_name: None,
                    extra_tags,
                    track_tags: HashMap::new(),
                    output_dir_override: Some(work.path().to_path_buf()),
                    worker_share: Some(concurrency),
                    clean_credits: true,
                    performer_hints: hints,
                    skip_metadata_lookup: true,
                };
                match download_track(app_c.clone(), track.clone(), opts).await {
                    Ok(out_path) => {
                        let p = PathBuf::from(&out_path);
                        let ext = p
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or(&req_c.format);
                        let tagged_artist = probe_audio_tags(&app_c, &p)
                            .await
                            .ok()
                            .and_then(|tags| probe_tag_value(&tags, "artist"))
                            .unwrap_or(disp_art);
                        let suffix = if explicit { " (Explicit)" } else { "" };
                        let final_name = format!(
                            "{} - {}{}.{}",
                            sanitize_filename(&tagged_artist),
                            sanitize_filename(&title),
                            suffix,
                            ext
                        );
                        let dest_file = singles_dir_c.join(&final_name);
                        if !dest_file.exists() {
                            if let Err(e) = tokio::fs::rename(&p, &dest_file).await {
                                return (
                                    s_key,
                                    title,
                                    explicit,
                                    resolved_row,
                                    SingleTaskOutcome::Failed(AppError::from(e)),
                                );
                            }
                        }
                        (
                            s_key,
                            title,
                            explicit,
                            resolved_row,
                            SingleTaskOutcome::Downloaded {
                                url,
                                vid,
                                final_name,
                            },
                        )
                    }
                    Err(e) => (
                        s_key,
                        title,
                        explicit,
                        resolved_row,
                        SingleTaskOutcome::Failed(e),
                    ),
                }
            });
        }

        loop {
            let res = if !flushed_on_cancel {
                tokio::select! {
                    next = single_tasks.join_next() => match next {
                        Some(r) => r,
                        None => break,
                    },
                    _ = token.cancelled() => {
                        flushed_on_cancel = true;
                        if unsaved_resolved > 0 && save_cached_index(&index_path, &index).await.is_ok() {
                            unsaved_resolved = 0;
                        }
                        continue;
                    }
                }
            } else {
                match single_tasks.join_next().await {
                    Some(r) => r,
                    None => break,
                }
            };
            if let Ok((s_key, title, explicit, resolved_row, outcome)) = res {
                if let Some(row) = resolved_row {
                    index.members.insert(s_key.clone(), vec![row]);
                    unsaved_resolved += 1;
                    if (unsaved_resolved >= SINGLES_INDEX_FLUSH_INTERVAL || token.is_cancelled())
                        && save_cached_index(&index_path, &index).await.is_ok()
                    {
                        unsaved_resolved = 0;
                    }
                }
                completed_items = completed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                let (item_status_label, progress_msg) = match &outcome {
                    SingleTaskOutcome::Downloaded { .. } => (
                        "downloaded",
                        format!("Singles progress: {completed_items}/{total_items}"),
                    ),
                    SingleTaskOutcome::Unresolved(reason) => {
                        ("unresolved", format!("Single '{title}': {reason}"))
                    }
                    SingleTaskOutcome::Failed(_) if token.is_cancelled() => (
                        "cancelled",
                        format!("Singles progress: {completed_items}/{total_items}"),
                    ),
                    SingleTaskOutcome::Failed(_) => (
                        "failed",
                        format!("Singles progress: {completed_items}/{total_items}"),
                    ),
                };
                match outcome {
                    SingleTaskOutcome::Downloaded {
                        url,
                        vid,
                        final_name,
                    } => {
                        singles_downloaded += 1;
                        state.singles.insert(
                            title.clone(),
                            SingleStateRecord {
                                status: "downloaded".into(),
                                file: final_name.clone(),
                                url,
                                release_type: "single".into(),
                                explicit: Some(explicit),
                                meta: Some(SingleStateMeta {
                                    video_id: Some(vid),
                                    explicit: Some(explicit),
                                    from_index: Some(true),
                                    ..Default::default()
                                }),
                                ..Default::default()
                            },
                        );
                        let _ = save_artist_state(&state_path, &state).await;
                        outcomes.push(CatalogItemOutcome {
                            key: s_key.clone(),
                            title: title.clone(),
                            kind: "single".into(),
                            status: "downloaded".into(),
                            location: Some(final_name),
                            error: None,
                        });
                    }
                    SingleTaskOutcome::Unresolved(reason) => {
                        singles_failed += 1;
                        outcomes.push(CatalogItemOutcome {
                            key: s_key.clone(),
                            title: title.clone(),
                            kind: "single".into(),
                            status: "unresolved".into(),
                            location: None,
                            error: Some(reason),
                        });
                    }
                    SingleTaskOutcome::Failed(e) => {
                        if e.is_auth_error() {
                            token.cancel();
                            single_tasks.abort_all();
                            if unsaved_resolved > 0 {
                                let _ = save_cached_index(&index_path, &index).await;
                            }
                            return Err(e);
                        }
                        singles_failed += 1;
                        let err_msg = e.to_string();
                        state.singles.insert(
                            title.clone(),
                            SingleStateRecord {
                                status: if token.is_cancelled() {
                                    "cancelled"
                                } else {
                                    "failed"
                                }
                                .into(),
                                error: Some(err_msg.clone()),
                                ..Default::default()
                            },
                        );
                        let _ = save_artist_state(&state_path, &state).await;
                        outcomes.push(CatalogItemOutcome {
                            key: s_key.clone(),
                            title: title.clone(),
                            kind: "single".into(),
                            status: if token.is_cancelled() {
                                "cancelled"
                            } else {
                                "failed"
                            }
                            .into(),
                            location: None,
                            error: Some(err_msg),
                        });
                    }
                }
                emit_progress(
                    &app,
                    CatalogProgressEvent {
                        phase: "downloading",
                        completed: completed_items,
                        total: total_items,
                        current_key: Some(&s_key),
                        current_title: &title,
                        item_kind: Some("single"),
                        item_status: Some(item_status_label),
                        message: &progress_msg,
                    },
                );
            }
        }
        if unsaved_resolved > 0 {
            let _ = save_cached_index(&index_path, &index).await;
        }
    }

    let cancelled = token.is_cancelled();
    clear_catalog_token();

    emit_progress(
        &app,
        CatalogProgressEvent {
            phase: if cancelled { "cancelled" } else { "done" },
            completed: total_items,
            total: total_items,
            current_key: None,
            current_title: &display_artist,
            item_kind: None,
            item_status: None,
            message: if cancelled {
                "Catalog download cancelled."
            } else {
                "Catalog download complete."
            },
        },
    );

    Ok(CatalogDownloadResult {
        artist,
        artist_folder: root.to_string_lossy().into_owned(),
        albums_downloaded,
        albums_skipped,
        albums_failed,
        singles_downloaded,
        singles_skipped,
        singles_failed,
        cancelled,
        outcomes,
    })
}
