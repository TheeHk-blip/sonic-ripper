use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::host::{emit, HostRef};

pub const MIN_SPEED_LIMIT_KBPS: u64 = 16;
pub const MAX_SPEED_LIMIT_KBPS: u64 = 1_000_000;
const STALE_TRANSFER_AGE: Duration = Duration::from_secs(3);
const HTTP_WINDOW: Duration = Duration::from_secs(2);
const MONITOR_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkStatus {
    pub bytes_per_sec: u64,
    pub active_downloads: usize,
    pub limit_kbps: Option<u64>,
}

#[derive(Debug, Clone)]
struct ActiveTransfer {
    bytes_per_sec: u64,
    updated_at: Instant,
}

#[derive(Default)]
struct NetworkTracker {
    ytdlp_transfers: HashMap<String, ActiveTransfer>,
    http_samples: VecDeque<(Instant, u64)>,
}

impl NetworkTracker {
    fn prune(&mut self, now: Instant) {
        self.ytdlp_transfers
            .retain(|_, t| now.duration_since(t.updated_at) <= STALE_TRANSFER_AGE);
        while let Some((ts, _)) = self.http_samples.front() {
            if now.duration_since(*ts) > HTTP_WINDOW {
                self.http_samples.pop_front();
            } else {
                break;
            }
        }
    }

    fn snapshot(&mut self, now: Instant, limit_kbps: Option<u64>) -> NetworkStatus {
        self.prune(now);
        let ytdlp_bps: u64 = self
            .ytdlp_transfers
            .values()
            .fold(0u64, |acc, t| acc.saturating_add(t.bytes_per_sec));

        let http_bytes: u64 = self
            .http_samples
            .iter()
            .fold(0u64, |acc, (_, b)| acc.saturating_add(*b));
        let http_bps = (http_bytes as f64 / HTTP_WINDOW.as_secs_f64()).round() as u64;

        NetworkStatus {
            bytes_per_sec: ytdlp_bps.saturating_add(http_bps),
            active_downloads: self.ytdlp_transfers.len(),
            limit_kbps,
        }
    }
}

struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
    epoch: u64,
}

impl TokenBucket {
    fn new() -> Self {
        Self {
            tokens: 0.0,
            last_refill: Instant::now(),
            epoch: 0,
        }
    }
}

static SPEED_LIMIT_KBPS: AtomicU64 = AtomicU64::new(0);
static SPEED_LIMIT_EPOCH: AtomicU64 = AtomicU64::new(0);
static TRANSFER_SEQ: AtomicU64 = AtomicU64::new(1);
static TRACKER: Lazy<Mutex<NetworkTracker>> = Lazy::new(|| Mutex::new(NetworkTracker::default()));
static HTTP_BUCKET: Lazy<tokio::sync::Mutex<TokenBucket>> =
    Lazy::new(|| tokio::sync::Mutex::new(TokenBucket::new()));
static MONITOR_NOTIFY: Lazy<tokio::sync::Notify> = Lazy::new(tokio::sync::Notify::new);

fn wake_monitor() {
    MONITOR_NOTIFY.notify_one();
}

pub fn next_transfer_key(track_id: &str) -> String {
    let seq = TRANSFER_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{track_id}:{seq}")
}

/// Normalizes a speed limit in KB/s (`None` or `0` => unlimited, otherwise clamped).
pub fn normalize_speed_limit_kbps(limit_kbps: Option<u64>) -> Option<u64> {
    match limit_kbps {
        None | Some(0) => None,
        Some(v) => Some(v.clamp(MIN_SPEED_LIMIT_KBPS, MAX_SPEED_LIMIT_KBPS)),
    }
}

pub fn speed_limit_kbps() -> Option<u64> {
    let raw = SPEED_LIMIT_KBPS.load(Ordering::Relaxed);
    if raw == 0 {
        None
    } else {
        Some(raw)
    }
}

pub fn set_speed_limit_kbps(limit_kbps: Option<u64>) -> Option<u64> {
    let normalized = normalize_speed_limit_kbps(limit_kbps);
    let next = normalized.unwrap_or(0);
    let prev = SPEED_LIMIT_KBPS.swap(next, Ordering::Relaxed);
    if prev != next {
        SPEED_LIMIT_EPOCH.fetch_add(1, Ordering::Relaxed);
    }
    wake_monitor();
    normalized
}

/// Computes the per-process `--limit-rate` value passed to `yt-dlp`.
pub fn format_yt_dlp_limit_rate(limit_kbps: u64, worker_share: usize) -> String {
    let per_worker = (limit_kbps / worker_share.max(1) as u64).max(MIN_SPEED_LIMIT_KBPS);
    format!("{per_worker}K")
}

