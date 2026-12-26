use super::*;

#[test]
fn sanitize_filename_blocks_dot_segments_and_empty() {
    assert_eq!(sanitize_filename("."), "_");
    assert_eq!(sanitize_filename(".."), "_");
    assert_eq!(sanitize_filename("   "), "_");
    assert_eq!(sanitize_filename("A/B:C"), "A_B_C");
}

#[test]
fn non_ascii_slug_and_normkey_do_not_collide_empty() {
    let s1 = slug("宇多田ヒカル");
    let s2 = slug("Анна");
    assert!(!s1.is_empty());
    assert!(!s2.is_empty());
    assert_ne!(s1, s2);
    assert!(!normkey("宇多田ヒカル", "").is_empty());
    assert_eq!(
        album_key("Artist - My Album (Deluxe)", "Artist"),
        "my album"
    );
}

#[cfg(unix)]
#[test]
fn collect_audio_files_recursive_breaks_symlink_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let track = sub.join("song.opus");
    std::fs::write(&track, b"opus").unwrap();
    std::os::unix::fs::symlink(dir.path(), sub.join("loop")).unwrap();

    let found = collect_audio_files_recursive(dir.path());
    assert_eq!(found, vec![track]);
}

#[test]
fn find_artist_dir_recursive_finds_nested_subgenre_and_skips_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("GENRE").join("SUBGENRE").join("SADE");
    std::fs::create_dir_all(&nested).unwrap();
    let hidden = dir.path().join(".hidden").join("Sade");
    std::fs::create_dir_all(&hidden).unwrap();

    let found = find_artist_dir_recursive(dir.path(), "Sade", MAX_ARTIST_SEARCH_DEPTH);
    assert_eq!(found, Some(nested));

    assert_eq!(
        find_artist_dir_recursive(dir.path(), "Unknown", MAX_ARTIST_SEARCH_DEPTH),
        None
    );
}

fn member(title: &str, explicit: bool) -> ytm_index::YtmMemberRow {
    ytm_index::YtmMemberRow {
        video_id: Some(format!("vid-{title}")),
        title: title.into(),
        explicit,
        ..Default::default()
    }
}

#[test]
fn variant_base_title_strips_only_explicit_clean_radio_markers() {
    assert_eq!(variant_base_title("Song (Explicit)"), "song");
    assert_eq!(variant_base_title("Song [Explicit Version]"), "song");
    assert_eq!(variant_base_title("Song (Radio Edit)"), "song");
    assert_eq!(variant_base_title("Song (Clean)"), "song");
    assert_eq!(variant_base_title("Song - Radio Edit"), "song");
    assert_eq!(
        variant_base_title("Song (Deluxe) (Explicit)"),
        "song (deluxe)"
    );
    assert_ne!(
        variant_base_title("Song (Explicit)"),
        variant_base_title("Song (Acoustic)")
    );
    assert_ne!(
        variant_base_title("Song"),
        variant_base_title("Song (Live)")
    );
    assert_ne!(
        variant_base_title("Song"),
        variant_base_title("Song (Remix)")
    );
}

#[test]
fn select_variant_exclusion_indices_never_skips_only_or_all_same_side() {
    let only_explicit = vec![member("Solo Track", true)];
    assert!(
        select_variant_exclusion_indices(
            &only_explicit,
            ExplicitPreference::SkipExplicit,
            |m| &m.title,
            |m| m.explicit
        )
        .is_empty()
    );

    let only_clean = vec![member("Clean Track", false)];
    assert!(
        select_variant_exclusion_indices(
            &only_clean,
            ExplicitPreference::SkipClean,
            |m| &m.title,
            |m| m.explicit
        )
        .is_empty()
    );

    let all_explicit = vec![member("A", true), member("B", true), member("C", true)];
    assert!(
        select_variant_exclusion_indices(
            &all_explicit,
            ExplicitPreference::SkipExplicit,
            |m| &m.title,
            |m| m.explicit
        )
        .is_empty()
    );

    // Same base title, both explicit -> neither dropped.
    let two_explicit = vec![member("Hit", true), member("Hit (Explicit)", true)];
    assert!(
        select_variant_exclusion_indices(
            &two_explicit,
            ExplicitPreference::SkipExplicit,
            |m| &m.title,
            |m| m.explicit
        )
        .is_empty()
    );
}

