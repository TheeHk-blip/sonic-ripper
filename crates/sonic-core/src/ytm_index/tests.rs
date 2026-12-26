use super::client::{fallback_client_version, parse_ytm_runtime_from_html};
use super::innertube::extract_music_search_entries;
use super::*;

#[cfg(test)]
mod parsing_tests {
    use super::*;

    #[test]
    fn extracts_music_search_entries_with_artist_and_duration() {
        let payload = serde_json::json!({
            "contents": {
                "musicShelfRenderer": {
                    "contents": [
                        {
                            "musicResponsiveListItemRenderer": {
                                "playlistItemData": { "videoId": "J7p4bzqLvCw" },
                                "flexColumns": [
                                    {
                                        "musicResponsiveListItemFlexColumnRenderer": {
                                            "text": { "runs": [{ "text": "Blinding Lights" }] }
                                        }
                                    },
                                    {
                                        "musicResponsiveListItemFlexColumnRenderer": {
                                            "text": {
                                                "runs": [
                                                    {
                                                        "text": "The Weeknd",
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "UClYV6hHlupm_S_ObS1W-DYw" }
                                                        }
                                                    },
                                                    { "text": " • " },
                                                    {
                                                        "text": "After Hours",
                                                        "navigationEndpoint": {
                                                            "browseEndpoint": { "browseId": "MPREb_4U7yfKKFZLv" }
                                                        }
                                                    },
                                                    { "text": " • " },
                                                    { "text": "3:22" }
                                                ]
                                            }
                                        }
                                    }
                                ],
                                "thumbnail": {
                                    "musicThumbnailRenderer": {
                                        "thumbnail": {
                                            "thumbnails": [
                                                { "url": "https://lh3.googleusercontent.com/s=w120-h120", "width": 120, "height": 120 }
                                            ]
                                        }
                                    }
                                }
                            }
                        }
                    ]
                }
            }
        });
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        extract_music_search_entries(&payload, &mut seen, &mut out, 10);
        assert_eq!(out.len(), 1);
        let e = &out[0];
        assert_eq!(e.id.as_deref(), Some("J7p4bzqLvCw"));
        assert_eq!(e.title.as_deref(), Some("Blinding Lights"));
        assert_eq!(e.uploader.as_deref(), Some("The Weeknd"));
        assert_eq!(e.duration, Some(202.0));
        assert_eq!(
            e.webpage_url.as_deref(),
            Some("https://www.youtube.com/watch?v=J7p4bzqLvCw")
        );
    }

    #[test]
    fn extracts_largest_non_webp_cover_urls_for_releases_songs_and_members() {
        let thumb_block = serde_json::json!({
            "musicThumbnailRenderer": {
                "thumbnail": {
                    "thumbnails": [
                        { "url": "https://lh3.googleusercontent.com/small", "width": 120, "height": 120 },
                        { "url": "https://lh3.googleusercontent.com/big.webp", "width": 544, "height": 544 },
                        { "url": "https://lh3.googleusercontent.com/big.jpg", "width": 544, "height": 544 }
                    ]
                }
            }
        });

        let release_page = serde_json::json!({
            "contents": [{
                "musicTwoRowItemRenderer": {
                    "title": { "runs": [{ "text": "Diamond Life" }] },
                    "subtitle": { "runs": [{ "text": "Album • 1984" }] },
                    "thumbnailRenderer": thumb_block,
                    "navigationEndpoint": {
                        "browseEndpoint": {
                            "browseId": "MPREb_123",
                            "browseEndpointContextSupportedConfigs": {
                                "browseEndpointContextMusicConfig": {
                                    "pageType": "MUSIC_PAGE_TYPE_ALBUM"
                                }
                            }
                        }
                    },
                    "thumbnailOverlay": {
                        "musicItemThumbnailOverlayRenderer": {
                            "content": {
                                "musicPlayButtonRenderer": {
                                    "playNavigationEndpoint": {
                                        "watchEndpoint": {
                                            "videoId": "vid1",
                                            "playlistId": "OLAK5uy_abc"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }]
        });

        let releases = extract_releases(&release_page, "Sade", "album");
        assert_eq!(releases.len(), 1);
        assert_eq!(
            releases[0].1.cover_url.as_deref(),
            Some("https://lh3.googleusercontent.com/big.jpg")
        );

        let browse_page = serde_json::json!({
            "header": {
                "musicResponsiveHeaderRenderer": {
                    "thumbnail": thumb_block
                }
            },
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": "vid1" },
                    "thumbnail": thumb_block,
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Smooth Operator" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sade" }] } } }
                    ]
                }
            }]
        });

        assert_eq!(
            extract_header_thumbnail(&browse_page).as_deref(),
            Some("https://lh3.googleusercontent.com/big.jpg")
        );
        let members = extract_member_rows(&browse_page);
        assert_eq!(members.len(), 1);
        assert_eq!(
            members[0].cover_url.as_deref(),
            Some("https://lh3.googleusercontent.com/big.jpg")
        );
        let songs = extract_songs(&browse_page, "Sade");
        assert_eq!(songs.len(), 1);
        assert_eq!(
            songs[0].5.as_deref(),
            Some("https://lh3.googleusercontent.com/big.jpg")
        );
    }
}

