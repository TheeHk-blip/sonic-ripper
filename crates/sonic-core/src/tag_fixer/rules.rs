use super::*;

pub(super) fn exact_title_key(title: &str) -> String {
    let lower = title
        .to_lowercase()
        .replace('&', " and ")
        .replace(['\'', '’'], "");
    NON_ALNUM_RE
        .replace_all(&lower, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn version_signature(title: &str) -> Vec<String> {
    let mut tags: Vec<String> = VERSION_TAG_RE
        .find_iter(title)
        .map(|m| m.as_str().to_lowercase())
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

pub(super) fn title_match_keys(title: &str, artist: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let k1 = normkey(title, artist);
    if !k1.is_empty() {
        keys.push(k1);
    }
    let stripped = FEAT_STRIP_RE.replace(title, "").trim().to_string();
    let k2 = normkey(&stripped, artist);
    if !k2.is_empty() && !keys.contains(&k2) {
        keys.push(k2);
    }
    keys
}

pub fn credited_artists_for_track(artist_value: &str, titles: &[&str]) -> String {
    let mut names = Vec::new();
    for part in split_unlinked_artists(artist_value) {
        if !is_placeholder_credit(&part) {
            push_unique_credit(&mut names, part);
        }
    }
    for title in titles {
        for feat in featured_from_title(title) {
            if !is_placeholder_credit(&feat) {
                push_unique_credit(&mut names, feat);
            }
        }
    }
    names.join(", ")
}

pub fn clean_local_artist_tag(
    current_artist: &str,
    titles: &[&str],
    primary_artist: &str,
    strict: bool,
) -> String {
    if strict && !primary_artist.trim().is_empty() {
        let mut names = Vec::new();
        push_unique_credit(&mut names, primary_artist.trim().to_string());
        for title in titles {
            for feat in featured_from_title(title) {
                if !is_placeholder_credit(&feat) {
                    push_unique_credit(&mut names, feat);
                }
            }
        }
        return names.join(", ");
    }

    let parts = split_unlinked_artists(current_artist);
    let mut candidates = Vec::new();
    if !primary_artist.trim().is_empty() {
        candidates.push(primary_artist.trim().to_string());
    } else if let Some(first) = parts.first() {
        candidates.push(first.clone());
    }

    let mut cleaned = Vec::new();
    let mut i = 0;
    while i < parts.len() {
        let part = &parts[i];
        let next = parts.get(i + 1).map(String::as_str).unwrap_or("");
        if !next.is_empty()
            && role_lead_matches(part)
            && next.chars().any(|c| c.is_alphabetic())
            && next == next.to_uppercase()
        {
            i += 2;
            continue;
        }
        if !next.is_empty() && is_inverted_or_alias_credit(&format!("{part}, {next}"), &candidates)
        {
            i += 2;
            continue;
        }
        let stripped = artist_from_uploader(part).unwrap_or_else(|| part.clone());
        if is_non_performer_credit(&stripped, &[], &candidates) {
            i += 1;
            continue;
        }
        push_unique_credit(&mut cleaned, stripped);
        i += 1;
    }

    for title in titles {
        for feat in featured_from_title(title) {
            if !is_placeholder_credit(&feat) {
                push_unique_credit(&mut cleaned, feat);
            }
        }
    }
    cleaned.join(", ")
}

pub fn reconcile_without_info(
    current_artist: &str,
    ytm_artist: &str,
    primary_artist: &str,
    titles: &[&str],
    strict: bool,
) -> String {
    let local_clean = clean_local_artist_tag(current_artist, titles, primary_artist, strict);
    if local_clean.is_empty() {
        return credited_artists_for_track(ytm_artist, titles);
    }

    let local_parts: Vec<String> = local_clean
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let ytm_parts: Vec<String> = credited_artists_for_track(ytm_artist, titles)
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if local_parts.len() >= 3 && !ytm_parts.is_empty() && ytm_parts.len() < local_parts.len() {
        let ytm_keys: HashSet<String> = ytm_parts.iter().map(|s| s.to_lowercase()).collect();
        let mut pruned: Vec<String> = local_parts
            .into_iter()
            .filter(|p| ytm_keys.contains(&p.to_lowercase()))
            .collect();
        if !pruned.is_empty() {
            for title in titles {
                for feat in featured_from_title(title) {
                    if !is_placeholder_credit(&feat) {
                        push_unique_credit(&mut pruned, feat);
                    }
                }
            }
            return pruned.join(", ");
        }
    }

    local_clean
}

pub(super) fn looks_suspicious_artist(
    current_artist: &str,
    title: &str,
    artist_name: &str,
) -> bool {
    let cur = current_artist.trim();
    if cur.is_empty() || cur.contains(" & ") || cur.contains("- Topic") {
        return true;
    }
    let parts: Vec<&str> = cur
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let candidates = if artist_name.trim().is_empty() {
        Vec::new()
    } else {
        vec![artist_name.trim().to_string()]
    };
    for part in &parts {
        if is_non_performer_credit(part, &[], &candidates) {
            return true;
        }
    }
    for feat in featured_from_title(title) {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(&feat)) {
            return true;
        }
    }
    !artist_name.trim().is_empty() && parts.len() > 1
}

pub(super) fn release_key_for_file(
    path: &Path,
    artist_dir: &Path,
    tags: &[(String, String)],
    state: &ArtistState,
    index: Option<&YtmIndex>,
    artist_name: &str,
) -> Option<String> {
    let rel = path.strip_prefix(artist_dir).ok()?;
    let comps: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if comps.len() < 2 || comps[0].eq_ignore_ascii_case("SINGLES") {
        return None;
    }
    let rel_folder = comps[..comps.len() - 1].join("/");
    for (title, rec) in &state.albums {
        if rec.folder == rel_folder {
            return Some(if rec.release_key.is_empty() {
                normkey(title, artist_name)
            } else {
                rec.release_key.clone()
            });
        }
    }
    let album_name =
        probe_tag_value(tags, "album").unwrap_or_else(|| comps[comps.len() - 2].clone());
    let want_key = album_key(&album_name, artist_name);
    let idx = index?;
    if idx.albums.contains_key(&want_key) {
        return Some(want_key);
    }
    for (k, entry) in &idx.albums {
        let entry_name = if entry.title.is_empty() {
            k.as_str()
        } else {
            entry.title.as_str()
        };
        if album_key(entry_name, artist_name) == want_key {
            return Some(k.clone());
        }
    }
    None
}
