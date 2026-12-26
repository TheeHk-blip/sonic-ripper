use super::playlist::drop_excluded_tracks;
use super::*;
use crate::host::{BoxFuture, Host};

static INFO_CACHE_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TestHost;

impl Host for TestHost {
    fn data_dir(&self) -> PathBuf {
        PathBuf::new()
    }
    fn app_version(&self) -> String {
        "test".to_string()
    }
    fn emit(&self, _event: &str, _payload: serde_json::Value) {}
    fn registry(&self) -> Arc<crate::cancel::DownloadRegistry> {
        Arc::new(crate::cancel::DownloadRegistry::default())
    }
    fn run_output(
        &self,
        _name: &str,
        _args: Vec<String>,
    ) -> BoxFuture<'_, std::io::Result<crate::host::ProcessOutput>> {
        Box::pin(async { Err(std::io::Error::other("not used")) })
    }
    fn spawn_stream(
        &self,
        _name: &str,
        _args: Vec<String>,
    ) -> std::io::Result<crate::host::SpawnedProcess> {
        Err(std::io::Error::other("not used"))
    }
    fn resolve_binary(&self, _name: &str) -> Option<PathBuf> {
        None
    }
}

#[test]
fn full_info_disk_cache_is_shared_between_readers() {
    let _guard = INFO_CACHE_TEST_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().expect("temp cache dir");
    std::env::set_var("SONIC_INFO_CACHE_DIR", dir.path());
    let host: HostRef = Arc::new(TestHost);
    let raw = r#"{"id":"abc","title":"Track"}"#;
    let key = info_cache_entry_key(&host, "abc");
    let other_key = info_cache_entry_key(&host, "other");
    write_info_disk_cache(&key, raw);
    assert_eq!(read_info_disk_cache(&key).as_deref(), Some(raw));
    assert_eq!(read_info_disk_cache(&other_key), None);
    std::env::remove_var("SONIC_INFO_CACHE_DIR");
}

#[test]
fn info_cache_key_includes_httponly_cookies() {
    let _guard = INFO_CACHE_TEST_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().expect("temp cookie dir");
    let base = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tsame\n";
    let first_path = dir.path().join("first_http_only.txt");
    let second_path = dir.path().join("second_http_only.txt");
    std::fs::write(
        &first_path,
        format!("{base}#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-1PSID\tacc1\n"),
    )
    .expect("write first cookies");
    std::fs::write(
        &second_path,
        format!("{base}#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-1PSID\tacc2\n"),
    )
    .expect("write second cookies");
    let host: HostRef = Arc::new(TestHost);

    let key_for = |path: &std::path::Path| {
        YOUTUBE_COOKIES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cookies_path = Some(path.to_string_lossy().into_owned());
        info_cache_entry_key(&host, "abc")
    };
    let first = key_for(&first_path);
    let second = key_for(&second_path);
    YOUTUBE_COOKIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cookies_path = None;

    assert_ne!(first, second);
}

#[test]
fn in_flight_info_guard_removes_only_matching_entry_on_drop() {
    let cell1 = Arc::new(tokio::sync::OnceCell::new());
    let cell2 = Arc::new(tokio::sync::OnceCell::new());
    let key = "test-inflight-guard-key".to_string();

    {
        IN_FLIGHT_INFO
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone(), cell2.clone());
        let _stale_guard = InFlightInfoGuard {
            key: key.clone(),
            cell: cell1,
        };
    }
    // Dropping a guard for a different cell must leave cell2 in place.
    assert!(IN_FLIGHT_INFO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&key));

    {
        let _active_guard = InFlightInfoGuard {
            key: key.clone(),
            cell: cell2,
        };
    }
    assert!(!IN_FLIGHT_INFO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&key));
}

