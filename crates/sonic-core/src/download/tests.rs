use super::*;

#[cfg(test)]
mod cover_cache_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    #[test]
    fn cover_cache_shares_one_cell_per_url_and_format_flag() {
        let cache = cover::SharedCoverCache::default();
        let first = cache.cell("https://example.invalid/art.jpg", false);
        let second = cache.cell("https://example.invalid/art.jpg", false);
        let opus_cell = cache.cell("https://example.invalid/art.jpg", true);
        let other = cache.cell("https://example.invalid/other.jpg", false);
        assert!(Arc::ptr_eq(&first, &second));
        assert!(!Arc::ptr_eq(&first, &opus_cell));
        assert!(!Arc::ptr_eq(&first, &other));

        first
            .set(cover::CoverCacheEntry::Ready(Some(cover::SharedCover {
                bytes: Arc::new(vec![1, 2, 3]),
                ext: "jpg".to_string(),
            })))
            .ok();
        match second.get().unwrap() {
            cover::CoverCacheEntry::Ready(Some(cover)) => {
                assert_eq!(cover.bytes.as_ref(), &[1, 2, 3])
            }
            _ => panic!("expected ready cover"),
        }

        // Forgetting with a different cell must leave the entry intact.
        cache.forget_if_same("https://example.invalid/art.jpg", false, &opus_cell);
        assert!(cache
            .cell("https://example.invalid/art.jpg", false)
            .get()
            .is_some());

        cache.forget_if_same("https://example.invalid/art.jpg", false, &first);
        assert!(cache
            .cell("https://example.invalid/art.jpg", false)
            .get()
            .is_none());
    }

    #[test]
    fn effective_track_tags_override_artist_without_duplicates() {
        let track = Track {
            id: "vid1".to_string(),
            title: "Song".to_string(),
            artist: "Noisy, Writer, Alias".to_string(),
            album: "Album".to_string(),
            album_artist: None,
            year: "2024".to_string(),
            track_number: 1,
            total_tracks: 1,
            duration: 180,
            cover_url: String::new(),
            preview_url: None,
            not_found_on_youtube: false,
        };
        let mut track_tags = HashMap::new();
        track_tags.insert(
            "vid1".to_string(),
            vec![("artist".to_string(), "Primary, Featured".to_string())],
        );
        let opts = DownloadOptions {
            format: "opus".to_string(),
            bitrate: "lossless".to_string(),
            sample_rate: None,
            video_quality: None,
            ytdlp_clients: None,
            naming_pattern: "number_title".to_string(),
            embed_id3_tags: true,
            worker_share: 1,
            youtube_cookies: None,
            cookies_from_browser: None,
            extra_tags: vec![("artist".to_string(), "Global Override".to_string())],
            track_tags,
            clean_credits: false,
            performer_hints: Vec::new(),
            skip_metadata_lookup: false,
        };
        let tags = tagging::effective_track_tags(&track, &opts);
        let artist_entries: Vec<&str> = tags
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("artist"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(artist_entries, vec!["Primary, Featured"]);
    }

    #[test]
    fn merge_probed_tags_preserves_format_tags_with_stream_precedence() {
        let probe = serde_json::json!({
            "format": {
                "tags": {
                    "TITLE": "Format Title",
                    "ARTIST": "Format Artist",
                    "ALBUM": "Album Name"
                }
            },
            "streams": [
                {
                    "tags": {
                        "title": "Stream Title"
                    }
                }
            ]
        });
        let merged = tagging::merge_probed_tags(&probe);
        assert!(merged
            .iter()
            .any(|(k, v)| k == "title" && v == "Stream Title"));
        assert!(merged
            .iter()
            .any(|(k, v)| k == "ARTIST" && v == "Format Artist"));
        assert!(merged
            .iter()
            .any(|(k, v)| k == "ALBUM" && v == "Album Name"));
    }

    #[test]
    fn clean_catalog_track_credits_drops_non_performers_and_keeps_featured() {
        let track = Track {
            id: "vid1".to_string(),
            title: "My Song (feat. Guest Artist)".to_string(),
            artist: "Primary Artist, Unknown, Producer: JOHN DOE, A. Smith, Artist, Primary"
                .to_string(),
            album: "Album".to_string(),
            album_artist: Some("Primary Artist".to_string()),
            year: "2024".to_string(),
            track_number: 1,
            total_tracks: 1,
            duration: 0,
            cover_url: String::new(),
            preview_url: Some("https://www.youtube.com/watch?v=vid1".to_string()),
            not_found_on_youtube: false,
        };
        let cleaned = clean_catalog_track_credits(&track, &["Primary Artist".to_string()]);
        assert_eq!(cleaned, "Primary Artist, Guest Artist");
    }
}

#[cfg(test)]
mod naming_and_progress_tests {
    use super::*;

    fn sample_track() -> Track {
        Track {
            id: "abc12345678".to_string(),
            title: "One More Time / Live".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            album_artist: Some("Daft Punk".to_string()),
            year: "2001".to_string(),
            track_number: 1,
            total_tracks: 14,
            duration: 320,
            cover_url: String::new(),
            preview_url: None,
            not_found_on_youtube: false,
        }
    }

    #[test]
    fn renders_filenames_and_sanitizes_separators() {
        let track = sample_track();
        assert_eq!(
            naming::render_filename("number_artist_title", &track, "flac"),
            "01 - Daft Punk - One More Time _ Live.flac"
        );
        assert_eq!(
            naming::render_filename("number_title", &track, "opus"),
            "01 - One More Time _ Live.opus"
        );
        assert_eq!(
            naming::render_filename("title", &track, "mp3"),
            "One More Time _ Live.mp3"
        );
    }

    #[test]
    fn cleans_windows_reserved_and_trailing_dots() {
        assert_eq!(naming::clean_path_component("CON"), None);
        assert_eq!(
            naming::clean_path_component("trail... "),
            Some("trail".to_string())
        );
        assert_eq!(naming::clean_path_component("   "), None);
    }

    #[test]
    fn parses_yt_dlp_and_ffmpeg_progress_percentages() {
        assert_eq!(
            subprocess::parse_yt_dlp_percent("[download]  45.2% of 10.45MiB at 2.50MiB/s"),
            Some(45)
        );
        assert_eq!(
            subprocess::parse_yt_dlp_percent("[download] 100% of 10.45MiB in 00:08"),
            Some(100)
        );
        assert_eq!(subprocess::parse_yt_dlp_percent("noise line"), None);

        assert_eq!(
            subprocess::parse_ffmpeg_progress_line("out_time_us=50000000", Some(100_000_000)),
            Some(50)
        );
        assert_eq!(
            subprocess::parse_ffmpeg_progress_line("progress=end", Some(100_000_000)),
            Some(100)
        );
    }
}
