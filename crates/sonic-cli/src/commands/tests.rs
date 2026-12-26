use super::*;

fn item(key: &str, title: &str, recommended: bool) -> CatalogItem {
    CatalogItem {
        key: key.into(),
        kind: "album".into(),
        title: title.into(),
        year: "2020".into(),
        playlist_id: None,
        video_id: None,
        cover_url: None,
        explicit: false,
        track_count: 10,
        tracks: Vec::new(),
        status: "pending".into(),
        disk_location: None,
        wiki_matched: true,
        is_dub_or_reissue: false,
        recommended,
        error: None,
    }
}

#[test]
fn select_keys_handles_ranges_indices_titles_and_keywords() {
    let items = vec![
        item("a1", "Alpha", true),
        item("a2", "Beta Live", false),
        item("a3", "Gamma", true),
    ];
    assert_eq!(select_keys_from_spec(&items, "all"), vec!["a1", "a2", "a3"]);
    assert_eq!(select_keys_from_spec(&items, "none"), Vec::<String>::new());
    assert_eq!(
        select_keys_from_spec(&items, "recommended"),
        vec!["a1", "a3"]
    );
    assert_eq!(select_keys_from_spec(&items, "1,3"), vec!["a1", "a3"]);
    assert_eq!(select_keys_from_spec(&items, "1-2"), vec!["a1", "a2"]);
    assert_eq!(select_keys_from_spec(&items, "gamma"), vec!["a3"]);
}

#[test]
fn normalize_catalog_argv_rewrites_bracket_forms_and_rejoins_tokens() {
    let argv = vec![
        "sonic-cli".into(),
        "catalog".into(),
        "--artists['cleo".into(),
        "sol',".into(),
        "'sade']".into(),
        "--albums[[1,".into(),
        "2],".into(),
        "[4,5]]".into(),
        "--songs[smooth".into(),
        "operator,".into(),
        "taboo]".into(),
        "--".into(),
        "--artists[ignored]".into(),
    ];
    let out = normalize_catalog_argv(argv).unwrap();
    assert_eq!(
        out,
        vec![
            "sonic-cli",
            "catalog",
            "--artists",
            "['cleo sol', 'sade']",
            "--albums",
            "[[1, 2], [4,5]]",
            "--songs",
            "[smooth operator, taboo]",
            "--",
            "--artists[ignored]",
        ]
    );
}

#[test]
fn normalize_catalog_argv_errors_on_unclosed_bracket() {
    let argv = vec!["sonic-cli".into(), "catalog".into(), "--artists[a,".into()];
    assert!(normalize_catalog_argv(argv).is_err());
}