#[test]
fn info_cache_key_ignores_volatile_cookie_rotation() {
    let _guard = INFO_CACHE_TEST_LOCK.lock().unwrap();
    let dir = tempfile::tempdir().expect("temp cookie dir");
    let stable = ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc\n";
    let first_path = dir.path().join("first.txt");
    let second_path = dir.path().join("second.txt");
    let account_path = dir.path().join("account.txt");
    std::fs::write(
        &first_path,
        format!("{stable}.youtube.com\tTRUE\t/\tFALSE\t100\tSIDCC\told\n"),
    )
    .expect("write first cookies");
    std::fs::write(
        &second_path,
        format!("{stable}.youtube.com\tTRUE\t/\tFALSE\t200\tSIDCC\tnew\n"),
    )
    .expect("write second cookies");
    std::fs::write(
        &account_path,
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\txyz\n",
    )
    .expect("write different account cookies");
    let host: HostRef = Arc::new(TestHost);

    let key_for = |path: &std::path::Path| {
        YOUTUBE_COOKIES.lock().unwrap().cookies_path = Some(path.to_string_lossy().into_owned());
        info_cache_key(&host, "abc").expect("cache key")
    };
    let first = key_for(&first_path);
    let second = key_for(&second_path);
    let other_account = key_for(&account_path);
    YOUTUBE_COOKIES.lock().unwrap().cookies_path = None;

    assert_eq!(first, second);
    assert_ne!(first, other_account);
}

fn info(artists: &[&str], channel: &str, description: &str) -> YtDlpFullEntry {
    YtDlpFullEntry {
        release_year: None,
        release_date: None,
        album: None,
        artist: None,
        artists: Some(artists.iter().map(|s| s.to_string()).collect()),
        track: None,
        thumbnail: None,
        thumbnails: None,
        duration: None,
        title: None,
        uploader: Some(channel.to_string()),
        channel: Some(channel.to_string()),
        description: Some(description.to_string()),
    }
}

#[test]
fn performer_credits_drop_writers_and_keep_requested_artist() {
    let entry = info(
        &[
            "Drake",
            "Central Cee",
            "A. Graham",
            "D. Degrate",
            "H. Arsenault",
            "K. Barua",
            "O. Caesar-Su",
        ],
        "Drake",
        "Producer: Harley Arsenault\nProducer: Kid Masterpiece\nMixer: Noel Cadastre",
    );
    assert_eq!(
        performer_credits(
            &entry,
            &["Central Cee".to_string()],
            "On The Radar Freestyle"
        ),
        "Drake, Central Cee"
    );
}

#[test]
fn performer_credits_keep_only_primary_and_featured_and_drop_uncorroborated_noise() {
    let entry = info(
        &["Central Cee", "J Hus", "3lackondabeat"],
        "Central Cee",
        "Producer: 3lackondabeat\nComposer: Central Cee",
    );
    // Without a title feature, description Featured Artist, or performer hint,
    // only the primary artist survives; with a hint (e.g. from get-catalog),
    // the credited featured/co-lead artist is preserved while Producer stays dropped.
    assert_eq!(
        performer_credits(&entry, &["Central Cee".to_string()], "SLAUGHTER"),
        "Central Cee"
    );
    assert_eq!(
        performer_credits(
            &entry,
            &["Central Cee".to_string(), "J Hus".to_string()],
            "SLAUGHTER"
        ),
        "Central Cee, J Hus"
    );
}

#[test]
fn performer_credits_drop_unprotected_dj_credit_but_keep_hint() {
    let entry = info(
        &["DJ Khaled", "Central Cee", "DJ Random"],
        "Central Cee",
        "",
    );
    assert_eq!(
        performer_credits(&entry, &["DJ Khaled".to_string()], "Song"),
        "DJ Khaled, Central Cee"
    );
}

