//! Extract studio albums, mixtapes, EPs, and singles from Wikipedia discographies.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{AppError, AppResult};
use crate::logger;
use crate::spotify::decode_html;
use crate::ytm_index::slug;

const WIKI_UA: &str = concat!(
    "sonic-ripper/",
    env!("CARGO_PKG_VERSION"),
    " (local music library use)"
);

static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]+>").unwrap());
static NUM_ENTITY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"&#(x?[0-9A-Fa-f]+);").unwrap());
static CELL_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<t[hd][^>]*>(.*?)</t[hd]>").unwrap());
static TABLE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<table.*?</table>").unwrap());
static ROW_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<tr.*?</tr>").unwrap());
static LI_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?s)<li[^>]*>(.*?)</li>").unwrap());
static DISCO_SUFFIX_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\s+discography\s*$").unwrap());
static AND_WORD_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\s+and\s+").unwrap());
static AMP_SPACE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s*&\s*").unwrap());
static PAREN_ANY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^)]*\)").unwrap());
static BULLET_LINE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*((?:19|20)\d{2})\s*[-–—:]\s*(.+)$").unwrap());
static REF_NUM_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\s*(?:nb\s*)?\d*\s*\]").unwrap());
static REF_ALPHA_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\[\s*[A-Za-z]?\s*\d*\s*\]").unwrap());
static INNER_PAREN_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\([^()]*\)").unwrap());
static AKA_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)\s+(?:aka|reissued)\b").unwrap());
static TABLE_FEAT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\((?:with|feat\.?|featuring)\b[^)]*\)").unwrap());
static SINGLE_FEAT_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\s*\([^)]*\b(?:featuring|feat\.?|with)\b[^)]*\)").unwrap());
static YEAR_ONLY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*((?:19|20)\d{2})\s*$").unwrap());
static YEAR_RANGE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^(?:19|20)\d{2}\s*[-–]\s*(?:(?:19|20)?\d{2,4})$").unwrap());
static YEAR_IN_TEXT_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\b(?:19|20)\d{2}\b").unwrap());
static DASHES_ONLY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[\d—–\-\s]+$").unwrap());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WikiEntry {
    pub year: String,
    pub title: String,
}

fn unescape_html(raw: &str) -> String {
    let basic = decode_html(raw)
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&ndash;", "–")
        .replace("&mdash;", "—")
        .replace("&rsquo;", "’")
        .replace("&lsquo;", "‘")
        .replace("&rdquo;", "”")
        .replace("&ldquo;", "“")
        .replace('\u{00a0}', " ");
    NUM_ENTITY_RE
        .replace_all(&basic, |caps: &regex::Captures| {
            let code = &caps[1];
            let parsed =
                if let Some(hex) = code.strip_prefix('x').or_else(|| code.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    code.parse::<u32>().ok()
                };
            parsed
                .and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default()
        })
        .into_owned()
}

fn cell_text(cell: &str) -> String {
    let stripped = TAG_RE.replace_all(cell, " ");
    unescape_html(&stripped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn row_cells(row: &str) -> Vec<String> {
    CELL_RE
        .captures_iter(row)
        .map(|c| cell_text(&c[1]))
        .collect()
}

fn extract_section<'a>(html: &'a str, start_id: &str, stop_ids: &[&str]) -> &'a str {
    let start_marker = format!(r#"id="{start_id}""#);
    let Some(pos) = html.find(&start_marker) else {
        return "";
    };
    let rest = &html[pos + start_marker.len()..];
    let mut end = rest.len();
    for stop in stop_ids {
        let prefix = format!(r#"id="{stop}"#);
        let mut search_from = 0;
        while let Some(rel) = rest[search_from..end].find(&prefix) {
            let abs = search_from + rel;
            let after = abs + prefix.len();
            if matches!(rest.as_bytes().get(after), Some(b'_') | Some(b'"')) {
                end = end.min(abs);
                break;
            }
            search_from = after;
        }
    }
    &rest[..end]
}

async fn wiki_api(params: &[(&str, &str)]) -> AppResult<Value> {
    let mut url = reqwest::Url::parse("https://en.wikipedia.org/w/api.php")
        .map_err(|e| AppError::Other(e.to_string()))?;
    {
        let mut pairs = url.query_pairs_mut();
        for (k, v) in params {
            pairs.append_pair(k, v);
        }
    }
    let client = crate::http::client();
    let mut last_err = String::from("Wikipedia request failed");
    for attempt in 0..4usize {
        match client
            .get(url.clone())
            .header("User-Agent", WIKI_UA)
            .timeout(Duration::from_secs(30))
            .send()
            .await
        {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if resp.status().is_success() {
                    return resp
                        .json::<Value>()
                        .await
                        .map_err(|e| AppError::Other(format!("Wikipedia JSON parse error: {e}")));
                }
                last_err = format!("Wikipedia HTTP {code}");
                if matches!(code, 429 | 503) && attempt < 3 {
                    tokio::time::sleep(Duration::from_secs(1u64 << attempt)).await;
                    continue;
                }
                return Err(AppError::Other(last_err));
            }
            Err(e) => {
                last_err = format!("Wikipedia error: {e}");
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_secs((attempt + 1) as u64)).await;
                }
            }
        }
    }
    Err(AppError::Other(last_err))
}