#[cfg(test)]
mod listing_tests {
    use super::*;

    fn tile(title: &str, bid: &str, sub: &str) -> Value {
        serde_json::json!({
            "musicTwoRowItemRenderer": {
                "title": { "runs": [{ "text": title }] },
                "subtitle": { "runs": [{ "text": sub }] },
                "navigationEndpoint": { "browseEndpoint": {
                    "browseId": bid,
                    "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                        "pageType": "MUSIC_PAGE_TYPE_ALBUM" } }
                } }
            }
        })
    }

    #[test]
    fn keeps_every_edition_and_raw_variant() {
        let page = serde_json::json!({ "items": [
            tile("Song", "MPREb_1", "Single • 2024"),
            tile("Song (Raw)", "MPREb_2", "Single • 2024"),
            tile("Song (Clean)", "MPREb_3", "Single • 2024"),
            tile("Song Pt. 2", "MPREb_4", "Single • 2024"),
            tile("Album (Deluxe Edition)", "MPREb_5", "Album • 2020"),
            tile("Album", "MPREb_6", "Album • 2020"),
        ]});
        let rels = extract_releases(&page, "Vybz Kartel", "");
        assert_eq!(rels.len(), 6);
        let mut map = BTreeMap::new();
        let mut by_id = HashMap::new();
        for (k, r) in rels {
            add_release(&mut map, &mut by_id, k, r);
        }
        assert_eq!(map.len(), 6);
    }

