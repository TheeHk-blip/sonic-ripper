use super::*;

pub(super) const AUDIO_EXTS: &[&str] = &["opus", "flac", "mp3", "m4a", "ogg", "wav", "webm", "mkv"];

pub(super) static TRACK_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*\d+\s*[-–.]\s*").unwrap());

pub(super) static SANITIZE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[\\/:*?"<>|]"#).unwrap());

pub fn sanitize_filename(s: &str) -> String {
    let cleaned = SANITIZE_RE.replace_all(s, "_").trim().to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "_".to_string()
    } else {
        cleaned
    }
}

pub(super) fn is_safe_rel_path(rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    let p = Path::new(rel);
    !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

pub fn is_audio_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            .unwrap_or(false)
}

pub fn is_library_folder(folder: &Path) -> bool {
    let Some(name) = folder.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    folder.is_dir() && !name.eq_ignore_ascii_case("SINGLES") && !name.starts_with('.')
}

pub fn collect_audio_files_shallow(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder) {
        for entry in entries.flatten() {
            let p = entry.path();
            if is_audio_path(&p) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn collect_audio_files_recursive(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    if let Ok(canon) = std::fs::canonicalize(root) {
        visited.insert(canon);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs = Vec::new();
        let mut files = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let is_symlink = entry.file_type().map(|ft| ft.is_symlink()).unwrap_or(false);
            if p.is_dir() {
                if is_symlink || name_str.starts_with('.') {
                    continue;
                }
                if let Ok(canon) = std::fs::canonicalize(&p) {
                    if !visited.insert(canon) {
                        continue;
                    }
                }
                subdirs.push(p);
            } else if is_audio_path(&p) {
                files.push(p);
            }
        }
        subdirs.sort();
        files.sort();
        out.extend(files);
        for s in subdirs.into_iter().rev() {
            stack.push(s);
        }
    }
    out
}

pub fn title_from_filename(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let no_num = TRACK_PREFIX_RE.replace(stem, "");
    let after_dash = no_num
        .split_once(" - ")
        .map(|(_, right)| right)
        .unwrap_or(no_num.as_ref());
    SUFFIX_VARIANT_RE.replace(after_dash, "").trim().to_string()
}

pub fn probe_tag_value(tags: &[(String, String)], key: &str) -> Option<String> {
    tags.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty())
}

pub(super) const MAX_ARTIST_SEARCH_DEPTH: usize = 5;

pub(super) fn find_artist_dir_recursive(
    base_root: &Path,
    artist: &str,
    max_depth: usize,
) -> Option<PathBuf> {
    let want = normkey(artist, "");
    let upper_name = sanitize_filename(artist).to_uppercase();
    let mut visited = HashSet::new();
    if let Ok(canon) = std::fs::canonicalize(base_root) {
        visited.insert(canon);
    }
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((base_root.to_path_buf(), 0usize));

    while let Some((dir, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with('.') {
                continue;
            }
            if normkey(&fname, "") == want || fname == upper_name {
                return Some(path);
            }
            if let Ok(canon) = std::fs::canonicalize(&path) {
                if !visited.insert(canon) {
                    continue;
                }
            }
            children.push(path);
        }
        children.sort();
        for child in children {
            queue.push_back((child, depth + 1));
        }
    }
    None
}

pub async fn resolve_artist_folder(
    app: &HostRef,
    artist: &str,
    explicit_folder: Option<&str>,
    state: &ArtistState,
) -> AppResult<PathBuf> {
    if let Some(explicit) = explicit_folder.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(explicit));
    }
    if let Some(saved_root) = state.root.as_deref().filter(|s| !s.trim().is_empty()) {
        let cand = PathBuf::from(saved_root);
        if cand.is_dir() {
            return Ok(cand);
        }
    }

    let base_root = if let Ok(env_root) = std::env::var("SONIC_MUSIC_ROOT") {
        let trimmed = env_root.trim();
        if !trimmed.is_empty() {
            PathBuf::from(trimmed)
        } else {
            settings::require_download_folder(app).await?
        }
    } else {
        settings::load_settings(app)
            .await?
            .download_folder
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                directories::UserDirs::new().and_then(|u| u.audio_dir().map(PathBuf::from))
            })
            .ok_or_else(|| {
                AppError::Other(
                    "No Download Folder or artist folder is set. Choose one in Settings or pick a folder."
                        .to_string(),
                )
            })?
    };

    // Breadth-first search across nested genre/subgenre directories
    // (e.g. MUSIC/ARTIST, MUSIC/GENRE/ARTIST, MUSIC/GENRE/SUBGENRE/ARTIST).
    let base_clone = base_root.clone();
    let artist_clone = artist.to_string();
    if let Ok(Some(found)) = tokio::task::spawn_blocking(move || {
        find_artist_dir_recursive(&base_clone, &artist_clone, MAX_ARTIST_SEARCH_DEPTH)
    })
    .await
    {
        return Ok(found);
    }

    Ok(base_root.join(sanitize_filename(artist)))
}
