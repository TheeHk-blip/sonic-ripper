use super::*;

fn fixture_next_data(release_date_iso: Option<&str>) -> Value {
    let release_date = match release_date_iso {
        Some(iso) => serde_json::json!({ "isoString": iso }),
        None => Value::Null,
    };
    serde_json::json!({
        "props": {
            "pageProps": {
                "state": {
                    "data": {
                        "entity": {
                            "name": "Test Song",
                            "artists": [{ "name": "Test Artist" }],
                            "album": { "name": "Test Album" },
                            "releaseDate": release_date,
                            "coverArt": { "sources": [{ "url": "https://example.com/cover.jpg" }] },
                            "audioPreview": { "url": "https://p.scdn.co/preview.mp3" },
                            "duration": 210000
                        }
                    }
                }
            }
        }
    })
}

#[test]
fn extract_release_year_finds_iso_year() {
    let data = fixture_next_data(Some("2012-11-19"));
    let entity = data.pointer("/props/pageProps/state/data/entity").unwrap();
    assert_eq!(extract_release_year(entity), Some("2012".to_string()));
}

#[test]
fn extract_release_year_none_when_absent() {
    let data = fixture_next_data(None);
    let entity = data.pointer("/props/pageProps/state/data/entity").unwrap();
    assert_eq!(extract_release_year(entity), None);
}

#[test]
fn decode_html_handles_common_entities() {
    assert_eq!(decode_html("Rock &amp; Roll"), "Rock & Roll");
    assert_eq!(decode_html("&quot;Quoted&quot;"), "\"Quoted\"");
}

#[test]
fn best_cover_url_prefers_largest_visual_identity() {
    let entity = serde_json::json!({
        "visualIdentity": {
            "image": [
                { "url": "https://example.com/300.jpg", "maxWidth": 300, "maxHeight": 300 },
                { "url": "https://example.com/64.jpg", "maxWidth": 64, "maxHeight": 64 },
                { "url": "https://example.com/640.jpg", "maxWidth": 640, "maxHeight": 640 }
            ]
        }
    });
    assert_eq!(
        best_cover_url(&entity),
        Some("https://example.com/640.jpg".to_string())
    );
}

#[test]
fn best_cover_url_prefers_largest_cover_art_sources() {
    let entity = serde_json::json!({
        "coverArt": {
            "sources": [
                { "url": "https://example.com/small.jpg", "width": 64, "height": 64 },
                { "url": "https://example.com/large.jpg", "width": 640, "height": 640 }
            ]
        }
    });
    assert_eq!(
        best_cover_url(&entity),
        Some("https://example.com/large.jpg".to_string())
    );
}

#[test]
fn best_cover_url_falls_back_when_no_dimensions() {
    let entity = serde_json::json!({
        "coverArt": {
            "sources": [
                { "url": "https://example.com/only.jpg" }
            ]
        }
    });
    assert_eq!(
        best_cover_url(&entity),
        Some("https://example.com/only.jpg".to_string())
    );
}

#[test]
fn decode_html_does_not_double_unescape() {
    assert_eq!(
        decode_html("&amp;quot;test&#39;s&amp;amp;"),
        "&quot;test's&amp;"
    );
}

#[test]
fn looks_like_spotify_link_checks_host_for_short_urls() {
    assert!(looks_like_spotify_link("https://spotify.link/abc123"));
    assert!(!looks_like_spotify_link(
        "https://evil.example/?next=spotify.link"
    ));
}
