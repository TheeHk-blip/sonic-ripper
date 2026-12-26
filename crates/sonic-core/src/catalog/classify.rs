use super::*;

pub(super) static DUB_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:dub|dubs|dubwise|dubplate|version|versions|riddim|riddims|instrumental|instrumentals|beats?)\b")
        .unwrap()
});
pub(super) static REISSUE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)\b\d+\s*(?:st|nd|rd|th)?\s*anniversary\b|\b(?:anniversary|remaster(?:ed)?|reissue(?:d)?|re-record(?:ed|ing)?|re-recording)\b",
    )
    .unwrap()
});

pub(super) static SUFFIX_VARIANT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\((?:Explicit|Clean)\)\s*$").unwrap());

pub(super) use crate::ytm_index::{
    is_explicit_variant, title_has_clean_marker, title_has_explicit_marker, variant_base_title,
};

/// Return the indices of items to exclude under `pref`.
/// Strictly conditional: for each base-title group, exclusions only apply when
/// BOTH explicit and non-explicit variants exist in that group, so single-version
/// tracks and all-explicit / all-clean groups are never reduced to zero.
pub(super) fn select_variant_exclusion_indices<T>(
    items: &[T],
    pref: ExplicitPreference,
    title: impl Fn(&T) -> &str,
    explicit: impl Fn(&T) -> bool,
) -> HashSet<usize> {
    let mut excluded = HashSet::new();
    if pref == ExplicitPreference::KeepAll || items.len() < 2 {
        return excluded;
    }

    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        let base = variant_base_title(title(item));
        if !base.is_empty() {
            groups.entry(base).or_default().push(idx);
        }
    }

    for indices in groups.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let mut explicit_idxs = Vec::new();
        let mut clean_idxs = Vec::new();
        for idx in indices {
            if is_explicit_variant(title(&items[idx]), explicit(&items[idx])) {
                explicit_idxs.push(idx);
            } else {
                clean_idxs.push(idx);
            }
        }
        if explicit_idxs.is_empty() || clean_idxs.is_empty() {
            continue;
        }
        match pref {
            ExplicitPreference::SkipExplicit => excluded.extend(explicit_idxs),
            ExplicitPreference::SkipClean => excluded.extend(clean_idxs),
            ExplicitPreference::KeepAll => {}
        }
    }

    if excluded.len() >= items.len() {
        excluded.clear();
    }
    excluded
}

pub(super) struct AlbumVariantCandidate<'a> {
    pub(super) key: &'a str,
    pub(super) kind: &'a str,
    pub(super) title: &'a str,
    pub(super) year: &'a str,
    pub(super) explicit: bool,
    pub(super) members: &'a [ytm_index::YtmMemberRow],
}

fn album_track_base_set(members: &[ytm_index::YtmMemberRow]) -> HashSet<String> {
    members
        .iter()
        .map(|m| variant_base_title(&m.title))
        .filter(|s| !s.is_empty())
        .collect()
}

fn album_candidates_pair(a: &AlbumVariantCandidate<'_>, b: &AlbumVariantCandidate<'_>) -> bool {
    if !a.members.is_empty() && !b.members.is_empty() {
        let set_a = album_track_base_set(a.members);
        let set_b = album_track_base_set(b.members);
        let max_len = set_a.len().max(set_b.len());
        if max_len == 0 || set_a.len().abs_diff(set_b.len()) > 1 {
            return false;
        }
        let overlap = set_a.intersection(&set_b).count();
        overlap * 100 >= max_len * 85
    } else {
        let years_compatible = a.year.is_empty() || b.year.is_empty() || a.year == b.year;
        let explicit_differs =
            is_explicit_variant(a.title, a.explicit) != is_explicit_variant(b.title, b.explicit);
        let has_marker = title_has_explicit_marker(a.title)
            || title_has_clean_marker(a.title)
            || title_has_explicit_marker(b.title)
            || title_has_clean_marker(b.title);
        years_compatible && (explicit_differs || has_marker)
    }
}

