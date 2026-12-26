use super::*;

pub(super) struct VideoLookupIndex {
    pub(super) by_exact: HashMap<String, (String, String, String)>,
    pub(super) by_norm_ver: HashMap<(String, Vec<String>), (String, String, String)>,
}

impl VideoLookupIndex {
    pub(super) fn build(index: Option<&YtmIndex>, artist_name: &str) -> Option<Self> {
        let idx = index?;
        let mut by_exact = HashMap::with_capacity(idx.videos.len());
        let mut by_norm_ver = HashMap::with_capacity(idx.videos.len());
        for (vid, vrec) in &idx.videos {
            let entry = (vid.clone(), vrec.artist.clone(), vrec.title.clone());
            let ek = exact_title_key(&vrec.title);
            if !ek.is_empty() {
                by_exact.entry(ek).or_insert_with(|| entry.clone());
            }
            let nk = normkey(&vrec.title, artist_name);
            if !nk.is_empty() {
                let ver = version_signature(&vrec.title);
                by_norm_ver.entry((nk, ver)).or_insert(entry);
            }
        }
        Some(Self {
            by_exact,
            by_norm_ver,
        })
    }
}

pub(super) fn lookup_video_id(
    path: &Path,
    artist_dir: &Path,
    tags: &[(String, String)],
    state: &ArtistState,
    index: Option<&YtmIndex>,
    video_lookup: Option<&VideoLookupIndex>,
    artist_name: &str,
) -> (Option<String>, String, String) {
    let title = probe_tag_value(tags, "title").unwrap_or_else(|| title_from_filename(path));
    let exact_key = exact_title_key(&title);
    let want_ver = version_signature(&title);
    let tkeys = title_match_keys(&title, artist_name);
    let rkey = release_key_for_file(path, artist_dir, tags, state, index, artist_name);

    if let (Some(rk), Some(idx)) = (rkey, index) {
        if let Some(members) = idx.members.get(&rk) {
            for row in members {
                if exact_title_key(&row.title) == exact_key {
                    return (row.video_id.clone(), row.artist.clone(), row.title.clone());
                }
            }
            for tkey in &tkeys {
                for row in members {
                    if normkey(&row.title, artist_name) == *tkey
                        && version_signature(&row.title) == want_ver
                    {
                        return (row.video_id.clone(), row.artist.clone(), row.title.clone());
                    }
                }
            }
        }
    }

    if let (Some(idx), Some(vlookup)) = (index, video_lookup) {
        if let Some((vid, art, ttl)) = vlookup.by_exact.get(&exact_key) {
            return (Some(vid.clone()), art.clone(), ttl.clone());
        }
        for tkey in &tkeys {
            if let Some((vid, art, ttl)) =
                vlookup.by_norm_ver.get(&(tkey.clone(), want_ver.clone()))
            {
                return (Some(vid.clone()), art.clone(), ttl.clone());
            }
        }
        for tkey in &tkeys {
            if let Some(hit) = idx.tracks.get(tkey) {
                if version_signature(&hit.title) == want_ver {
                    let vrec = idx.videos.get(&hit.video_id);
                    let artist_val = vrec
                        .map(|v| v.artist.clone())
                        .filter(|a| !a.is_empty())
                        .unwrap_or_else(|| hit.artist.clone());
                    let title_val = vrec
                        .map(|v| v.title.clone())
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| hit.title.clone());
                    return (Some(hit.video_id.clone()), artist_val, title_val);
                }
            }
        }
    }

    for tkey in &tkeys {
        for (stitle, rec) in &state.singles {
            if normkey(stitle, artist_name) == *tkey && version_signature(stitle) == want_ver {
                let vid = rec
                    .meta
                    .as_ref()
                    .and_then(|m| m.video_id.clone())
                    .or_else(|| {
                        VIDEO_ID_RE
                            .captures(&rec.url)
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_string())
                    });
                if let Some(vid_str) = vid {
                    let vrec = index.and_then(|idx| idx.videos.get(&vid_str));
                    return (
                        Some(vid_str),
                        vrec.map(|v| v.artist.clone()).unwrap_or_default(),
                        vrec.map(|v| v.title.clone())
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| stitle.clone()),
                    );
                }
            }
        }
    }

    (None, String::new(), String::new())
}

pub(super) fn info_cache_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(primary) = info_cache_dir() {
        dirs.push(primary);
    }
    if let Some(base) = directories::BaseDirs::new() {
        let xdg = base.cache_dir();
        dirs.push(xdg.join("sonicripper").join("yt-info"));
        dirs.push(xdg.join("Sonic Ripper").join("yt-info"));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for d in dirs {
        if d.is_dir() && seen.insert(d.clone()) {
            out.push(d);
        }
    }
    out
}

pub(super) fn build_vid_cache_map(cache_dirs: &[PathBuf]) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for d in cache_dirs {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for ent in entries.flatten() {
            let name = ent.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.ends_with(".json") {
                continue;
            }
            if let Some((vid, _)) = name_str.rsplit_once('-') {
                if !vid.is_empty() {
                    map.entry(vid.to_string()).or_insert_with(|| ent.path());
                }
            }
        }
    }
    map
}