fn normalize_artist_title(value: &str) -> String {
    let mut s = value.to_lowercase().trim().to_string();
    s = PAREN_ANY_RE.replace_all(&s, " ").into_owned();
    s = DISCO_SUFFIX_RE.replace(&s, "").into_owned();
    s = AND_WORD_RE.replace_all(&s, " & ").into_owned();
    s = AMP_SPACE_RE.replace_all(&s, " & ").into_owned();
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':'))
        .to_string()
}

fn artist_title_matches(title: &str, artist: &str) -> bool {
    let wanted = normalize_artist_title(artist);
    !wanted.is_empty() && normalize_artist_title(title) == wanted
}

fn page_variants(page: &str) -> Vec<String> {
    let base = DISCO_SUFFIX_RE.replace(page, "").trim().to_string();
    let mut bases = vec![base.clone()];
    if base.contains(" & ") || base.starts_with("& ") {
        bases.push(base.replace(" & ", " and ").replacen("& ", "and ", 1));
    }
    if AND_WORD_RE.is_match(&base) {
        bases.push(AND_WORD_RE.replace_all(&base, " & ").into_owned());
    }
    let mut out = vec![page.to_string()];
    for b in bases {
        let mut chars = b.chars();
        let cap = match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            None => String::new(),
        };
        out.push(format!("{b} discography"));
        out.push(format!("{cap} discography"));
        out.push(cap);
        out.push(b);
    }
    let mut deduped = Vec::new();
    let mut seen = HashSet::new();
    for item in out {
        if !item.is_empty() && seen.insert(item.clone()) {
            deduped.push(item);
        }
    }
    deduped
}

async fn discography_search(page: &str) -> AppResult<Vec<String>> {
    let base = DISCO_SUFFIX_RE.replace(page, "").trim().to_string();
    let query = format!("{base} discography");
    let data = wiki_api(&[
        ("action", "query"),
        ("list", "search"),
        ("srsearch", &query),
        ("srlimit", "6"),
        ("format", "json"),
    ])
    .await?;
    let hits = data
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|h| h.get("title").and_then(Value::as_str))
                .filter(|t| artist_title_matches(t, &base))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(hits)
}

