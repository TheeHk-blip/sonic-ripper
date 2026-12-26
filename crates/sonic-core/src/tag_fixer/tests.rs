use super::*;

#[test]
fn reconcile_preserves_clean_coartists_and_drops_bloated_aliases() {
    assert_eq!(
        reconcile_without_info(
            "Skeng, Shane O",
            "Skeng",
            "Skeng",
            &["Hasta Lavista"],
            false
        ),
        "Skeng, Shane O"
    );
    assert_eq!(
        reconcile_without_info(
            "Skeng, 9MR, Big Hitz, Kevon Douglas",
            "Skeng, 9MR",
            "Skeng",
            &["Easy Duppy"],
            false
        ),
        "Skeng, 9MR"
    );
    assert_eq!(
        reconcile_without_info("Skeng", "Skeng", "Skeng", &["Target (feat. Tyga)"], false),
        "Skeng, Tyga"
    );
}

#[test]
fn exact_title_and_version_signature_prevent_remix_collisions() {
    assert_ne!(
        version_signature("Likkle Miss (THE FINE NINE Remix)"),
        version_signature("Likkle Miss")
    );
    assert_eq!(
        exact_title_key("Likkle Miss (THE FINE NINE Remix)"),
        "likkle miss the fine nine remix"
    );
}
