use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::fs;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::cancel::DownloadRegistry;
use crate::error::{AppError, AppResult};
use crate::host::HostRef;
use crate::logger;
use crate::network;

use super::subprocess::run_ffmpeg;

const MAX_COVER_BYTES: usize = 10 * 1024 * 1024;
const CROP_COVERS_TO_SQUARE: bool = true;
const COVER_SQUARE_TOLERANCE: f64 = 0.10;

pub(super) async fn download_cover(
    cover_url: &str,
    work_dir: &Path,
    token: &CancellationToken,
) -> AppResult<Option<PathBuf>> {
    if cover_url.is_empty() {
        return Ok(None);
    }
    if token.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    let client = crate::http::client();
    let res = tokio::select! {
        _ = token.cancelled() => return Err(AppError::Cancelled),
        res = client
            .get(cover_url)
            .header(reqwest::header::ACCEPT, "image/*,*/*;q=0.8")
            .timeout(std::time::Duration::from_secs(20))
            .send() => match res {
                Ok(res) => res,
                Err(_) => return Ok(None),
            },
    };
    if !res.status().is_success() {
        return Ok(None);
    }
    if res
        .content_length()
        .is_some_and(|len| len > MAX_COVER_BYTES as u64)
    {
        return Ok(None);
    }
    let header_ext = match res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
    {
        ct if ct.contains("png") => "png",
        ct if ct.contains("webp") => "webp",
        ct if ct.contains("gif") => "gif",
        _ => "jpg",
    };

    let mut res = res;
    let cap = res
        .content_length()
        .map(|len| (len as usize).min(MAX_COVER_BYTES))
        .unwrap_or(0);
    let mut bytes: Vec<u8> = Vec::with_capacity(cap);
    loop {
        let chunk = tokio::select! {
            _ = token.cancelled() => return Err(AppError::Cancelled),
            chunk = res.chunk() => match chunk {
                Ok(Some(chunk)) => chunk,
                Ok(None) => break,
                Err(_) => return Ok(None),
            },
        };
        if bytes.len() + chunk.len() > MAX_COVER_BYTES {
            return Ok(None);
        }
        network::record_and_throttle_http(chunk.len()).await;
        bytes.extend_from_slice(&chunk);
    }

    let ext = sniff_image_ext(&bytes).unwrap_or(header_ext);
    let path = work_dir.join(format!("cover.{ext}"));
    if fs::write(&path, &bytes).await.is_err() {
        return Ok(None);
    }
    Ok(Some(path))
}

pub(super) fn sniff_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else {
        None
    }
}