/// Return release keys to exclude when two or more matching album/EP editions
/// exist as clean vs. explicit variants. Distinct releases (e.g. Standard vs.
/// Deluxe with extra tracks) are never paired, and a component is never fully
/// excluded.
pub(super) fn select_album_pair_exclusion_keys(
    candidates: &[AlbumVariantCandidate<'_>],
    pref: ExplicitPreference,
) -> HashSet<String> {
    let mut excluded = HashSet::new();
    if pref == ExplicitPreference::KeepAll || candidates.len() < 2 {
        return excluded;
    }

    let mut groups: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (idx, c) in candidates.iter().enumerate() {
        let base = variant_base_title(c.title);
        if !base.is_empty() {
            groups
                .entry((c.kind.to_string(), base))
                .or_default()
                .push(idx);
        }
    }

    for indices in groups.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let mut visited = vec![false; indices.len()];
        for start in 0..indices.len() {
            if visited[start] {
                continue;
            }
            let mut stack = vec![start];
            let mut component = Vec::new();
            visited[start] = true;
            while let Some(pos) = stack.pop() {
                component.push(indices[pos]);
                for next in 0..indices.len() {
                    if !visited[next]
                        && album_candidates_pair(&candidates[indices[pos]], &candidates[indices[next]])
                    {
                        visited[next] = true;
                        stack.push(next);
                    }
                }
            }
            if component.len() < 2 {
                continue;
            }
            let all_have_members = component
                .iter()
                .all(|&idx| !candidates[idx].members.is_empty());
            let scores: Vec<(usize, usize)> = component
                .iter()
                .map(|&idx| {
                    let c = &candidates[idx];
                    let score = if all_have_members {
                        c.members
                            .iter()
                            .filter(|m| is_explicit_variant(&m.title, m.explicit))
                            .count()
                    } else {
                        usize::from(is_explicit_variant(c.title, c.explicit))
                    };
                    (idx, score)
                })
                .collect();

            let Some(min_score) = scores.iter().map(|(_, s)| *s).min() else {
                continue;
            };
            let Some(max_score) = scores.iter().map(|(_, s)| *s).max() else {
                continue;
            };
            if min_score == max_score {
                continue;
            }

            for (idx, score) in scores {
                let drop_item = match pref {
                    ExplicitPreference::SkipExplicit => score > min_score,
                    ExplicitPreference::SkipClean => score < max_score,
                    ExplicitPreference::KeepAll => false,
                };
                if drop_item {
                    excluded.insert(candidates[idx].key.to_string());
                }
            }
        }
    }

    excluded
}

/// Map `variant_base_title` of album/EP member tracks to `(has_explicit, has_clean)`
/// so cross-scope single dedupe respects the user's explicit preference.
pub(super) fn build_member_explicit_map(index: &YtmIndex) -> HashMap<String, (bool, bool)> {
    let mut map: HashMap<String, (bool, bool)> = HashMap::new();
    for (rkey, rows) in &index.members {
        let Some(rel) = index.albums.get(rkey) else {
            continue;
        };
        if rel.release_type == "single" {
            continue;
        }
        for row in rows {
            let base = variant_base_title(&row.title);
            if base.is_empty() {
                continue;
            }
            let entry = map.entry(base).or_insert((false, false));
            if is_explicit_variant(&row.title, row.explicit) {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
        }
    }
    map
}

/// Return true if a standalone single should still be considered even though a
/// matching album track exists, because the album only has the disallowed
/// explicit/clean variant.
pub(super) fn single_overrides_album_variant(
    single_title: &str,
    single_explicit: bool,
    member_explicit_map: &HashMap<String, (bool, bool)>,
    pref: ExplicitPreference,
) -> bool {
    if pref == ExplicitPreference::KeepAll {
        return false;
    }
    let base = variant_base_title(single_title);
    let Some(&(has_explicit, has_clean)) = member_explicit_map.get(&base) else {
        return false;
    };
    let is_exp = is_explicit_variant(single_title, single_explicit);
    match pref {
        ExplicitPreference::SkipClean => is_exp && !has_explicit && has_clean,
        ExplicitPreference::SkipExplicit => !is_exp && has_explicit && !has_clean,
        ExplicitPreference::KeepAll => false,
    }
}

pub fn is_dub_release(title: &str) -> bool {
    DUB_RE.is_match(title)
}

pub fn is_rerelease(title: &str) -> bool {
    REISSUE_RE.is_match(title)
}

pub(super) struct ExistingDiskCatalog {
    pub(super) singles: Vec<(String, String)>, // (normkey(stem), filename)
    pub(super) albums: HashMap<String, String>, // album_key -> relative folder path
}

pub(super) fn has_audio_files_shallow(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "flac" | "mp3" | "m4a" | "ogg" | "opus" | "wav" | "aac" | "wma"
                ) {
                    return true;
                }
            }
        }
    }
    false
}