    #[test]
    fn same_title_different_id_is_kept_and_same_id_is_merged() {
        let page = serde_json::json!({ "items": [
            tile("Free", "MPREb_a", "Single • 2024"),
            tile("Free", "MPREb_b", "Single • 2021"),
            tile("Free", "MPREb_a", "Single • 2024"),
        ]});
        let mut map = BTreeMap::new();
        let mut by_id = HashMap::new();
        for (k, r) in extract_releases(&page, "X", "") {
            add_release(&mut map, &mut by_id, k, r);
        }
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("free"));
        assert!(map.contains_key("free ~MPREb_b"));
    }

    #[test]
    fn finds_both_continuation_shapes() {
        let legacy = serde_json::json!({ "gridRenderer": {
            "continuations": [{ "nextContinuationData": { "continuation": "TOK1" } }] } });
        assert_eq!(
            next_page(&legacy),
            Some(NextPage {
                token: "TOK1".into(),
                legacy: true
            })
        );
        let modern = serde_json::json!({ "contents": [{ "continuationItemRenderer": {
            "continuationEndpoint": { "continuationCommand": { "token": "TOK2" } } } }] });
        assert_eq!(
            next_page(&modern),
            Some(NextPage {
                token: "TOK2".into(),
                legacy: false
            })
        );
        let chip_only =
            serde_json::json!({ "x": { "reloadContinuationData": { "continuation": "CHIP" } } });
        assert_eq!(next_page(&chip_only), None);
    }

    #[test]
    fn find_release_falls_back_to_loose_match() {
        let mut idx = YtmIndex::default();
        idx.albums.insert(
            release_key("Song (Raw)", "A"),
            YtmReleaseEntry {
                title: "Song (Raw)".into(),
                browse_id: "MPREb_1".into(),
                ..Default::default()
            },
        );
        assert!(find_release(&idx, "Song (Raw)", "A").is_some());
        assert!(find_release(&idx, "Song", "A").is_some());
        assert!(find_release(&idx, "Other", "A").is_none());
    }

    #[test]
    fn split_unlinked_artists_preserves_structural_and_registered_bands() {
        // Collabs split cleanly.
        assert_eq!(
            split_unlinked_artists("Drake & Future"),
            vec!["Drake", "Future"]
        );
        assert_eq!(
            split_unlinked_artists("Drake, Future & Young Thug"),
            vec!["Drake", "Future", "Young Thug"]
        );

        // Structural band patterns work without any hardcoded band list.
        assert_eq!(
            split_unlinked_artists("Bob Marley & The Wailers"),
            vec!["Bob Marley & The Wailers"]
        );
        assert_eq!(
            split_unlinked_artists("Drake & Nick Cave & The Bad Seeds"),
            vec!["Drake", "Nick Cave & The Bad Seeds"]
        );
        assert_eq!(
            split_unlinked_artists("Drake & Tyler, The Creator"),
            vec!["Drake", "Tyler, The Creator"]
        );
        assert_eq!(
            split_unlinked_artists("Clinton Fearon & Boogie Brown Band"),
            vec!["Clinton Fearon & Boogie Brown Band"]
        );
        assert_eq!(
            split_unlinked_artists("Florence + The Machine"),
            vec!["Florence + The Machine"]
        );

        // Linked YTM artist runs register ambiguous duo/band names automatically.
        let col = serde_json::json!({
            "musicResponsiveListItemFlexColumnRenderer": {
                "text": {
                    "runs": [
                        { "text": "Drake", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC1" } } },
                        { "text": " & " },
                        { "text": "Pete & Bas", "navigationEndpoint": { "browseEndpoint": { "browseId": "UC2" } } }
                    ]
                }
            }
        });
        assert_eq!(
            credited_artists_from_column(Some(&col)),
            "Drake, Pete & Bas"
        );
        assert_eq!(
            split_unlinked_artists("Drake & Pete & Bas"),
            vec!["Drake", "Pete & Bas"]
        );
        // Unregistered collabs still split.
        assert_eq!(
            split_unlinked_artists("Drake & Future"),
            vec!["Drake", "Future"]
        );
    }

    #[test]
    fn parses_ytm_runtime_config_from_html_and_builds_dynamic_fallbacks() {
        let html = r#"<script>ytcfg.set({"INNERTUBE_CLIENT_VERSION":"1.20261224.09.00","HL":"en-US","GL":"US"});</script>"#;
        assert_eq!(
            parse_ytm_runtime_from_html(html),
            (
                Some("1.20261224.09.00".to_string()),
                Some("en-US".to_string()),
                Some("US".to_string()),
            )
        );
        assert_eq!(
            parse_ytm_runtime_from_html("<html></html>"),
            (None, None, None)
        );

        let fallback = fallback_client_version();
        assert!(fallback.starts_with("1."));
        assert!(fallback.ends_with(".01.00"));
        assert_eq!(fallback.len(), "1.20261224.01.00".len());

        let ua = crate::http::platform_user_agent(131);
        assert!(ua.contains("Chrome/131.0.0.0"));
        assert!(ua.contains("AppleWebKit/537.36"));
    }
}

fn rel(title: &str, year: &str, release_type: &str, explicit: bool) -> YtmReleaseEntry {
    YtmReleaseEntry {
        title: title.into(),
        year: year.into(),
        release_type: release_type.into(),
        explicit,
        ..Default::default()
    }
}