pub(super) fn image_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |o: usize| {
        b.get(o..o + 4)
            .map(|s| u32::from_be_bytes(s.try_into().unwrap()))
    };
    let le16 = |o: usize| {
        b.get(o..o + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]) as u32)
    };
    let le24 = |o: usize| {
        b.get(o..o + 3)
            .map(|s| s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16)
    };
    match sniff_image_ext(b)? {
        "png" => Some((be32(16)?, be32(20)?)),
        "gif" => Some((le16(6)?, le16(8)?)),
        "webp" => match b.get(12..16)? {
            b"VP8 " => {
                if b.get(23..26)? != [0x9D, 0x01, 0x2A] {
                    return None;
                }
                Some((le16(26)? & 0x3FFF, le16(28)? & 0x3FFF))
            }
            b"VP8L" => {
                if *b.get(20)? != 0x2F {
                    return None;
                }
                let bits = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        },
        "jpg" => {
            let mut i = 2;
            while i + 4 <= b.len() {
                if b[i] != 0xFF {
                    i += 1;
                    continue;
                }
                let marker = b[i + 1];
                match marker {
                    0xFF => i += 1, // fill byte
                    0x01 | 0xD0..=0xD8 => i += 2,
                    0xD9 => return None,
                    _ => {
                        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
                        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                            let h = u16::from_be_bytes([*b.get(i + 5)?, *b.get(i + 6)?]) as u32;
                            let w = u16::from_be_bytes([*b.get(i + 7)?, *b.get(i + 8)?]) as u32;
                            return Some((w, h));
                        }
                        i += 2 + len;
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub(super) async fn prepare_cover(
    app: &HostRef,
    track_id: &str,
    cover: PathBuf,
    work_dir: &Path,
    needs_jpeg_png: bool,
    registry: &DownloadRegistry,
    token: &CancellationToken,
) -> AppResult<Option<PathBuf>> {
    let ext = cover
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    let must_convert = needs_jpeg_png && !matches!(ext.as_str(), "jpg" | "jpeg" | "png");

    let dimensions = match fs::read(&cover).await {
        Ok(bytes) => image_dimensions(&bytes),
        Err(_) => None,
    };
    let non_square = CROP_COVERS_TO_SQUARE
        && dimensions.is_some_and(|(w, h)| {
            h > 0 && ((w as f64 / h as f64) - 1.0).abs() > COVER_SQUARE_TOLERANCE
        });
    let crop = CROP_COVERS_TO_SQUARE && (non_square || must_convert);
    if !must_convert && !non_square {
        return Ok(Some(cover));
    }

    let converted = work_dir.join("cover_embed.jpg");
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        cover.to_string_lossy().into_owned(),
        "-frames:v".into(),
        "1".into(),
    ];
    if crop {
        args.push("-vf".into());
        args.push("crop=w='min(iw,ih)':h='min(iw,ih)'".into());
    }
    args.extend([
        "-q:v".into(),
        "2".into(),
        "-pix_fmt".into(),
        "yuvj420p".into(),
        converted.to_string_lossy().into_owned(),
    ]);
    match run_ffmpeg(app, track_id, None, &args, registry, token).await {
        Ok(()) => {
            if let Some((w, h)) = dimensions.filter(|_| non_square) {
                let side = w.min(h);
                logger::info(format!(
                    "[Cover] Cropped {w}x{h} cover to a centred {side}x{side} square"
                ));
            }
            Ok(Some(converted))
        }
        Err(AppError::Cancelled) => Err(AppError::Cancelled),
        Err(e) => {
            logger::warn(format!(
                "[Cover] Could not prepare {ext} cover ({e}); continuing without cover art"
            ));
            Ok(None)
        }
    }
}

#[derive(Clone)]
pub(super) struct SharedCover {
    pub(super) bytes: Arc<Vec<u8>>,
    pub(super) ext: String,
}

/// Album playlists give every track the same cover URL. Downloading and
/// converting it once per track wastes HTTP requests and ffmpeg work, so the
/// prepared bytes are shared by every track in one batch (or one single).
#[derive(Clone)]
pub(super) enum CoverCacheEntry {
    Ready(Option<SharedCover>),
    Cancelled,
}

pub(super) type CoverCacheMap = HashMap<(String, bool), Arc<OnceCell<CoverCacheEntry>>>;

#[derive(Default)]
pub(super) struct SharedCoverCache {
    cells: Mutex<CoverCacheMap>,
}

impl SharedCoverCache {
    pub(super) fn cell(&self, url: &str, needs_jpeg_png: bool) -> Arc<OnceCell<CoverCacheEntry>> {
        let mut cells = self.cells.lock().unwrap_or_else(|e| e.into_inner());
        cells
            .entry((url.to_string(), needs_jpeg_png))
            .or_default()
            .clone()
    }

    pub(super) fn forget_if_same(
        &self,
        url: &str,
        needs_jpeg_png: bool,
        cell: &Arc<OnceCell<CoverCacheEntry>>,
    ) {
        let key = (url.to_string(), needs_jpeg_png);
        let mut cells = self.cells.lock().unwrap_or_else(|e| e.into_inner());
        if cells.get(&key).is_some_and(|cur| Arc::ptr_eq(cur, cell)) {
            cells.remove(&key);
        }
    }
}

pub(super) async fn shared_cover(
    app: &HostRef,
    url: &str,
    needs_jpeg_png: bool,
    track_id: &str,
    registry: &DownloadRegistry,
    token: &CancellationToken,
    cache: &SharedCoverCache,
) -> Option<SharedCover> {
    if url.is_empty() {
        return None;
    }
    for _attempt in 0..2 {
        if token.is_cancelled() {
            return None;
        }
        let cell = cache.cell(url, needs_jpeg_png);
        let entry = cell
            .get_or_init(|| async {
                let Ok(dir) = tokio::task::spawn_blocking(tempfile::tempdir)
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .ok_or(())
                else {
                    return CoverCacheEntry::Ready(None);
                };
                let raw = match download_cover(url, dir.path(), token).await {
                    Ok(Some(raw)) => raw,
                    Ok(None) => return CoverCacheEntry::Ready(None),
                    Err(AppError::Cancelled) => return CoverCacheEntry::Cancelled,
                    Err(_) => return CoverCacheEntry::Ready(None),
                };
                let path = match prepare_cover(
                    app,
                    track_id,
                    raw,
                    dir.path(),
                    needs_jpeg_png,
                    registry,
                    token,
                )
                .await
                {
                    Ok(Some(p)) => p,
                    Ok(None) => return CoverCacheEntry::Ready(None),
                    Err(AppError::Cancelled) => return CoverCacheEntry::Cancelled,
                    Err(_) => return CoverCacheEntry::Ready(None),
                };
                let Ok(bytes) = fs::read(&path).await else {
                    return CoverCacheEntry::Ready(None);
                };
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("jpg")
                    .to_string();
                CoverCacheEntry::Ready(Some(SharedCover {
                    bytes: Arc::new(bytes),
                    ext,
                }))
            })
            .await
            .clone();
        match entry {
            CoverCacheEntry::Ready(cover) => return cover,
            CoverCacheEntry::Cancelled => {
                // A cancelled initializer must not poison the URL for later tracks.
                cache.forget_if_same(url, needs_jpeg_png, &cell);
            }
        }
    }
    None
}

pub(super) fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 0x3F) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub(super) fn mime_type_for_cover(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "image/jpeg",
    }
}

pub(super) fn build_opus_picture_metadata(image_bytes: &[u8], mime_type: &str) -> String {
    let mut block = Vec::with_capacity(32 + mime_type.len() + image_bytes.len());
    block.extend_from_slice(&3u32.to_be_bytes());
    block.extend_from_slice(&(mime_type.len() as u32).to_be_bytes());
    block.extend_from_slice(mime_type.as_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&0u32.to_be_bytes());
    block.extend_from_slice(&(image_bytes.len() as u32).to_be_bytes());
    block.extend_from_slice(image_bytes);
    base64_encode(&block)
}