pub(super) fn load_yt_info_from_map(
    vid: &str,
    vid_map: &HashMap<String, PathBuf>,
) -> Option<YtDlpFullEntry> {
    let path = vid_map.get(vid)?;
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<YtDlpFullEntry>(&raw).ok()
}

pub(super) fn words_contain_sequence(hay: &str, needle: &str) -> bool {
    let h_words: Vec<&str> = hay.split_whitespace().collect();
    let n_words: Vec<&str> = needle.split_whitespace().collect();
    if n_words.is_empty() || h_words.len() < n_words.len() {
        return false;
    }
    h_words
        .windows(n_words.len())
        .any(|w| w == n_words.as_slice())
}

pub(super) fn build_yt_info_title_index(
    cache_dirs: &[PathBuf],
    artist_name: &str,
) -> HashMap<String, YtDlpFullEntry> {
    let mut by_key = HashMap::new();
    let artist_key = normkey(artist_name, "");
    for d in cache_dirs {
        let Ok(entries) = std::fs::read_dir(d) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&p) else {
                continue;
            };
            let Ok(info) = serde_json::from_str::<YtDlpFullEntry>(&raw) else {
                continue;
            };
            let title = info
                .track
                .as_deref()
                .or(info.title.as_deref())
                .unwrap_or("");
            let tkey = normkey(title, "");
            if tkey.is_empty() {
                continue;
            }
            if !artist_key.is_empty() {
                let mut matched = false;
                if let Some(ch) = info.channel.as_deref() {
                    if words_contain_sequence(&normkey(ch, ""), &artist_key) {
                        matched = true;
                    }
                }
                if !matched {
                    if let Some(up) = info.uploader.as_deref() {
                        if words_contain_sequence(&normkey(up, ""), &artist_key) {
                            matched = true;
                        }
                    }
                }
                if !matched {
                    if let Some(artists) = info.artists.as_ref() {
                        matched = artists.iter().any(|a| normkey(a, "") == artist_key);
                    }
                }
                if !matched {
                    continue;
                }
            }
            by_key.entry(tkey).or_insert(info);
        }
    }
    by_key
}

pub(super) async fn load_state_and_index(
    artist_dir: &Path,
    state_dir: &Path,
    artist_name: &str,
) -> (ArtistState, Option<YtmIndex>, Option<PathBuf>) {
    let artist_dir_c = artist_dir.to_path_buf();
    let resolved = tokio::task::spawn_blocking(move || {
        std::fs::canonicalize(&artist_dir_c).unwrap_or(artist_dir_c)
    })
    .await
    .unwrap_or_else(|_| artist_dir.to_path_buf());
    let mut candidates = Vec::new();
    if !artist_name.trim().is_empty() {
        candidates.push(slug(artist_name));
    }
    if let Some(folder_name) = artist_dir.file_name().and_then(|n| n.to_str()) {
        let dir_slug = slug(folder_name);
        if !dir_slug.is_empty() && !candidates.contains(&dir_slug) {
            candidates.push(dir_slug);
        }
    }

    let mut state = ArtistState::default();
    let mut has_state = false;
    let mut index: Option<YtmIndex> = None;
    let mut index_path: Option<PathBuf> = None;

    for s in candidates {
        let sp = state_dir.join(format!("{s}.json"));
        let ip = state_dir.join(format!("{s}-ytm-index.json"));
        if sp.is_file() && !has_state {
            state = load_artist_state(&sp).await;
            has_state =
                !state.albums.is_empty() || !state.singles.is_empty() || state.root.is_some();
        }
        if ip.is_file() && index.is_none() {
            if let Some(idx) = read_cached_index(&ip).await {
                index = Some(idx);
                index_path = Some(ip);
            }
        }
    }

    if !has_state && state_dir.is_dir() {
        let state_dir_c = state_dir.to_path_buf();
        let resolved_c = resolved.clone();
        let discovered = tokio::task::spawn_blocking(move || -> Option<(ArtistState, PathBuf)> {
            let entries = std::fs::read_dir(&state_dir_c).ok()?;
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().and_then(|e| e.to_str()) == Some("json")
                        && !p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.ends_with("-ytm-index.json"))
                            .unwrap_or(false)
                })
                .collect();
            paths.sort();
            for p in paths {
                let raw = std::fs::read_to_string(&p).ok()?;
                let cand: ArtistState = match serde_json::from_str(&raw) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(ref r) = cand.root {
                    let cand_root = std::fs::canonicalize(r).unwrap_or_else(|_| PathBuf::from(r));
                    if cand_root == resolved_c {
                        return Some((cand, p));
                    }
                }
            }
            None
        })
        .await
        .ok()
        .flatten();

        if let Some((cand, p)) = discovered {
            state = cand;
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let ip = p.with_file_name(format!("{stem}-ytm-index.json"));
                if ip.is_file() && index.is_none() {
                    if let Some(idx) = read_cached_index(&ip).await {
                        index = Some(idx);
                        index_path = Some(ip);
                    }
                }
            }
        }
    }

    (state, index, index_path)
}