#[test]
fn performer_credits_drop_aliases_writers_producers_and_channel_handles() {
    // Legal aliases & unlabeled writers in `artists`, plus non-Topic channel handle
    let buju = info(
        &[
            "Buju Banton",
            "Capleton",
            "Richie Spice",
            "Chad Simpson",
            "Mark Myrie",
            "Richell Bonner",
            "Clifton George Bailey",
        ],
        "BujuBantonOfficial",
        "Producer: Mr. G\nMusic Publisher: Greensleeves Music Publishing",
    );
    assert_eq!(
        performer_credits(&buju, &["Buju Banton".to_string()], "Baba Boom Riddim"),
        "Buju Banton"
    );

    // Non-Topic real-name channel ("Donald Glover") must not be injected, while
    // `Associated Performer: ... feat. ...` preserves primary + featured artists.
    let gambino = info(
            &["Childish Gambino", "Jorja Smith", "Amaarae"],
            "Donald Glover",
            "Associated Performer: Childish Gambino feat. Jorja Smith & Amaarae\nExecutive Producer, Composer, Lyricist, Producer: Donald Glover",
        );
    assert_eq!(
        performer_credits(&gambino, &[], "In The Night"),
        "Childish Gambino, Jorja Smith, Amaarae"
    );

    // Inverted/all-caps alias + Arr: prefix + Topic channel
    let carlos = info(
        &["Don Carlos", "CARLOS, DON", "Arr: PALMER, ROBERT"],
        "Don Carlos - Topic",
        "",
    );
    assert_eq!(performer_credits(&carlos, &[], "Prophecy"), "Don Carlos");

    // Explicit Main Artist / Featured Artist description lines win even when also Producer
    let multi = info(
            &["Vybz Kartel", "Kemar McGregor", "Adidja Azim Palmer", "DJ MAC"],
            "VybzKartelRadio",
            "Main Artist: Vybz Kartel\nMain Artist: Kemar McGregor\nProducer: Kemar McGregor\nStudio Producer: DJ MAC\nComposer Lyricist: Adidja Azim Palmer",
        );
    assert_eq!(
        performer_credits(&multi, &[], "Girls Just Want To Have Fun"),
        "Vybz Kartel, Kemar McGregor"
    );

    // Plain Associated Performer (session musician) and placeholder Unknown are excluded
    let session = info(
        &["UB40", "Unknown"],
        "UB40",
        "Associated Performer: Laurence Parry\nComposer: James Brown",
    );
    assert_eq!(
        performer_credits(&session, &[], "One Woman Man (feat. Maxi Priest)"),
        "UB40, Maxi Priest"
    );
}

#[test]
fn performer_credits_with_ytm_drops_ytm_credited_producers_and_label_handles() {
    let skeng = info(
        &["Skeng", "Droptop", "Jah Vinci", "Notnice"],
        "Skeng",
        "Producer: Notnice Records\nStudio Producer: Droptop Records\nComposer: Jah Vinci",
    );
    assert_eq!(
        performer_credits_with_ytm(
            &skeng,
            &["Skeng".to_string()],
            &[
                "Skeng".to_string(),
                "Jah Vinci".to_string(),
                "Droptop".to_string(),
                "Notnice".to_string(),
            ],
            "Seh Feh",
        ),
        "Skeng, Jah Vinci"
    );
}

fn test_track(id: &str, number: u32) -> Track {
    Track {
        id: id.to_string(),
        title: id.to_string(),
        artist: "Artist".to_string(),
        album: String::new(),
        album_artist: None,
        year: String::new(),
        track_number: number,
        total_tracks: 3,
        duration: 180,
        cover_url: String::new(),
        preview_url: None,
        not_found_on_youtube: false,
    }
}

#[test]
fn excluded_playlist_tracks_are_dropped_before_enrichment() {
    let tracks = vec![
        test_track("keep-1", 1),
        test_track("-duplicate", 2),
        test_track("keep-2", 3),
    ];
    let kept = drop_excluded_tracks(tracks, &["-duplicate".to_string()]);
    assert_eq!(
        kept.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["keep-1", "keep-2"]
    );
    assert_eq!(kept[0].total_tracks, 2);
    assert_eq!(kept[1].track_number, 2);
}

#[test]
fn utf8_case_expansion_does_not_panic_in_clause_strip_or_year() {
    assert_eq!(
        strip_featured_artist_clause("İstanbul feat. Guest"),
        "İstanbul "
    );
    assert_eq!(
        strip_featured_artist_clause("Straße featuring Someone"),
        "Straße "
    );
    assert_eq!(extract_youtube_id("https://www.youtube.com/watch?v="), None);

    let entry = YtDlpFullEntry {
        release_year: None,
        release_date: Some("İ2024".to_string()),
        ..Default::default()
    };
    assert_eq!(year_from_full_entry(&entry), Some("İ202".to_string()));
}

#[test]
fn strip_featured_artist_clause_checks_later_bracketed_groups() {
    assert_eq!(
        strip_featured_artist_clause("Song (Remastered) (feat. Guest)"),
        "Song (Remastered) "
    );
    assert_eq!(
        strip_featured_artist_clause("Song [Live] [with Guest]"),
        "Song [Live] "
    );
}