pub(super) fn scan_existing_disk_catalog(root: &Path, artist: &str) -> ExistingDiskCatalog {
    let mut singles = Vec::new();
    let singles_dir = root.join("SINGLES");
    if singles_dir.is_dir() {
        for file in collect_audio_files_shallow(&singles_dir) {
            if let (Some(stem), Some(fname)) = (
                file.file_stem().and_then(|s| s.to_str()),
                file.file_name().and_then(|n| n.to_str()),
            ) {
                let nk = normkey(stem, "");
                if !nk.is_empty() {
                    singles.push((nk, fname.to_string()));
                }
            }
        }
    }

    let mut albums = HashMap::new();
    for base in [root.to_path_buf(), root.join("EP")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !is_library_folder(&folder) || !has_audio_files_shallow(&folder) {
                continue;
            }
            if let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
                let key = album_key(name, artist);
                if let Ok(rel) = folder.strip_prefix(root) {
                    albums
                        .entry(key)
                        .or_insert_with(|| rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }

    ExistingDiskCatalog { singles, albums }
}

pub(super) fn find_existing_album(root: &Path, title: &str, artist: &str) -> Option<PathBuf> {
    let want = album_key(title, artist);
    for base in [root.to_path_buf(), root.join("EP")] {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !is_library_folder(&folder) || !has_audio_files_shallow(&folder) {
                continue;
            }
            if let Some(name) = folder.file_name().and_then(|n| n.to_str()) {
                if album_key(name, artist) == want {
                    return Some(folder);
                }
            }
        }
    }
    None
}

pub(super) fn list_existing_singles(root: &Path) -> Vec<(String, PathBuf)> {
    let dest = root.join("SINGLES");
    if !dest.is_dir() {
        return Vec::new();
    }
    collect_audio_files_shallow(&dest)
        .into_iter()
        .filter_map(|file| {
            let stem = file.file_stem()?.to_str()?;
            let nk = normkey(stem, "");
            (!nk.is_empty()).then_some((nk, file))
        })
        .collect()
}

pub(super) async fn scan_disk_album_titles(app: &HostRef, root: &Path) -> HashSet<String> {
    let root_owned = root.to_path_buf();
    let audio_files = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for base in [root_owned.clone(), root_owned.join("EP")] {
            if let Ok(entries) = std::fs::read_dir(&base) {
                for entry in entries.flatten() {
                    let folder = entry.path();
                    if is_library_folder(&folder) {
                        out.extend(collect_audio_files_shallow(&folder));
                    }
                }
            }
        }
        out
    })
    .await
    .unwrap_or_default();
    if audio_files.is_empty() {
        return HashSet::new();
    }

    let sem = Arc::new(Semaphore::new(8));
    let mut set = tokio::task::JoinSet::new();
    for path in audio_files {
        let app_clone = app.clone();
        let Ok(permit) = sem.clone().acquire_owned().await else {
            break;
        };
        set.spawn(async move {
            let _permit = permit;
            let title = match probe_audio_tags(&app_clone, &path).await {
                Ok(tags) => {
                    probe_tag_value(&tags, "title").unwrap_or_else(|| title_from_filename(&path))
                }
                Err(_) => title_from_filename(&path),
            };
            normkey(&title, "")
        });
    }
    let mut titles = HashSet::new();
    while let Some(res) = set.join_next().await {
        if let Ok(t) = res {
            if !t.is_empty() {
                titles.insert(t);
            }
        }
    }
    titles
}

pub(super) fn build_member_title_map(index: &YtmIndex) -> HashMap<String, (String, String)> {
    let mut map: HashMap<String, (String, String)> = HashMap::new();
    for (rkey, rows) in &index.members {
        let Some(rel) = index.albums.get(rkey) else {
            continue;
        };
        if rel.release_type == "single" {
            continue;
        }
        let rtype = if rel.release_type.is_empty() {
            "album"
        } else {
            rel.release_type.as_str()
        };
        for row in rows {
            let tk = normkey(&row.title, "");
            if tk.is_empty() {
                continue;
            }
            let replace = map
                .get(&tk)
                .map(|(prev_t, _)| prev_t == "ep" && rtype == "album")
                .unwrap_or(true);
            if replace {
                map.insert(tk, (rtype.to_string(), rel.title.clone()));
            }
        }
    }
    map
}

pub(super) fn looks_like_channel_query(raw: &str) -> bool {
    let t = raw.trim();
    t.starts_with('@') || ytm_index::channel_browse_id(t).is_some() || t.contains("youtube.com/")
}