/// RAII guard that registers an active `yt-dlp` transfer and removes it when dropped.
pub struct YtdlpTransferGuard {
    key: String,
}

impl YtdlpTransferGuard {
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl Drop for YtdlpTransferGuard {
    fn drop(&mut self) {
        let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
        tracker.ytdlp_transfers.remove(&self.key);
    }
}

pub fn register_ytdlp_transfer(track_id: &str) -> YtdlpTransferGuard {
    let key = next_transfer_key(track_id);
    {
        let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
        tracker.ytdlp_transfers.insert(
            key.clone(),
            ActiveTransfer {
                bytes_per_sec: 0,
                updated_at: Instant::now(),
            },
        );
    }
    wake_monitor();
    YtdlpTransferGuard { key }
}

pub fn active_ytdlp_count() -> usize {
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    tracker.prune(Instant::now());
    tracker.ytdlp_transfers.len()
}

pub fn report_ytdlp_speed(key: &str, bytes_per_sec: u64) {
    {
        let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
        tracker.ytdlp_transfers.insert(
            key.to_string(),
            ActiveTransfer {
                bytes_per_sec,
                updated_at: Instant::now(),
            },
        );
    }
    wake_monitor();
}

pub fn clear_ytdlp_speed(key: &str) {
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = tracker.ytdlp_transfers.get_mut(key) {
        entry.bytes_per_sec = 0;
        entry.updated_at = Instant::now();
    }
}

/// Records downloaded HTTP bytes for speed reporting and applies the speed cap if active.
pub async fn record_and_throttle_http(bytes: usize) {
    if bytes == 0 {
        return;
    }

    if let Some(limit_kbps) = speed_limit_kbps() {
        let rate_bps = (limit_kbps as f64) * 1024.0;
        let wait_duration = {
            let mut bucket = HTTP_BUCKET.lock().await;
            let now = Instant::now();
            let epoch = SPEED_LIMIT_EPOCH.load(Ordering::Relaxed);
            if bucket.epoch != epoch {
                bucket.tokens = 0.0;
                bucket.last_refill = now;
                bucket.epoch = epoch;
            }
            let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
            bucket.last_refill = now;
            // Allow at most 1 second of burst capacity and cap negative debt at 5s.
            bucket.tokens = (bucket.tokens + elapsed * rate_bps).min(rate_bps);
            bucket.tokens = (bucket.tokens - bytes as f64).max(-5.0 * rate_bps);
            if bucket.tokens < 0.0 {
                Some(Duration::from_secs_f64((-bucket.tokens) / rate_bps))
            } else {
                None
            }
        };

        if let Some(wait) = wait_duration {
            tokio::time::sleep(wait.min(Duration::from_secs(5))).await;
        }
    }

    {
        let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if let Some((last_ts, last_bytes)) = tracker.http_samples.back_mut() {
            if now.duration_since(*last_ts) < Duration::from_millis(50) {
                *last_bytes = last_bytes.saturating_add(bytes as u64);
                drop(tracker);
                wake_monitor();
                return;
            }
        }
        if tracker.http_samples.len() > 256 {
            tracker.prune(now);
        }
        tracker.http_samples.push_back((now, bytes as u64));
    }
    wake_monitor();
}

pub fn current_network_status() -> NetworkStatus {
    let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
    tracker.snapshot(Instant::now(), speed_limit_kbps())
}

pub fn emit_network_status(app: &HostRef) {
    emit(app, "network-status", current_network_status());
}

/// Starts the background monitor that emits `"network-status"` whenever speed,
/// active download count, or limit changes. Sleeps indefinitely when idle so
/// it consumes no CPU between downloads.
pub fn start_monitor(app: HostRef) {
    tokio::spawn(async move {
        let mut last: Option<NetworkStatus> = None;
        let mut ticker = tokio::time::interval(MONITOR_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let (current, has_pending_samples) = {
                let mut tracker = TRACKER.lock().unwrap_or_else(|e| e.into_inner());
                let snap = tracker.snapshot(Instant::now(), speed_limit_kbps());
                let pending =
                    !tracker.ytdlp_transfers.is_empty() || !tracker.http_samples.is_empty();
                (snap, pending)
            };
            if last.as_ref() != Some(&current) {
                emit(&app, "network-status", current.clone());
                last = Some(current);
            }
            if has_pending_samples {
                ticker.tick().await;
            } else {
                MONITOR_NOTIFY.notified().await;
                ticker.reset();
            }
        }
    });
}

/// Parses download speed in bytes/sec from a `yt-dlp --newline` stdout line.
///
/// Examples:
/// - `[download]  45.2% of   10.45MiB at    2.50MiB/s ETA 00:03` -> `Some(2_621_440)`
/// - `[download]  12.3% of ~  10.45MiB at  512.00KiB/s ETA 00:07 (frag 1/5)` -> `Some(524_288)`
/// - `[download] 100% of   10.45MiB in 00:00:08 at 1.31MiB/s` -> `Some(1_373_635)`
/// - `[download]  10.0% of   5.00MiB at    Unknown B/s ETA Unknown` -> `None`
pub fn parse_yt_dlp_speed_bps(line: &str) -> Option<u64> {
    let trimmed = line.trim();
    if !trimmed.starts_with("[download]") {
        return None;
    }

    let mut tokens = trimmed.split_whitespace();
    while let Some(tok) = tokens.next() {
        if tok == "at" {
            let candidate = tokens.next()?;
            if let Some(bps) = parse_rate_token(candidate) {
                return Some(bps);
            }
            // Handle rare cases with space between number and unit, e.g. `100 B/s`
            if let (Ok(num), Some(unit)) = (candidate.parse::<f64>(), tokens.next()) {
                if let Some(mult) = rate_unit_multiplier(unit) {
                    if num.is_finite() && num >= 0.0 {
                        return Some((num * mult).round() as u64);
                    }
                }
            }
        }
    }
    None
}

fn parse_rate_token(token: &str) -> Option<u64> {
    let token = token.trim().trim_end_matches(',');
    let split_pos = token
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .filter(|&pos| pos > 0)?;
    let (num_str, unit_str) = token.split_at(split_pos);
    let num: f64 = num_str.parse().ok()?;
    if !num.is_finite() || num < 0.0 {
        return None;
    }
    let mult = rate_unit_multiplier(unit_str)?;
    Some((num * mult).round() as u64)
}

fn rate_unit_multiplier(unit: &str) -> Option<f64> {
    match unit {
        "B/s" | "b/s" => Some(1.0),
        "KiB/s" | "kib/s" => Some(1024.0),
        "MiB/s" | "mib/s" => Some(1024.0 * 1024.0),
        "GiB/s" | "gib/s" => Some(1024.0 * 1024.0 * 1024.0),
        "KB/s" | "kb/s" | "kB/s" => Some(1000.0),
        "MB/s" | "mb/s" => Some(1000.0 * 1000.0),
        "GB/s" | "gb/s" => Some(1000.0 * 1000.0 * 1000.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ytdlp_speed_lines() {
        assert_eq!(
            parse_yt_dlp_speed_bps("[download]  45.2% of   10.45MiB at    2.50MiB/s ETA 00:03"),
            Some((2.50 * 1024.0 * 1024.0) as u64)
        );
        assert_eq!(
            parse_yt_dlp_speed_bps(
                "[download]  12.3% of ~  10.45MiB at  512.00KiB/s ETA 00:07 (frag 1/5)"
            ),
            Some(512 * 1024)
        );
        assert_eq!(
            parse_yt_dlp_speed_bps("[download] 100% of   10.45MiB in 00:00:08 at 1.50MB/s"),
            Some(1_500_000)
        );
        assert_eq!(
            parse_yt_dlp_speed_bps("[download]  10.0% of   5.00MiB at    Unknown B/s ETA Unknown"),
            None
        );
        assert_eq!(
            parse_yt_dlp_speed_bps("[youtube] abc123: Downloading webpage"),
            None
        );
    }

    #[test]
    fn normalizes_and_formats_speed_limits() {
        assert_eq!(normalize_speed_limit_kbps(None), None);
        assert_eq!(normalize_speed_limit_kbps(Some(0)), None);
        assert_eq!(
            normalize_speed_limit_kbps(Some(4)),
            Some(MIN_SPEED_LIMIT_KBPS)
        );
        assert_eq!(normalize_speed_limit_kbps(Some(2048)), Some(2048));
        assert_eq!(
            normalize_speed_limit_kbps(Some(9_999_999)),
            Some(MAX_SPEED_LIMIT_KBPS)
        );

        assert_eq!(format_yt_dlp_limit_rate(2048, 1), "2048K");
        assert_eq!(format_yt_dlp_limit_rate(2048, 4), "512K");
        assert_eq!(format_yt_dlp_limit_rate(32, 6), "16K");
    }

    #[test]
    fn transfer_guard_cleans_up_on_drop() {
        let g1 = register_ytdlp_transfer("t1");
        let g2 = register_ytdlp_transfer("t2");
        report_ytdlp_speed(g1.key(), 100_000);
        report_ytdlp_speed(g2.key(), 250_000);

        let snap = current_network_status();
        assert!(snap.bytes_per_sec >= 350_000);
        assert!(snap.active_downloads >= 2);

        drop(g1);
        let snap_after = current_network_status();
        assert!(snap_after.active_downloads < snap.active_downloads);
        drop(g2);
    }
}