#[test]
fn parse_loose_list_handles_json_quotes_and_bare_items() {
    assert_eq!(
        parse_loose_list(r#"["Cleo Sol", "Sade"]"#),
        vec!["Cleo Sol", "Sade"]
    );
    assert_eq!(
        parse_loose_list("['Cleo Sol', 'Sade']"),
        vec!["Cleo Sol", "Sade"]
    );
    assert_eq!(parse_loose_list("[a, b]"), vec!["a", "b"]);
    assert_eq!(parse_loose_list("a, b"), vec!["a", "b"]);
}

#[test]
fn parse_album_matrix_handles_nested_flat_and_errors() {
    let nested = vec!["[[1, 2], [4, 5]]".to_string()];
    assert_eq!(
        parse_album_matrix(&nested, 2).unwrap(),
        vec![Some("1,2".to_string()), Some("4,5".to_string())]
    );

    let with_empty = vec!["[[], [\"Diamond Life\"]]".to_string()];
    assert_eq!(
        parse_album_matrix(&with_empty, 2).unwrap(),
        vec![None, Some("Diamond Life".to_string())]
    );

    let single_flat = vec!["1,3-5".to_string()];
    assert_eq!(
        parse_album_matrix(&single_flat, 1).unwrap(),
        vec![Some("1,3-5".to_string())]
    );

    let broadcast = vec!["all".to_string()];
    assert_eq!(
        parse_album_matrix(&broadcast, 2).unwrap(),
        vec![Some("all".to_string()), Some("all".to_string())]
    );

    let mismatch = vec!["[[1], [2], [3]]".to_string()];
    assert!(parse_album_matrix(&mismatch, 2).is_err());
}

#[test]
fn parse_song_matrix_handles_nested_flat_and_errors() {
    let nested = vec!["[[the big unknown],[one, shine]]".to_string()];
    assert_eq!(
        parse_song_matrix(&nested, 2).unwrap(),
        vec![
            vec!["the big unknown".to_string()],
            vec!["one".to_string(), "shine".to_string()],
        ]
    );

    let with_empty = vec!["[[], ['one', 'shine']]".to_string()];
    assert_eq!(
        parse_song_matrix(&with_empty, 2).unwrap(),
        vec![
            Vec::<String>::new(),
            vec!["one".to_string(), "shine".to_string()],
        ]
    );

    let single_flat = vec!["['Smooth Operator', 'Your Love Is King']".to_string()];
    assert_eq!(
        parse_song_matrix(&single_flat, 1).unwrap(),
        vec![vec![
            "Smooth Operator".to_string(),
            "Your Love Is King".to_string(),
        ]]
    );

    let mismatch = vec!["[['a'], ['b'], ['c']]".to_string()];
    assert!(parse_song_matrix(&mismatch, 2).is_err());
}

#[test]
fn filter_detached_selection_args_keeps_skip_explicit_and_skip_clean() {
    let raw: Vec<std::ffi::OsString> = vec![
        "catalog".into(),
        "Sade".into(),
        "--select".into(),
        "--skip-clean".into(),
    ];
    let filtered = crate::detach::filter_detached_selection_args(&raw);
    assert_eq!(
        filtered,
        vec![
            std::ffi::OsString::from("catalog"),
            std::ffi::OsString::from("Sade"),
            std::ffi::OsString::from("--skip-clean"),
        ]
    );
}

#[test]
fn catalog_args_skip_flags_are_mutually_exclusive() {
    use clap::Parser;
    let ok = crate::cli::Cli::try_parse_from(["sonic-cli", "catalog", "Sade", "--skip-explicit"]);
    assert!(ok.is_ok());

    let conflict = crate::cli::Cli::try_parse_from([
        "sonic-cli",
        "catalog",
        "Sade",
        "--skip-explicit",
        "--skip-clean",
    ]);
    assert!(conflict.is_err());
}

#[test]
fn format_explicit_tag_handles_clean_explicit_and_mixed_albums() {
    let mut clean_single = item("s1", "Calm", true);
    clean_single.kind = "single".into();
    assert_eq!(format_explicit_tag(&clean_single), " [clean]");

    let mut exp_single = item("s2", "Raw", true);
    exp_single.kind = "single".into();
    exp_single.explicit = true;
    assert_eq!(format_explicit_tag(&exp_single), " [explicit]");

    let mut mixed_album = item("a1", "Mixed", true);
    mixed_album.explicit = true;
    mixed_album.tracks = vec![
        sonic_core::catalog::CatalogTrackPreview {
            title: "Intro".into(),
            artist: "A".into(),
            video_id: None,
            explicit: false,
        },
        sonic_core::catalog::CatalogTrackPreview {
            title: "Hit".into(),
            artist: "A".into(),
            video_id: None,
            explicit: true,
        },
        sonic_core::catalog::CatalogTrackPreview {
            title: "Outro".into(),
            artist: "A".into(),
            video_id: None,
            explicit: false,
        },
    ];
    assert_eq!(format_explicit_tag(&mixed_album), " [explicit 1/3]");
}

#[test]
fn format_checkbox_line_includes_explicit_tag_and_preserves_suffix() {
    let mut exp_single = item("s1", "A Very Long Track Title For Testing Narrow Widths", true);
    exp_single.kind = "single".into();
    exp_single.explicit = true;
    exp_single.wiki_matched = true;

    let wide = format_checkbox_line(&exp_single, true, true, 120, 40);
    assert_eq!(
        wide,
        "> [x] 2020  A Very Long Track Title For Testing Narrow Widths (pending) [explicit] [w]"
    );

    let narrow = format_checkbox_line(&exp_single, false, false, 60, 20);
    assert!(narrow.ends_with(" (pending) [explicit] [w]"));
    assert!(narrow.chars().count() <= 60);
}