fn member_row(vid: &str, title: &str, explicit: bool) -> YtmMemberRow {
    YtmMemberRow {
        video_id: Some(vid.into()),
        title: title.into(),
        explicit,
        ..Default::default()
    }
}

#[test]
fn prune_duplicate_members_in_memory_respects_explicit_preference_across_albums() {
    let mut index = YtmIndex::default();
    index
        .albums
        .insert("album_a".into(), rel("Album A", "2020", "album", true));
    index
        .albums
        .insert("album_b".into(), rel("Album B", "2022", "album", false));
    index
        .albums
        .insert("album_c".into(), rel("Album C", "2021", "album", false));
    index.members.insert(
        "album_a".into(),
        vec![member_row("vid_exp", "Summer Time", true)],
    );
    index.members.insert(
        "album_b".into(),
        vec![member_row("vid_clean", "Summer Time", false)],
    );
    index.members.insert(
        "album_c".into(),
        vec![member_row("vid_ac", "Summer Time (Acoustic)", false)],
    );

    // Default (None): earliest year (Album A 2020) wins even though it's explicit.
    prune_duplicate_members_in_memory(&mut index, "Vybz Kartel", None);
    assert_eq!(index.members["album_a"].len(), 1);
    assert_eq!(index.members["album_b"].len(), 0);
    assert_eq!(index.excluded_members["album_b"].len(), 1);

    // Prefer clean (Some(false)): Album B (2022, clean) takes ownership; Acoustic stays separate.
    prune_duplicate_members_in_memory(&mut index, "Vybz Kartel", Some(false));
    assert_eq!(index.members["album_a"].len(), 0);
    assert_eq!(index.excluded_members["album_a"].len(), 1);
    assert_eq!(index.members["album_b"].len(), 1);
    assert_eq!(
        index.members["album_b"][0].video_id.as_deref(),
        Some("vid_clean")
    );
    assert_eq!(index.members["album_c"].len(), 1);
    assert_eq!(
        index.members["album_c"][0].video_id.as_deref(),
        Some("vid_ac")
    );

    // Prefer explicit (Some(true)): Album A (2020, explicit) wins; Acoustic stays separate.
    prune_duplicate_members_in_memory(&mut index, "Vybz Kartel", Some(true));
    assert_eq!(index.members["album_a"].len(), 1);
    assert_eq!(
        index.members["album_a"][0].video_id.as_deref(),
        Some("vid_exp")
    );
    assert_eq!(index.members["album_b"].len(), 0);
    assert_eq!(index.excluded_members["album_b"].len(), 1);
    assert_eq!(index.members["album_c"].len(), 1);

    // Restoring back to default (None) is lossless and deterministic.
    prune_duplicate_members_in_memory(&mut index, "Vybz Kartel", None);
    assert_eq!(index.members["album_a"].len(), 1);
    assert_eq!(index.members["album_b"].len(), 0);
}

#[test]
fn prune_duplicate_members_in_memory_handles_same_album_and_never_drops_only_copy() {
    let mut index = YtmIndex::default();
    index
        .albums
        .insert("alb".into(), rel("My Album", "2023", "album", true));
    index.members.insert(
        "alb".into(),
        vec![
            member_row("v1", "Hit", true),
            member_row("v2", "Hit (Radio Edit)", false),
            member_row("v3", "Only Explicit", true),
        ],
    );

    prune_duplicate_members_in_memory(&mut index, "Artist", Some(false));
    let kept_vids: Vec<&str> = index.members["alb"]
        .iter()
        .filter_map(|m| m.video_id.as_deref())
        .collect();
    assert_eq!(kept_vids, vec!["v2", "v3"]);

    prune_duplicate_members_in_memory(&mut index, "Artist", Some(true));
    let kept_vids: Vec<&str> = index.members["alb"]
        .iter()
        .filter_map(|m| m.video_id.as_deref())
        .collect();
    assert_eq!(kept_vids, vec!["v1", "v3"]);
}