#[test]
fn select_variant_exclusion_indices_handles_pairs_musical_variants_and_triplets() {
    let tracks = vec![
        member("Hit", true),
        member("Hit (Radio Edit)", false),
        member("Hit (Acoustic)", false),
        member("Other", true),
    ];

    let skip_clean = select_variant_exclusion_indices(
        &tracks,
        ExplicitPreference::SkipClean,
        |m| &m.title,
        |m| m.explicit,
    );
    assert_eq!(skip_clean, HashSet::from([1]));

    let skip_explicit = select_variant_exclusion_indices(
        &tracks,
        ExplicitPreference::SkipExplicit,
        |m| &m.title,
        |m| m.explicit,
    );
    assert_eq!(skip_explicit, HashSet::from([0]));

    // Three variants: Explicit + Radio Edit + Clean -> never drops all 3.
    let triplet = vec![
        member("Hit", true),
        member("Hit (Radio Edit)", false),
        member("Hit (Clean)", false),
    ];
    let drop_clean = select_variant_exclusion_indices(
        &triplet,
        ExplicitPreference::SkipClean,
        |m| &m.title,
        |m| m.explicit,
    );
    assert_eq!(drop_clean, HashSet::from([1, 2]));
    let drop_explicit = select_variant_exclusion_indices(
        &triplet,
        ExplicitPreference::SkipExplicit,
        |m| &m.title,
        |m| m.explicit,
    );
    assert_eq!(drop_explicit, HashSet::from([0]));
}

#[test]
fn select_album_pair_exclusion_keys_pairs_matching_tracklists_only() {
    let exp_tracks = vec![member("Intro", false), member("Hit", true), member("Outro", true)];
    let clean_tracks = vec![
        member("Intro", false),
        member("Hit (Radio Edit)", false),
        member("Outro", false),
    ];
    let deluxe_tracks = vec![
        member("Intro", false),
        member("Hit", false),
        member("Outro", false),
        member("Bonus 1", false),
        member("Bonus 2", false),
    ];

    let albums = vec![
        AlbumVariantCandidate {
            key: "alb_exp",
            kind: "album",
            title: "My Album (Explicit)",
            year: "2020",
            explicit: true,
            members: &exp_tracks,
        },
        AlbumVariantCandidate {
            key: "alb_clean",
            kind: "album",
            title: "My Album (Clean)",
            year: "2020",
            explicit: false,
            members: &clean_tracks,
        },
        AlbumVariantCandidate {
            key: "alb_deluxe",
            kind: "album",
            title: "My Album",
            year: "2020",
            explicit: false,
            members: &deluxe_tracks,
        },
    ];

    let skip_clean = select_album_pair_exclusion_keys(&albums, ExplicitPreference::SkipClean);
    assert_eq!(skip_clean, HashSet::from(["alb_clean".to_string()]));

    let skip_explicit = select_album_pair_exclusion_keys(&albums, ExplicitPreference::SkipExplicit);
    assert_eq!(skip_explicit, HashSet::from(["alb_exp".to_string()]));
}

#[test]
fn single_overrides_album_variant_only_when_album_has_only_disallowed_side() {
    let mut map = HashMap::new();
    map.insert("hit".to_string(), (false, true)); // album only has clean
    map.insert("both".to_string(), (true, true)); // album has both

    assert!(single_overrides_album_variant(
        "Hit",
        true,
        &map,
        ExplicitPreference::SkipClean
    ));
    assert!(!single_overrides_album_variant(
        "Hit (Radio Edit)",
        false,
        &map,
        ExplicitPreference::SkipClean
    ));
    assert!(!single_overrides_album_variant(
        "Both",
        true,
        &map,
        ExplicitPreference::SkipClean
    ));
    assert!(!single_overrides_album_variant(
        "Hit",
        true,
        &map,
        ExplicitPreference::KeepAll
    ));
}
