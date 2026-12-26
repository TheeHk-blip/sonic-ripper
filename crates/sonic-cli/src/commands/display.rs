use super::*;

pub(super) fn format_explicit_tag(item: &CatalogItem) -> String {
    if !item.tracks.is_empty() {
        let exp_count = item.tracks.iter().filter(|t| t.explicit).count();
        let total = item.tracks.len();
        if exp_count == 0 {
            " [clean]".to_string()
        } else if exp_count == total {
            " [explicit]".to_string()
        } else {
            format!(" [explicit {exp_count}/{total}]")
        }
    } else if item.explicit {
        " [explicit]".to_string()
    } else {
        " [clean]".to_string()
    }
}

pub(super) fn print_items(heading: &str, items: &[&CatalogItem]) {
    println!("\n{heading} ({}):", items.len());
    for (idx, item) in items.iter().enumerate() {
        let year = if item.year.is_empty() {
            "----"
        } else {
            item.year.as_str()
        };
        let mark = if item.recommended { "*" } else { " " };
        let explicit = format_explicit_tag(item);
        let wiki = if item.wiki_matched { " [wiki]" } else { "" };
        println!(
            "  {:>3}. {mark} {year}  {}  ({}){explicit}{wiki}",
            idx + 1,
            item.title,
            item.status
        );
    }
}

pub(super) fn print_discover_summary(discover: &CatalogDiscoverResult, include_dubs: bool) {
    println!(
        "Artist: {} ({})",
        discover.display_artist, discover.artist_folder
    );
    println!("Wiki:   {}", discover.wiki_summary);
    if let Some(ref warn) = discover.index_warning {
        println!("Note:   {warn}");
    }
    let albums: Vec<&CatalogItem> = discover
        .albums
        .iter()
        .filter(|i| include_dubs || !i.is_dub_or_reissue)
        .collect();
    let singles: Vec<&CatalogItem> = discover
        .singles
        .iter()
        .filter(|i| include_dubs || !i.is_dub_or_reissue)
        .collect();
    print_items("Albums & EPs", &albums);
    print_items("Singles", &singles);
}

pub(super) fn print_download_summary(result: &CatalogDownloadResult) {
    println!("\nDone for {} ({}):", result.artist, result.artist_folder);
    println!(
        "  Albums:  {} downloaded, {} skipped, {} failed",
        result.albums_downloaded, result.albums_skipped, result.albums_failed
    );
    println!(
        "  Singles: {} downloaded, {} skipped, {} failed",
        result.singles_downloaded, result.singles_skipped, result.singles_failed
    );
    if result.cancelled {
        println!("  Status:  cancelled");
    }
}

pub(super) fn print_fix_tags_summary(result: &FixTagsResult) {
    let mode = if result.dry_run { " [dry-run]" } else { "" };
    println!(
        "Tag fixer{mode} ({}) — scanned {}, {} {}, unchanged {}, failed {} ({:.2}s)",
        result.folder,
        result.scanned,
        if result.dry_run {
            "would update"
        } else {
            "updated"
        },
        if result.dry_run {
            result.jobs.len()
        } else {
            result.updated
        },
        result.unchanged,
        result.failed,
        result.elapsed_secs
    );
    if result.avoided {
        if let Some(ref reason) = result.avoided_reason {
            println!("  Skipped: {reason}");
        }
    }
    if !result.jobs.is_empty() {
        println!();
        for job in &result.jobs {
            println!(
                "  {}  [{}]\n    {}  ->  {}",
                job.relative_path, job.source, job.current_artist, job.new_artist
            );
        }
    }
    for err in &result.errors {
        eprintln!("  Error: {err}");
    }
}
