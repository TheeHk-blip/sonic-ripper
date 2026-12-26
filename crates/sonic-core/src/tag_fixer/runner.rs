use super::*;

/// Scan an existing artist folder, compute primary + featured artist tag fixes
/// (cost-guarded against re-downloading), and optionally rewrite files.
pub async fn fix_artist_folder(app: HostRef, req: FixTagsRequest) -> AppResult<FixTagsResult> {
    settings::sync_persisted_youtube_cookies(&app).await;
    let root_raw = PathBuf::from(req.folder.trim());
    let root =
        tokio::task::spawn_blocking(move || std::fs::canonicalize(&root_raw).unwrap_or(root_raw))
            .await
            .unwrap_or_else(|_| PathBuf::from(req.folder.trim()));
    if !root.is_dir() {
        return Err(AppError::Other(format!(
            "Not a directory: {}",
            root.display()
        )));
    }

    let artist_name = req
        .artist_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            root.file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let workers = req.workers.unwrap_or(8).clamp(1, 16);
    let root_for_scan = root.clone();
    let files = tokio::task::spawn_blocking(move || collect_audio_files_recursive(&root_for_scan))
        .await
        .map_err(|e| AppError::Other(format!("File scan task failed: {e}")))?;
    if files.is_empty() {
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name,
            scanned: 0,
            updated: 0,
            unchanged: 0,
            failed: 0,
            avoided: false,
            avoided_reason: None,
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs: Vec::new(),
            errors: Vec::new(),
        });
    }

    emit_fix_progress(
        &app,
        TagFixProgressEvent {
            phase: "scanning",
            completed: 0,
            total: files.len(),
            message: &format!("Probing {} audio file(s)…", files.len()),
        },
    );

    let sem = Arc::new(Semaphore::new(workers));
    let mut set = tokio::task::JoinSet::new();
    for (idx_pos, path) in files.iter().cloned().enumerate() {
        let app_c = app.clone();
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        set.spawn(async move {
            let _permit = permit;
            let res = probe_audio_tags(&app_c, &path).await;
            (idx_pos, path, res)
        });
    }

    type ProbedOk = (usize, PathBuf, Vec<(String, String)>);
    let mut probed_ok: Vec<ProbedOk> = Vec::new();
    let mut probe_errors: Vec<(PathBuf, String)> = Vec::new();
    let mut probed_done = 0usize;
    while let Some(joined) = set.join_next().await {
        probed_done += 1;
        match joined {
            Ok((pos, path, Ok(tags))) => probed_ok.push((pos, path, tags)),
            Ok((_, path, Err(e))) => probe_errors.push((path, e.to_string())),
            Err(e) => probe_errors.push((PathBuf::from("<probe task>"), e.to_string())),
        }
        if probed_done.is_multiple_of(10) || probed_done == files.len() {
            emit_fix_progress(
                &app,
                TagFixProgressEvent {
                    phase: "scanning",
                    completed: probed_done,
                    total: files.len(),
                    message: &format!("Probed {probed_done}/{} file(s)…", files.len()),
                },
            );
        }
    }
    probed_ok.sort_by_key(|(pos, _, _)| *pos);
    let records: Vec<(PathBuf, Vec<(String, String)>)> =
        probed_ok.into_iter().map(|(_, p, t)| (p, t)).collect();

    let state_dir = default_state_dir(Some(&app));
    let (state, mut index, mut index_path) =
        load_state_and_index(&root, &state_dir, &artist_name).await;
    let mut display_artist = index
        .as_ref()
        .map(|i| i.artist_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| artist_name.clone());
    let pinned_channel = index
        .as_ref()
        .and_then(|i| i.channel_browse_id.as_deref())
        .and_then(channel_browse_id);

    let disk_album_folders: HashSet<String> = records
        .iter()
        .filter_map(|(path, _)| {
            let rel = path.strip_prefix(&root).ok()?;
            let comps: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if comps.len() >= 2 && !comps[0].eq_ignore_ascii_case("SINGLES") {
                Some(comps[..comps.len() - 1].join("/"))
            } else {
                None
            }
        })
        .collect();

    if !req.offline && !records.is_empty() {
        if let Ok(client) = YtmClient::try_load(Some(&app), None).await {
            let need_build = req.refresh_index || index.is_none();
            let est_ytm = if need_build { YTM_BUILD_BASE_SECS } else { 0.0 }
                + (disk_album_folders.len() as f64) * YTM_ALBUM_BROWSE_SECS;
            let redownload_est = (records.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
            if req.force_ytm || est_ytm < redownload_est {
                emit_fix_progress(
                    &app,
                    TagFixProgressEvent {
                        phase: "refreshing",
                        completed: 0,
                        total: 1,
                        message: &format!("Refreshing YTM index for {display_artist}…"),
                    },
                );
                if need_build {
                    match ytm_index::build_index(
                        &client,
                        &display_artist,
                        pinned_channel.as_deref(),
                    )
                    .await
                    {
                        Ok(mut new_idx) => {
                            if let Some(prev_idx) = index.take() {
                                for (k, rows) in prev_idx.members {
                                    if new_idx.albums.contains_key(&k) {
                                        new_idx.members.entry(k).or_insert(rows);
                                    }
                                }
                                for (k, rows) in prev_idx.excluded_members {
                                    if new_idx.albums.contains_key(&k) {
                                        new_idx.excluded_members.entry(k).or_insert(rows);
                                    }
                                }
                                if !prev_idx.track_owners.is_empty() {
                                    new_idx.track_owners = prev_idx.track_owners;
                                    new_idx.flat_dedupe = prev_idx.flat_dedupe;
                                }
                            }
                            if !new_idx.artist_name.is_empty() {
                                display_artist = new_idx.artist_name.clone();
                            }
                            if index_path.is_none() {
                                index_path = Some(
                                    state_dir
                                        .join(format!("{}-ytm-index.json", slug(&display_artist))),
                                );
                            }
                            index = Some(new_idx);
                        }
                        Err(e) => {
                            logger::warn(format!("[FixTags] YTM index build skipped: {e}"));
                        }
                    }
                }
                if let Some(ref mut idx) = index {
                    let disk_keys: Vec<String> = {
                        let mut set_keys: HashSet<String> = HashSet::new();
                        for (path, tags) in &records {
                            if let Some(rk) = release_key_for_file(
                                path,
                                &root,
                                tags,
                                &state,
                                Some(idx),
                                &display_artist,
                            ) {
                                if idx.albums.contains_key(&rk) {
                                    set_keys.insert(rk);
                                }
                            }
                        }
                        let mut sorted: Vec<String> = set_keys.into_iter().collect();
                        sorted.sort();
                        sorted
                    };
                    if !disk_keys.is_empty() {
                        let _ = refresh_release_members(&client, idx, &disk_keys).await;
                    }
                    if let Some(ref ip) = index_path {
                        let _ = save_cached_index(ip, idx).await;
                    }
                }
            } else {
                logger::info(format!(
                    "[FixTags] Avoiding YTM index refresh: est ~{est_ytm:.1}s >= re-download ~{redownload_est:.0}s"
                ));
            }
        }
    }

    let (cache_dirs, vid_cache_map) = tokio::task::spawn_blocking(|| {
        let dirs = info_cache_dirs();
        let map = build_vid_cache_map(&dirs);
        (dirs, map)
    })
    .await
    .unwrap_or_default();
    let video_lookup = VideoLookupIndex::build(index.as_ref(), &display_artist);
    let mut resolved: BTreeMap<usize, (String, String)> = BTreeMap::new();
    let mut unresolved_suspicious: Vec<(usize, String, String)> = Vec::new();
    let hints = vec![display_artist.clone()];

    for (idx_pos, (path, tags)) in records.iter().enumerate() {
        let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
        let current_artist = probe_tag_value(tags, "artist").unwrap_or_default();
        let (vid, ytm_artist, ytm_title) = lookup_video_id(
            path,
            &root,
            tags,
            &state,
            index.as_ref(),
            video_lookup.as_ref(),
            &display_artist,
        );
        let info = vid
            .as_deref()
            .and_then(|v| load_yt_info_from_map(v, &vid_cache_map));
        if let Some(ref full_info) = info {
            if !ytm_artist.is_empty() {
                let merged = credited_artists_for_track(&ytm_artist, &[&title, &ytm_title]);
                let ytm_parts = split_unlinked_artists(&merged);
                let mut clean = performer_credits_with_ytm(full_info, &hints, &ytm_parts, &title);
                if !ytm_title.is_empty() && ytm_title != title {
                    clean = performer_credits_with_ytm(
                        full_info,
                        &hints,
                        &split_unlinked_artists(&clean),
                        &ytm_title,
                    );
                }
                resolved.insert(idx_pos, (clean, "ytm+yt-info".to_string()));
            } else {
                // No YTM index credit for this track: pass existing tag artists
                // as candidates so real featured performers aren't stripped by
                // yt-info alone (while still dropping description-proven
                // writers/producers/labels).
                let existing_parts = split_unlinked_artists(&current_artist);
                let clean = if existing_parts.is_empty() {
                    performer_credits(full_info, &hints, &title)
                } else {
                    performer_credits_with_ytm(full_info, &hints, &existing_parts, &title)
                };
                resolved.insert(idx_pos, (clean, "yt-info".to_string()));
            }
            continue;
        }
        if !ytm_artist.is_empty() {
            let titles_arr: Vec<&str> = if ytm_title.is_empty() {
                vec![&title]
            } else {
                vec![&title, &ytm_title]
            };
            let reconciled = reconcile_without_info(
                &current_artist,
                &ytm_artist,
                &display_artist,
                &titles_arr,
                req.strict,
            );
            resolved.insert(idx_pos, (reconciled, "ytm-index".to_string()));
            continue;
        }
        if looks_suspicious_artist(&current_artist, &title, &display_artist) {
            unresolved_suspicious.push((idx_pos, title, current_artist));
        }
    }

    let mut title_info_map: HashMap<String, YtDlpFullEntry> = HashMap::new();
    if !unresolved_suspicious.is_empty() && !cache_dirs.is_empty() {
        let cache_count = vid_cache_map.len();
        let est_scan = (cache_count as f64) * YT_INFO_SCAN_SECS_PER_FILE;
        let redownload_est = (unresolved_suspicious.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
        if est_scan < redownload_est {
            let dirs_clone = cache_dirs.clone();
            let art_clone = display_artist.clone();
            title_info_map = tokio::task::spawn_blocking(move || {
                build_yt_info_title_index(&dirs_clone, &art_clone)
            })
            .await
            .unwrap_or_default();
        }
    }

    for (idx_pos, title, current_artist) in unresolved_suspicious {
        if let Some(info) = title_info_map.get(&normkey(&title, "")) {
            let existing_parts = split_unlinked_artists(&current_artist);
            let clean = if existing_parts.is_empty() {
                performer_credits(info, &hints, &title)
            } else {
                performer_credits_with_ytm(info, &hints, &existing_parts, &title)
            };
            resolved.insert(idx_pos, (clean, "yt-info".to_string()));
        } else {
            let cleaned =
                clean_local_artist_tag(&current_artist, &[&title], &display_artist, req.strict);
            resolved.insert(
                idx_pos,
                (
                    cleaned,
                    if req.strict {
                        "local-strict"
                    } else {
                        "local-clean"
                    }
                    .to_string(),
                ),
            );
        }
    }

    let mut jobs = Vec::new();
    let mut unchanged = 0usize;
    for (idx_pos, (path, tags)) in records.iter().enumerate() {
        let current_artist = probe_tag_value(tags, "artist").unwrap_or_default();
        let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
        let (wanted, source) = match resolved.get(&idx_pos) {
            Some((w, s)) => (w.clone(), s.clone()),
            None => (
                clean_local_artist_tag(&current_artist, &[&title], &display_artist, false),
                "local-clean".to_string(),
            ),
        };
        if !wanted.is_empty() && !wanted.eq_ignore_ascii_case(&current_artist) {
            let cur_set: HashSet<String> = current_artist
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            let want_set: HashSet<String> = wanted
                .split(',')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if cur_set == want_set && !current_artist.contains(" & ") {
                unchanged += 1;
            } else {
                let rel_path = path
                    .strip_prefix(&root)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/");
                jobs.push(FixTagJob {
                    file_path: path.to_string_lossy().into_owned(),
                    relative_path: rel_path,
                    title,
                    current_artist,
                    new_artist: wanted,
                    source,
                });
            }
        } else {
            unchanged += 1;
        }
    }

    let est_retag = (jobs.len() as f64 / workers as f64) * RETAG_SECS_PER_FILE;
    let est_redownload = (jobs.len() as f64) * REDOWNLOAD_SECS_PER_TRACK;
    let mut errors: Vec<String> = probe_errors
        .iter()
        .map(|(p, e)| format!("{}: {e}", p.display()))
        .collect();

    if !jobs.is_empty() && est_retag >= est_redownload {
        let reason = format!(
            "Estimated retag time (~{est_retag:.1}s) >= estimated re-download time (~{est_redownload:.0}s)"
        );
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name: display_artist,
            scanned: records.len(),
            updated: 0,
            unchanged,
            failed: probe_errors.len(),
            avoided: true,
            avoided_reason: Some(reason),
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs,
            errors,
        });
    }

    if req.dry_run || jobs.is_empty() {
        emit_fix_progress(
            &app,
            TagFixProgressEvent {
                phase: "done",
                completed: records.len(),
                total: records.len(),
                message: if req.dry_run {
                    "Preview complete."
                } else {
                    "All files are already clean."
                },
            },
        );
        return Ok(FixTagsResult {
            folder: root.to_string_lossy().into_owned(),
            artist_name: display_artist,
            scanned: records.len(),
            updated: 0,
            unchanged,
            failed: probe_errors.len(),
            avoided: false,
            avoided_reason: None,
            dry_run: req.dry_run,
            elapsed_secs: 0.0,
            saved_secs: 0.0,
            jobs,
            errors,
        });
    }

    let total_jobs = jobs.len();
    let t0 = Instant::now();
    let sem = Arc::new(Semaphore::new(workers));
    let mut retag_set = tokio::task::JoinSet::new();

    for job in &jobs {
        let app_c = app.clone();
        let path = PathBuf::from(&job.file_path);
        let new_artist = job.new_artist.clone();
        let rel_path = job.relative_path.clone();
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        retag_set.spawn(async move {
            let _permit = permit;
            let res = retag_file(app_c, path, vec![("artist".to_string(), new_artist)]).await;
            (rel_path, res)
        });
    }

    let mut updated = 0usize;
    let mut failed = probe_errors.len();
    let mut finished = 0usize;
    while let Some(joined) = retag_set.join_next().await {
        finished += 1;
        match joined {
            Ok((_rel_path, Ok(()))) => updated += 1,
            Ok((rel_path, Err(e))) => {
                failed += 1;
                errors.push(format!("{rel_path}: {e}"));
            }
            Err(e) => {
                failed += 1;
                errors.push(format!("Retag task panicked: {e}"));
            }
        }
        emit_fix_progress(
            &app,
            TagFixProgressEvent {
                phase: "retagging",
                completed: finished,
                total: total_jobs,
                message: &format!("Retagged {finished}/{total_jobs} file(s)…"),
            },
        );
    }

    let elapsed = t0.elapsed().as_secs_f64();
    emit_fix_progress(
        &app,
        TagFixProgressEvent {
            phase: "done",
            completed: total_jobs,
            total: total_jobs,
            message: &format!("Updated {updated}, unchanged {unchanged}, failed {failed}"),
        },
    );

    Ok(FixTagsResult {
        folder: root.to_string_lossy().into_owned(),
        artist_name: display_artist,
        scanned: records.len(),
        updated,
        unchanged,
        failed,
        avoided: false,
        avoided_reason: None,
        dry_run: false,
        elapsed_secs: elapsed,
        saved_secs: (est_redownload - elapsed).max(0.0),
        jobs,
        errors,
    })
}
