use super::*;

pub async fn run_catalog(
    host: HostRef,
    args: CatalogArgs,
    defaults: CatalogDownloadDefaults,
) -> AppResult<()> {
    let artists = parse_artist_list(&args)?;
    if args.select && artists.len() > 1 {
        return Err(AppError::Other(
            "--select requires a single artist (use --albums[[...],[...]] or --songs[[...],[...]] with --artists)"
                .to_string(),
        ));
    }
    if args.artist_folder.is_some() && artists.len() > 1 {
        return Err(AppError::Other(
            "--artist-folder cannot be used with multiple --artists".to_string(),
        ));
    }

    let album_specs = parse_album_matrix(&args.albums, artists.len())?;
    let has_songs = !args.songs.is_empty();
    let song_lists = parse_song_matrix(&args.songs, artists.len())?;
    let discover_only = args.status_only;

    if artists.len() == 1 {
        let artist = artists[0].clone();
        let album_spec = album_specs[0].as_deref();
        let single_spec = args.singles.as_deref();
        let songs = has_songs.then_some(song_lists[0].as_slice());
        let outcome = run_single_catalog(
            host,
            &args,
            &defaults,
            artist,
            album_spec,
            single_spec,
            songs,
            discover_only,
        )
        .await?;
        if args.json {
            let out = serde_json::to_string_pretty(&outcome)
                .map_err(|e| AppError::Other(format!("Failed to serialize catalog JSON: {e}")))?;
            println!("{out}");
        }
        return Ok(());
    }

    let mut json_results = Vec::new();
    for ((artist, album_spec), songs) in artists.into_iter().zip(album_specs).zip(song_lists) {
        if !args.json {
            eprintln!("\n=== Catalog: {artist} ===");
        }
        let outcome = run_single_catalog(
            host.clone(),
            &args,
            &defaults,
            artist,
            album_spec.as_deref(),
            args.singles.as_deref(),
            has_songs.then_some(songs.as_slice()),
            discover_only,
        )
        .await?;
        if args.json {
            json_results.push(outcome);
        }
    }
    if args.json {
        let out = serde_json::to_string_pretty(&json_results)
            .map_err(|e| AppError::Other(format!("Failed to serialize catalog JSON: {e}")))?;
        println!("{out}");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_single_catalog(
    host: HostRef,
    args: &CatalogArgs,
    defaults: &CatalogDownloadDefaults,
    artist: String,
    album_spec: Option<&str>,
    single_spec: Option<&str>,
    songs: Option<&[String]>,
    discover_only: bool,
) -> AppResult<serde_json::Value> {
    let explicit_preference = args.explicit_preference();
    let discover = discover_artist_catalog(
        host.clone(),
        CatalogDiscoverRequest {
            artist,
            ytm_channel: args.ytm_channel.clone(),
            artist_folder: args
                .artist_folder
                .clone()
                .map(|p| p.to_string_lossy().into_owned()),
            refresh_index: args.refresh_index,
            index_age_days: args.index_age_days,
            explicit_preference,
        },
    )
    .await?;

    if discover_only {
        if !args.json {
            print_discover_summary(&discover, args.include_dubs);
        }
        return serde_json::to_value(&discover)
            .map_err(|e| AppError::Other(format!("Failed to serialize catalog JSON: {e}")));
    }

    let (selected_album_keys, selected_single_keys) = if args.select {
        let (albums, singles) = interactive_select(&discover, args.include_dubs)?;
        if (!albums.is_empty() || !singles.is_empty())
            && matches!(choose_run_mode()?, RunMode::Detached)
        {
            let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
            let mut child_args = crate::detach::filter_detached_selection_args(&raw_args);
            child_args.push(std::ffi::OsString::from("--albums"));
            child_args.push(std::ffi::OsString::from(if albums.is_empty() {
                "none".to_string()
            } else {
                albums.join(",")
            }));
            child_args.push(std::ffi::OsString::from("--singles"));
            child_args.push(std::ffi::OsString::from(if singles.is_empty() {
                "none".to_string()
            } else {
                singles.join(",")
            }));
            let slug = crate::detach::slugify(&discover.artist);
            let spawned = crate::detach::spawn_detached_with_args(
                &host.data_dir(),
                &slug,
                defaults.log_file.as_deref(),
                child_args,
            )?;
            println!(
                "Detached session started: {} (pid {}) — {} album(s), {} single(s)",
                spawned.slug,
                spawned.pid,
                albums.len(),
                singles.len()
            );
            println!("Log: {}", spawned.log_file.display());
            println!("Cancel: sonic-cli --cancel {}", spawned.slug);
            return Ok(serde_json::json!({
                "detached": true,
                "slug": spawned.slug,
                "pid": spawned.pid,
                "logFile": spawned.log_file.to_string_lossy(),
                "albumsSelected": albums.len(),
                "singlesSelected": singles.len(),
            }));
        }
        (albums, singles)
    } else if let Some(songs) = songs {
        let mut matched_keys = Vec::new();
        let mut missing = Vec::new();
        for song in songs {
            let keys = select_keys_from_spec(&discover.singles, song);
            if keys.is_empty() {
                missing.push(song.as_str());
            } else {
                for key in keys {
                    if !matched_keys.contains(&key) {
                        matched_keys.push(key);
                    }
                }
            }
        }
        if !missing.is_empty() && !args.json {
            eprintln!(
                "Warning: no matching single(s) found for {}: {}",
                discover.display_artist,
                missing.join(", ")
            );
        }
        (Vec::new(), matched_keys)
    } else {
        let album_keys = match album_spec {
            Some(spec) => select_keys_from_spec(&discover.albums, spec),
            None => default_recommended_keys(&discover.albums, args.include_dubs),
        };
        let single_keys = match single_spec {
            Some(spec) => select_keys_from_spec(&discover.singles, spec),
            None if album_spec.is_some() => Vec::new(),
            None => default_recommended_keys(&discover.singles, args.include_dubs),
        };
        (album_keys, single_keys)
    };

    if selected_album_keys.is_empty() && selected_single_keys.is_empty() {
        let empty = CatalogDownloadResult {
            artist: discover.artist,
            artist_folder: discover.artist_folder,
            albums_downloaded: 0,
            albums_skipped: 0,
            albums_failed: 0,
            singles_downloaded: 0,
            singles_skipped: 0,
            singles_failed: 0,
            cancelled: false,
            outcomes: Vec::new(),
        };
        if !args.json {
            println!("Nothing selected to download.");
        }
        return serde_json::to_value(&empty)
            .map_err(|e| AppError::Other(format!("Failed to serialize result JSON: {e}")));
    }

    if !args.json {
        eprintln!(
            "Selected {} album(s)/EP(s) and {} single(s) for {} -> {}",
            selected_album_keys.len(),
            selected_single_keys.len(),
            discover.display_artist,
            discover.artist_folder
        );
    }

    let result = download_artist_catalog(
        host,
        CatalogDownloadRequest {
            artist: discover.artist,
            display_artist: Some(discover.display_artist),
            artist_folder: discover.artist_folder,
            selected_album_keys,
            selected_single_keys,
            format: defaults.format.clone(),
            bitrate: defaults.bitrate.clone(),
            sample_rate: defaults.sample_rate.clone(),
            video_quality: defaults.video_quality.clone(),
            embed_id3_tags: Some(defaults.embed_id3_tags),
            concurrency: Some(defaults.concurrency),
            auto_fix_year: Some(!args.no_auto_fix_year),
            explicit_preference,
        },
    )
    .await?;

    if !args.json {
        print_download_summary(&result);
    }

    serde_json::to_value(&result)
        .map_err(|e| AppError::Other(format!("Failed to serialize result JSON: {e}")))
}