async fn parse_html(candidate: &str) -> Option<String> {
    let data = wiki_api(&[
        ("action", "parse"),
        ("page", candidate),
        ("prop", "text"),
        ("format", "json"),
    ])
    .await
    .ok()?;
    data.get("parse")
        .and_then(|p| p.get("text"))
        .and_then(|t| t.get("*"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

async fn wiki_html(page: &str) -> AppResult<String> {
    let hits = discography_search(page).await.unwrap_or_default();
    let key = DISCO_SUFFIX_RE.replace(page, "").trim().to_lowercase();
    let mut candidates: Vec<String> = hits
        .iter()
        .filter(|h| {
            let low = h.to_lowercase();
            low.contains("discography") && low.contains(&key)
        })
        .cloned()
        .collect();
    candidates.extend(page_variants(page));
    candidates.extend(hits);

    let mut fallback: Option<String> = None;
    let mut seen = HashSet::new();
    for cand in candidates {
        if !seen.insert(cand.clone()) {
            continue;
        }
        let Some(html) = parse_html(&cand).await else {
            continue;
        };
        if html.contains(r#"id="Studio_albums""#) || html.contains(r#"id="Singles""#) {
            return Ok(html);
        }
        if fallback.is_none() {
            fallback = Some(html);
        }
    }
    fallback.ok_or_else(|| AppError::Other(format!("No Wikipedia page found for '{page}'")))
}

fn album_from_line(value: &str) -> Option<WikiEntry> {
    let caps = BULLET_LINE_RE.captures(value)?;
    let year = caps[1].to_string();
    let mut title = REF_NUM_RE.replace_all(&caps[2], "").into_owned();
    loop {
        let next = INNER_PAREN_RE.replace_all(&title, "").into_owned();
        if next == title {
            break;
        }
        title = next;
    }
    if let Some(m) = AKA_RE.find(&title) {
        title.truncate(m.start());
    }
    let clean = title
        .trim_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':' | '\t' | '"' | '\''))
        .to_string();
    if clean.is_empty() || YEAR_ONLY_RE.is_match(&clean) {
        return None;
    }
    Some(WikiEntry { year, title: clean })
}

fn clean_table_title(value: &str) -> String {
    let mut title = REF_NUM_RE.replace_all(value, "").into_owned();
    title = TABLE_FEAT_RE.replace_all(&title, "").into_owned();
    if let Some(m) = AKA_RE.find(&title) {
        title.truncate(m.start());
    }
    title
        .trim_matches(|c: char| matches!(c, ' ' | ',' | ';' | ':' | '\t' | '"' | '\''))
        .to_string()
}

fn table_releases(sec: &str) -> Vec<WikiEntry> {
    let mut rows = Vec::new();
    for tcap in TABLE_RE.captures_iter(sec) {
        for rcap in ROW_RE.captures_iter(&tcap[0]) {
            let cells = row_cells(&rcap[0]);
            if cells.len() < 2 {
                continue;
            }
            let first_low = cells[0].to_lowercase();
            if first_low == "title" || first_low == "album" {
                continue;
            }
            let title = clean_table_title(&cells[0]);
            if title.is_empty() || YEAR_RANGE_RE.is_match(&title) {
                continue;
            }
            if let Some(ym) = YEAR_IN_TEXT_RE.find(&cells[1]) {
                rows.push(WikiEntry {
                    year: ym.as_str().to_string(),
                    title,
                });
            }
        }
    }
    rows
}

fn parse_albums(html: &str) -> Vec<WikiEntry> {
    let studio_sec = extract_section(
        html,
        "Studio_albums",
        &["Posthumous", "Collaborative_albums", "Mixtapes", "EPs"],
    );
    let mixtape_sec = extract_section(
        html,
        "Mixtapes",
        &["Singles", "Music_videos", "Other_appearances", "EPs"],
    );
    let ep_sec = extract_section(
        html,
        "EPs",
        &["Singles", "Music_videos", "Other_appearances"],
    );

    let mut out = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut add = |entry: WikiEntry| {
        if entry.title.is_empty() || entry.year.is_empty() {
            return;
        }
        let key = (entry.year.clone(), entry.title.to_lowercase());
        if seen.insert(key) {
            out.push(entry);
        }
    };

    let studio_rows = table_releases(studio_sec);
    let has_studio_table = !studio_rows.is_empty();
    for row in studio_rows {
        add(row);
    }
    if !has_studio_table {
        for li in LI_RE.captures_iter(studio_sec) {
            if let Some(entry) = album_from_line(&cell_text(&li[1])) {
                add(entry);
            }
        }
    }
    for sec in [mixtape_sec, ep_sec] {
        for row in table_releases(sec) {
            add(row);
        }
    }
    out
}

fn parse_singles(html: &str) -> Vec<WikiEntry> {
    let sec = extract_section(html, "Singles", &["Music_videos", "Other_appearances"]);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut current_year = String::new();

    for tcap in TABLE_RE.captures_iter(sec) {
        for rcap in ROW_RE.captures_iter(&tcap[0]) {
            let cells = row_cells(&rcap[0]);
            if cells.len() < 2 {
                continue;
            }
            let first_low = cells[0].to_lowercase();
            if first_low == "year" || first_low == "title" {
                continue;
            }
            let title_cell = if let Some(ym) = YEAR_ONLY_RE.captures(&cells[0]) {
                current_year = ym[1].to_string();
                cells[1..cells.len().min(3)]
                    .iter()
                    .find(|c| c.starts_with('"'))
                    .map(String::as_str)
                    .unwrap_or("")
            } else {
                cells[..cells.len().min(2)]
                    .iter()
                    .find(|c| c.starts_with('"'))
                    .map(String::as_str)
                    .unwrap_or("")
            };
            let mut title = REF_ALPHA_RE.replace_all(title_cell, "").into_owned();
            title = title.replace(['"', '“', '”'], "");
            title = SINGLE_FEAT_RE.replace_all(&title, "").into_owned();
            title = title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim_matches(|c: char| matches!(c, ' ' | '"' | '\''))
                .to_string();
            if title.is_empty() || DASHES_ONLY_RE.is_match(&title) || title.len() > 120 {
                continue;
            }
            if seen.insert(title.to_lowercase()) {
                out.push(WikiEntry {
                    year: current_year.clone(),
                    title,
                });
            }
        }
    }
    out
}

async fn atomic_write_file(path: &Path, contents: &str) -> AppResult<()> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("cache");
    let tmp = path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), stamp));
    if let Err(e) = tokio::fs::write(&tmp, contents).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::from(e));
    }
    if let Err(e) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(AppError::from(e));
    }
    Ok(())
}

/// Load cached Wikipedia reference lists (`albums.tsv` / `singles.json`) or
/// fetch them from Wikipedia on first use.
pub async fn load_or_fetch_discography(
    artist: &str,
    state_dir: &Path,
) -> AppResult<(Vec<WikiEntry>, Vec<WikiEntry>)> {
    let dir = state_dir.join(slug(artist));
    let albums_path = dir.join("albums.tsv");
    let singles_path = dir.join("singles.json");

    let albums_exists = tokio::fs::try_exists(&albums_path).await.unwrap_or(false);
    let singles_exists = tokio::fs::try_exists(&singles_path).await.unwrap_or(false);
    if albums_exists && singles_exists {
        let albums_raw = tokio::fs::read_to_string(&albums_path)
            .await
            .unwrap_or_default();
        let albums = parse_albums_tsv(&albums_raw);
        let singles_raw = tokio::fs::read_to_string(&singles_path)
            .await
            .unwrap_or_default();
        match serde_json::from_str::<Vec<WikiEntry>>(&singles_raw) {
            Ok(singles) => return Ok((albums, singles)),
            Err(e) => {
                logger::warn(format!(
                    "[Catalog] Corrupt Wikipedia cache at {}: {e}; refreshing",
                    singles_path.display()
                ));
            }
        }
    }

    let page = format!("{artist} discography");
    logger::info(format!("[Catalog] Fetching Wikipedia reference: {page}"));
    let html = wiki_html(&page).await?;
    let albums = parse_albums(&html);
    let singles = parse_singles(&html);

    tokio::fs::create_dir_all(&dir).await?;
    let tsv = albums
        .iter()
        .map(|a| format!("{}\t{}\n", a.year, a.title))
        .collect::<String>();
    atomic_write_file(&albums_path, &tsv).await?;
    let singles_json = serde_json::to_string_pretty(&singles).unwrap_or_else(|_| "[]".into());
    atomic_write_file(&singles_path, &singles_json).await?;

    logger::info(format!(
        "[Catalog] Wikipedia discovered {} release(s), {} single(s)",
        albums.len(),
        singles.len()
    ));
    Ok((albums, singles))
}

fn parse_albums_tsv(raw: &str) -> Vec<WikiEntry> {
    raw.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|line| {
            let parts: Vec<&str> = if line.contains('\t') {
                line.split('\t').collect()
            } else {
                line.split('|').collect()
            };
            if parts.len() >= 2 {
                Some(WikiEntry {
                    year: parts[0].trim().to_string(),
                    title: parts[1].trim().to_string(),
                })
            } else {
                None
            }
        })
        .collect()
}
