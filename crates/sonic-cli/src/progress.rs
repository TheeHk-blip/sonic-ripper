//! pacman-style progress: one bar per in-flight track, a pinned Total row
//! at the bottom, and log lines printed above the block.

use std::collections::{HashMap, HashSet};
use std::io::IsTerminal;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use serde_json::Value;
use sonic_core::Track;

const DEFAULT_LABEL_WIDTH: usize = 34;
const MIN_LABEL_WIDTH: usize = 12;
const STATUS_WIDTH: usize = 13;
const BAR_WIDTH: usize = 20;
const TOTAL_MSG_MIN_RESERVE: usize = 18;
// Fixed columns on total/catalog/analyze rows excluding label width and trailing msg:
// ` ` + STATUS_WIDTH + ` ` + `[` + BAR_WIDTH + `]` + ` ` + `100%` + ` `
const TOTAL_CHROME_NO_MSG: usize = 1 + STATUS_WIDTH + 1 + 1 + BAR_WIDTH + 1 + 1 + 4 + 1;

#[derive(Default)]
struct Inner {
    total: Option<ProgressBar>,
    speed_bar: Option<ProgressBar>,
    analyze: Option<ProgressBar>,
    bars: HashMap<String, ProgressBar>,
    /// Full (untruncated) display labels keyed by track ID.
    labels: HashMap<String, String>,
    /// Last known percent (0-100) of each in-flight track.
    percents: HashMap<String, u64>,
    finished_ids: HashSet<String>,
    finished: u64,
    track_count: u64,
    streaming: bool,
    speed_bps: u64,
    limit_kbps: Option<u64>,
    label_width: usize,
    max_label_width: usize,
    total_msg_len: usize,
    catalog_status: Option<String>,
    album_bar: Option<ProgressBar>,
    album_kind: String,
    album_title: String,
    album_done: u64,
    album_total: u64,
    catalog_bar: Option<ProgressBar>,
    catalog_done: u64,
    catalog_total: u64,
    finished_all: bool,
}

pub struct Progress {
    mp: MultiProgress,
    tty: bool,
    verbose: bool,
    started_at: Instant,
    inner: Arc<Mutex<Inner>>,
}

fn format_speed(bytes_per_sec: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let bps = bytes_per_sec as f64;
    if bps >= GB {
        format!("{:.2} GB/s", bps / GB)
    } else if bps >= MB {
        format!("{:.1} MB/s", bps / MB)
    } else if bps >= KB {
        format!("{:.0} KB/s", bps / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

fn format_elapsed(d: Duration) -> String {
    let total_secs = d.as_secs();
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

fn parse_album_track_progress(msg: &str) -> Option<(u64, u64)> {
    let (_, rest) = msg.rsplit_once(": ")?;
    let ratio = rest.split_whitespace().next()?;
    let (done, total) = ratio.split_once('/')?;
    Some((done.parse().ok()?, total.parse().ok()?))
}

fn term_cols() -> Option<usize> {
    let (_, cols) = console::Term::stderr().size();
    (cols > 0).then_some(cols as usize)
}

fn max_label_width(term_cols: Option<usize>, msg_len: usize) -> usize {
    let Some(cols) = term_cols else {
        return DEFAULT_LABEL_WIDTH;
    };
    let usable = cols.saturating_sub(1);
    let reserve = msg_len.max(TOTAL_MSG_MIN_RESERVE);
    usable
        .saturating_sub(TOTAL_CHROME_NO_MSG + reserve)
        .max(MIN_LABEL_WIDTH)
}

fn effective_label_width(desired: usize, term_cols: Option<usize>, msg_len: usize) -> usize {
    let max_w = max_label_width(term_cols, msg_len);
    desired.max(DEFAULT_LABEL_WIDTH).min(max_w)
}

fn fit_line(line: &str, term_cols: Option<usize>) -> String {
    match term_cols {
        Some(cols) if cols > 1 => truncate(line, cols - 1),
        _ => line.to_string(),
    }
}

fn format_aligned_prefix(label: &str, status: &str, label_width: usize) -> String {
    format!(
        "{:<label_width$} {:<STATUS_WIDTH$}",
        truncate(label, label_width),
        status
    )
}

fn format_album_bar_prefix(kind: &str, title: &str, label_width: usize) -> String {
    let tag = if kind == "ep" { "EP" } else { "Album" };
    truncate(&format!("{tag}: {title}"), label_width)
}

fn format_album_bar_status(done: u64, total: u64) -> String {
    if total == 0 {
        return "preparing".to_string();
    }
    let with_unit = format!("{done}/{total} tracks");
    if with_unit.chars().count() <= STATUS_WIDTH {
        with_unit
    } else {
        format!("{done}/{total}")
    }
}

fn speed_style(label_width: usize) -> ProgressStyle {
    let tpl = format!("{{prefix:<{label_width}}} {{msg}}");
    ProgressStyle::with_template(&tpl).expect("dynamic template is valid")
}

pub(crate) fn truncate(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if s.chars().count() <= width {
        return s.to_string();
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(width - 1).collect();
    out.push('…');
    out
}

fn row_style(label_width: usize) -> ProgressStyle {
    let tpl = format!("{{prefix:<{label_width}}} {{msg:<{STATUS_WIDTH}}} [{{bar:{BAR_WIDTH}}}] {{percent:>3}}%");
    ProgressStyle::with_template(&tpl)
        .expect("dynamic template is valid")
        .progress_chars("##-")
}

fn total_style(label_width: usize) -> ProgressStyle {
    let prefix_w = label_width + 1 + STATUS_WIDTH;
    let tpl = format!("{{prefix:<{prefix_w}}} [{{bar:{BAR_WIDTH}}}] {{percent:>3}}% {{msg}}");
    ProgressStyle::with_template(&tpl)
        .expect("dynamic template is valid")
        .progress_chars("##-")
}

fn analyze_style(label_width: usize) -> ProgressStyle {
    total_style(label_width)
}

fn fit_bar_msg(msg: &str, label_width: usize, term_cols: Option<usize>) -> String {
    let Some(cols) = term_cols else {
        return msg.to_string();
    };
    let usable = cols.saturating_sub(1);
    let avail = usable.saturating_sub(label_width + TOTAL_CHROME_NO_MSG);
    if avail == 0 {
        String::new()
    } else {
        truncate(msg, avail)
    }
}

impl Progress {
    pub fn new(verbose: bool) -> Self {
        let tty = std::io::stderr().is_terminal();
        let started_at = Instant::now();
        let mp = if tty {
            MultiProgress::new()
        } else {
            MultiProgress::with_draw_target(ProgressDrawTarget::hidden())
        };
        let inner = Arc::new(Mutex::new(Inner::default()));
        if tty {
            let weak = Arc::downgrade(&inner);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                let elapsed = format_elapsed(started_at.elapsed());
                let cols = term_cols();
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.finished_all {
                    break;
                }
                Self::sync_layout(&mut g, cols);
                if let Some(a) = &g.analyze {
                    a.set_message(fit_bar_msg(&elapsed, g.label_width, cols));
                }
                Self::refresh_total_with_elapsed(&g, &elapsed, cols);
                Self::refresh_catalog_bar_with_elapsed(&g, &elapsed, cols);
                Self::update_speed_bar_text(&g, &elapsed, cols);
            });
        }
        Self {
            mp,
            tty,
            verbose,
            started_at,
            inner,
        }
    }

    fn sync_layout(g: &mut Inner, cols: Option<usize>) -> bool {
        let new_w = effective_label_width(g.max_label_width, cols, g.total_msg_len);
        if new_w == g.label_width && g.label_width > 0 {
            return false;
        }
        g.label_width = new_w;
        let rs = row_style(new_w);
        let ts = total_style(new_w);
        let as_ = analyze_style(new_w);
        let ss = speed_style(new_w);
        for (id, bar) in &g.bars {
            bar.set_style(rs.clone());
            let raw = g.labels.get(id).map(String::as_str).unwrap_or(id.as_str());
            bar.set_prefix(truncate(raw, new_w));
        }
        if let Some(ab) = &g.album_bar {
            ab.set_style(rs);
            ab.set_prefix(format_album_bar_prefix(&g.album_kind, &g.album_title, new_w));
        }
        if let Some(t) = &g.total {
            t.set_style(ts.clone());
        }
        if let Some(cb) = &g.catalog_bar {
            cb.set_style(ts);
        }
        if let Some(a) = &g.analyze {
            a.set_style(as_);
        }
        if let Some(sb) = &g.speed_bar {
            sb.set_style(ss);
        }
        true
    }

    fn current_label_width(g: &Inner, cols: Option<usize>) -> usize {
        if g.label_width > 0 {
            g.label_width
        } else {
            effective_label_width(g.max_label_width, cols, g.total_msg_len)
        }
    }

    fn has_active_bars(g: &Inner) -> bool {
        g.total.is_some()
            || g.catalog_bar.is_some()
            || g.album_bar.is_some()
            || g.speed_bar.is_some()
            || g.analyze.is_some()
            || !g.bars.is_empty()
    }

    fn elapsed_str(&self) -> String {
        format_elapsed(self.started_at.elapsed())
    }

    /// Print a line above the bars (or plainly to stderr when no bars are active / piped).
    fn log(&self, line: String) {
        let line = if self.tty && !self.verbose {
            fit_line(&line, term_cols())
        } else {
            line
        };
        let has_bars = self.tty && {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            Self::has_active_bars(&g)
        };
        if has_bars {
            let _ = self.mp.println(line);
        } else {
            eprintln!("{line}");
        }
    }

    pub fn handle(&self, event: &str, payload: &Value) {
        match event {
            "app-log" => {
                if let (Some(level), Some(msg)) =
                    (payload["level"].as_str(), payload["msg"].as_str())
                {
                    // With bars on screen, only surface warnings/errors (and concise
                    // Spotify path selection logs) unless -v is passed.
                    let is_spotify_path = msg.starts_with("[Spotify Scraper] pathfinder ")
                        || msg.starts_with("[Spotify Scraper] resolved ");
                    if self.tty
                        && !self.verbose
                        && !matches!(level, "warn" | "error")
                        && !is_spotify_path
                    {
                        return;
                    }
                    self.log(format!("[{level}] {msg}"));
                }
            }
            "analyze-progress" => {
                if let (Some(done), Some(total)) =
                    (payload["completed"].as_u64(), payload["total"].as_u64())
                {
                    self.on_analyze(done, total);
                }
            }
            "track-start" => {
                if let (Some(id), Some(title)) =
                    (payload["trackId"].as_str(), payload["title"].as_str())
                {
                    let artist = payload["artist"].as_str().unwrap_or("");
                    let display = if artist.trim().is_empty() {
                        title.to_string()
                    } else {
                        format!("{artist} - {title}")
                    };
                    let cols = self.tty.then(term_cols).flatten();
                    let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    g.max_label_width = g.max_label_width.max(display.chars().count());
                    if self.tty {
                        let resized = Self::sync_layout(&mut g, cols);
                        if resized {
                            let elapsed = self.elapsed_str();
                            Self::refresh_total_with_elapsed(&g, &elapsed, cols);
                            Self::refresh_catalog_bar_with_elapsed(&g, &elapsed, cols);
                            Self::update_speed_bar_text(&g, &elapsed, cols);
                        }
                        if let Some(bar) = g.bars.get(id) {
                            bar.set_prefix(truncate(&display, g.label_width));
                        }
                    }
                    g.labels.insert(id.to_string(), display);
                }
            }
            "track-progress" => {
                if let (Some(id), Some(phase), Some(pct)) = (
                    payload["trackId"].as_str(),
                    payload["phase"].as_str(),
                    payload["percent"].as_u64(),
                ) {
                    self.on_track_progress(id, phase, pct);
                }
            }
            "track-done" => {
                if let (Some(id), Some(ok)) = (payload["trackId"].as_str(), payload["ok"].as_bool())
                {
                    self.on_track_done(id, ok);
                }
            }
            "network-status" => {
                let bps = payload["bytesPerSec"].as_u64().unwrap_or(0);
                let limit = payload["limitKbps"].as_u64();
                self.on_network_status(bps, limit);
            }
            "catalog-progress" => {
                let phase = payload["phase"].as_str().unwrap_or("catalog");
                let done = payload["completed"].as_u64().unwrap_or(0);
                let total = payload["total"].as_u64().unwrap_or(0);
                let msg = payload["message"].as_str().unwrap_or("");
                let current_title = payload["currentTitle"].as_str().unwrap_or("");
                let item_kind = payload["itemKind"].as_str();
                let item_status = payload["itemStatus"].as_str();
                if !msg.is_empty() {
                    let formatted = if total > 0 {
                        format!("[{phase} {done}/{total}] {msg}")
                    } else {
                        format!("[{phase}] {msg}")
                    };
                    if self.tty && !self.verbose {
                        match phase {
                            "downloading" if total > 0 => {
                                let is_single = item_kind == Some("single");
                                let is_album_or_ep = matches!(item_kind, Some("album" | "ep"));
                                let is_album_outcome = !is_single
                                    && (msg.starts_with("Downloaded ")
                                        || msg.starts_with("Failed ")
                                        || msg.starts_with("Skipped ")
                                        || msg.ends_with("already on disk"));
                                let is_single_unresolved =
                                    is_single && item_status == Some("unresolved");
                                let line_to_log = if is_album_outcome {
                                    let prefix = if msg.starts_with("Downloaded ") {
                                        "✓"
                                    } else if msg.starts_with("Failed ") {
                                        "✗"
                                    } else {
                                        "•"
                                    };
                                    Some(format!("{prefix} {msg}"))
                                } else if is_single_unresolved {
                                    Some(format!("✗ {msg}"))
                                } else {
                                    None
                                };
                                {
                                    let mut g =
                                        self.inner.lock().unwrap_or_else(|e| e.into_inner());
                                    g.catalog_done = done.min(total);
                                    g.catalog_total = total;
                                    g.catalog_status = None;
                                    self.ensure_catalog_bar(&mut g);

                                    if is_album_or_ep && !is_album_outcome {
                                        let kind = item_kind.unwrap_or("album");
                                        if msg.starts_with("Preparing ")
                                            || g.album_title != current_title
                                            || g.album_kind != kind
                                        {
                                            g.album_kind = kind.to_string();
                                            g.album_title = current_title.to_string();
                                            g.album_done = 0;
                                            g.album_total = 0;
                                            let tag = if kind == "ep" { "EP" } else { "Album" };
                                            let prefix_len =
                                                format!("{tag}: {current_title}").chars().count();
                                            g.max_label_width = g.max_label_width.max(prefix_len);
                                        }
                                        if let Some((a_done, a_total)) =
                                            parse_album_track_progress(msg)
                                        {
                                            g.album_done = a_done;
                                            g.album_total = a_total;
                                        }
                                        let cols = term_cols();
                                        Self::sync_layout(&mut g, cols);
                                        self.ensure_album_bar(&mut g, cols);
                                    } else if is_album_outcome || is_single {
                                        self.clear_album_bar(&mut g);
                                    }
                                }
                                if let Some(line) = line_to_log {
                                    self.log(line);
                                }
                            }
                            "done" | "cancelled" => {
                                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                                g.catalog_status = None;
                                self.clear_album_bar(&mut g);
                                if total > 0 {
                                    g.catalog_done = done.min(total);
                                    g.catalog_total = total;
                                }
                                let has_bar = g.catalog_bar.is_some();
                                if has_bar {
                                    let cols = term_cols();
                                    Self::sync_layout(&mut g, cols);
                                    Self::refresh_catalog_bar_with_elapsed(
                                        &g,
                                        &self.elapsed_str(),
                                        cols,
                                    );
                                }
                                drop(g);
                                if !has_bar {
                                    self.log(formatted);
                                }
                            }
                            _ => self.log(formatted),
                        }
                    } else {
                        self.log(formatted);
                    }
                }
            }
            "tag-fix-progress" => {
                let done = payload["completed"].as_u64().unwrap_or(0);
                let total = payload["total"].as_u64().unwrap_or(0);
                let msg = payload["message"].as_str().unwrap_or("");
                if !msg.is_empty() {
                    if total > 0 {
                        self.log(format!("[tag-fix {done}/{total}] {msg}"));
                    } else {
                        self.log(format!("[tag-fix] {msg}"));
                    }
                }
            }
            _ => {}
        }
    }

    fn on_analyze(&self, done: u64, total: u64) {
        if !self.tty {
            eprintln!("Resolving tracks: {done}/{total}");
            return;
        }
        let cols = term_cols();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::sync_layout(&mut g, cols);
        let label_w = Self::current_label_width(&g, cols);
        let total_bar = g.total.clone();
        let bar = g
            .analyze
            .get_or_insert_with(|| {
                let b = ProgressBar::new(total);
                let b = match total_bar {
                    Some(t) => self.mp.insert_before(&t, b),
                    None => self.mp.add(b),
                };
                b.set_style(analyze_style(label_w));
                b
            })
            .clone();
        bar.set_prefix(format_aligned_prefix(
            "Resolving tracks",
            &format!("{done}/{total}"),
            label_w,
        ));
        bar.set_length(total);
        bar.set_position(done);
        bar.set_message(fit_bar_msg(&self.elapsed_str(), label_w, cols));
        if done >= total {
            bar.finish_and_clear();
            g.analyze = None;
        }
    }

    /// Call once after analysis, before downloading. Registers display names
    /// and creates the pinned Total row.
    pub fn begin_downloads(&self, tracks: &[Track]) {
        let cols = self.tty.then(term_cols).flatten();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for t in tracks.iter().filter(|t| t.preview_url.is_some()) {
            let display = format!("{} - {}", t.artist, t.title);
            g.max_label_width = g.max_label_width.max(display.chars().count());
            if g.labels.insert(t.id.clone(), display).is_none() {
                g.track_count += 1;
            }
        }
        if self.tty && g.track_count > 0 {
            Self::sync_layout(&mut g, cols);
            let label_w = Self::current_label_width(&g, cols);
            // Total is length n*100 so in-flight percents move it smoothly.
            let total = self.mp.add(ProgressBar::new(g.track_count * 100));
            total.set_style(total_style(label_w));
            total.set_prefix(format_aligned_prefix(
                "Total",
                &format!("0/{} files", g.track_count),
                label_w,
            ));
            total.set_message(fit_bar_msg(&self.elapsed_str(), label_w, cols));
            g.total = Some(total);
        }
    }

    /// Start the pinned Total row up front for streaming playlist downloads
    /// where tracks begin downloading as soon as they resolve on YouTube.
    pub fn begin_streaming_downloads(&self, total: u64) {
        let cols = self.tty.then(term_cols).flatten();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.streaming = true;
        g.track_count = total;
        if self.tty && g.track_count > 0 && g.total.is_none() {
            Self::sync_layout(&mut g, cols);
            let label_w = Self::current_label_width(&g, cols);
            let total_bar = self.mp.add(ProgressBar::new(g.track_count * 100));
            total_bar.set_style(total_style(label_w));
            total_bar.set_prefix(format_aligned_prefix(
                "Total",
                &format!("0/{} files", g.track_count),
                label_w,
            ));
            total_bar.set_message(fit_bar_msg(&self.elapsed_str(), label_w, cols));
            g.total = Some(total_bar);
        }
    }

    fn update_speed_bar_text(g: &Inner, elapsed: &str, cols: Option<usize>) {
        let Some(sb) = &g.speed_bar else {
            return;
        };
        let label_w = Self::current_label_width(g, cols);
        let cap = g
            .limit_kbps
            .map(|k| format!(" (cap {})", format_speed(k.saturating_mul(1024))))
            .unwrap_or_default();
        let (prefix, msg) = if let Some(status) = &g.catalog_status {
            (
                "Album",
                format!("{status}  {elapsed}  ↓ {}{}", format_speed(g.speed_bps), cap),
            )
        } else {
            (
                "Speed",
                format!("{elapsed}  ↓ {}{}", format_speed(g.speed_bps), cap),
            )
        };
        sb.set_prefix(truncate(prefix, label_w));
        let msg = match cols {
            Some(c) => {
                let avail = c.saturating_sub(1 + label_w + 1);
                if avail == 0 {
                    String::new()
                } else {
                    truncate(&msg, avail)
                }
            }
            None => msg,
        };
        sb.set_message(msg);
    }

    fn ensure_album_bar(&self, g: &mut Inner, cols: Option<usize>) {
        if !self.tty || g.album_title.is_empty() {
            return;
        }
        let label_w = Self::current_label_width(g, cols);
        if g.album_bar.is_none() {
            let b = ProgressBar::new(g.album_total.max(1));
            let b = match g.catalog_bar.clone() {
                Some(cb) => self.mp.insert_before(&cb, b),
                None => self.mp.add(b),
            };
            b.set_style(row_style(label_w));
            g.album_bar = Some(b);
        }
        Self::refresh_album_bar(g, cols);
    }

    fn refresh_album_bar(g: &Inner, cols: Option<usize>) {
        let Some(ab) = &g.album_bar else {
            return;
        };
        let label_w = Self::current_label_width(g, cols);
        let len = g.album_total.max(1);
        ab.set_length(len);
        ab.set_position(g.album_done.min(len));
        ab.set_prefix(format_album_bar_prefix(&g.album_kind, &g.album_title, label_w));
        ab.set_message(format_album_bar_status(g.album_done, g.album_total));
    }

    fn clear_album_bar(&self, g: &mut Inner) {
        if let Some(ab) = g.album_bar.take() {
            ab.finish_and_clear();
            self.mp.remove(&ab);
        }
        g.album_kind.clear();
        g.album_title.clear();
        g.album_done = 0;
        g.album_total = 0;
    }

    fn ensure_catalog_bar(&self, g: &mut Inner) {
        if !self.tty || g.catalog_total == 0 {
            return;
        }
        let cols = term_cols();
        Self::sync_layout(g, cols);
        let label_w = Self::current_label_width(g, cols);
        if let Some(sb) = g.speed_bar.take() {
            sb.finish_and_clear();
            self.mp.remove(&sb);
        }
        if g.catalog_bar.is_none() {
            let b = self.mp.add(ProgressBar::new(g.catalog_total));
            b.set_style(total_style(label_w));
            g.catalog_bar = Some(b);
        }
        Self::refresh_catalog_bar_with_elapsed(g, &self.elapsed_str(), cols);
    }

    fn format_catalog_msg(g: &Inner, elapsed: &str) -> String {
        let cap = g
            .limit_kbps
            .map(|k| format!(" (cap {})", format_speed(k.saturating_mul(1024))))
            .unwrap_or_default();
        let mut msg = if g.speed_bps > 0 {
            format!("{elapsed}  ↓ {}{cap}", format_speed(g.speed_bps))
        } else {
            elapsed.to_string()
        };
        if let Some(status) = &g.catalog_status {
            msg.push_str(&format!("  ({status})"));
        }
        msg
    }

    fn refresh_catalog_bar_with_elapsed(g: &Inner, elapsed: &str, cols: Option<usize>) {
        let Some(cb) = &g.catalog_bar else {
            return;
        };
        let label_w = Self::current_label_width(g, cols);
        let msg = Self::format_catalog_msg(g, elapsed);
        cb.set_length(g.catalog_total.max(1));
        cb.set_position(g.catalog_done.min(g.catalog_total));
        cb.set_prefix(format_aligned_prefix(
            "Total",
            &format!("{}/{}", g.catalog_done, g.catalog_total),
            label_w,
        ));
        cb.set_message(fit_bar_msg(&msg, label_w, cols));
    }

    fn refresh_speed_bar(&self, g: &mut Inner, cols: Option<usize>) {
        if !self.tty {
            return;
        }
        if g.total.is_some() || g.catalog_bar.is_some() {
            if let Some(sb) = g.speed_bar.take() {
                sb.finish_and_clear();
                self.mp.remove(&sb);
            }
            return;
        }
        if g.bars.is_empty() && g.catalog_status.is_none() {
            if let Some(sb) = g.speed_bar.take() {
                sb.finish_and_clear();
                self.mp.remove(&sb);
            }
            return;
        }
        let label_w = Self::current_label_width(g, cols);
        g.speed_bar.get_or_insert_with(|| {
            let b = self.mp.add(ProgressBar::new_spinner());
            b.set_style(speed_style(label_w));
            b.set_prefix("Speed");
            b
        });
        Self::update_speed_bar_text(g, &self.elapsed_str(), cols);
    }

    fn on_network_status(&self, bps: u64, limit_kbps: Option<u64>) {
        if !self.tty {
            return;
        }
        let cols = term_cols();
        let elapsed = self.elapsed_str();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.speed_bps = bps;
        g.limit_kbps = limit_kbps;
        let msg_len = if g.catalog_bar.is_some() {
            Self::format_catalog_msg(&g, &elapsed).chars().count()
        } else {
            Self::format_total_msg(&g, &elapsed).chars().count()
        };
        g.total_msg_len = if msg_len > TOTAL_MSG_MIN_RESERVE {
            msg_len
        } else {
            0
        };
        Self::sync_layout(&mut g, cols);
        Self::refresh_total_with_elapsed(&g, &elapsed, cols);
        Self::refresh_catalog_bar_with_elapsed(&g, &elapsed, cols);
        self.refresh_speed_bar(&mut g, cols);
    }

    fn format_total_msg(g: &Inner, elapsed: &str) -> String {
        if g.speed_bps > 0 {
            format!("{elapsed}  ↓ {}", format_speed(g.speed_bps))
        } else {
            elapsed.to_string()
        }
    }

    fn refresh_total_with_elapsed(g: &Inner, elapsed: &str, cols: Option<usize>) {
        if let Some(t) = &g.total {
            let label_w = Self::current_label_width(g, cols);
            let msg = Self::format_total_msg(g, elapsed);
            let inflight: u64 = g.percents.values().sum();
            t.set_position(g.finished * 100 + inflight);
            t.set_prefix(format_aligned_prefix(
                "Total",
                &format!("{}/{} files", g.finished, g.track_count),
                label_w,
            ));
            t.set_message(fit_bar_msg(&msg, label_w, cols));
        }
    }

    fn on_track_progress(&self, id: &str, phase: &str, pct: u64) {
        if !self.tty {
            return; // piped: only completion lines are printed
        }
        let cols = term_cols();
        let elapsed = self.elapsed_str();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::sync_layout(&mut g, cols);
        let label_w = Self::current_label_width(&g, cols);
        let bar = match g.bars.get(id) {
            Some(b) => b.clone(),
            None => {
                let b = ProgressBar::new(100);
                let anchor = g
                    .analyze
                    .clone()
                    .or_else(|| g.album_bar.clone())
                    .or_else(|| g.total.clone())
                    .or_else(|| g.catalog_bar.clone())
                    .or_else(|| g.speed_bar.clone());
                let b = match anchor {
                    Some(a) => self.mp.insert_before(&a, b),
                    None => self.mp.add(b),
                };
                b.set_style(row_style(label_w));
                let raw = g.labels.get(id).map(String::as_str).unwrap_or(id);
                b.set_prefix(truncate(raw, label_w));
                g.bars.insert(id.to_string(), b.clone());
                b
            }
        };
        let shown = if phase == "downloading" {
            pct.min(100)
        } else {
            100
        };
        bar.set_position(shown);
        bar.set_message(phase.to_string());
        g.percents.insert(id.to_string(), shown);
        Self::refresh_total_with_elapsed(&g, &elapsed, cols);
        self.refresh_speed_bar(&mut g, cols);
    }

    fn on_track_done(&self, id: &str, ok: bool) {
        let cols = self.tty.then(term_cols).flatten();
        let elapsed = self.elapsed_str();
        let label = {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(b) = g.bars.remove(id) {
                b.finish_and_clear();
                self.mp.remove(&b);
            }
            g.percents.remove(id);
            if (g.streaming || g.labels.contains_key(id)) && g.finished_ids.insert(id.to_string()) {
                g.finished = (g.finished + 1).min(g.track_count);
            }
            Self::sync_layout(&mut g, cols);
            Self::refresh_total_with_elapsed(&g, &elapsed, cols);
            self.refresh_speed_bar(&mut g, cols);
            g.labels.get(id).cloned().unwrap_or_else(|| id.to_string())
        };
        self.log(format!("{} {label}", if ok { "✓" } else { "✗" }));
    }

    /// Leave the Total row at its final state; clear anything still running.
    pub fn finish(&self) {
        let cols = self.tty.then(term_cols).flatten();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.finished_all = true;
        g.speed_bps = 0;
        if let Some(a) = g.analyze.take() {
            a.finish_and_clear();
        }
        if let Some(sb) = g.speed_bar.take() {
            sb.finish_and_clear();
        }
        if let Some(ab) = g.album_bar.take() {
            ab.finish_and_clear();
        }
        for (_, b) in g.bars.drain() {
            b.finish_and_clear();
        }
        let elapsed = self.elapsed_str();
        Self::sync_layout(&mut g, cols);
        Self::refresh_total_with_elapsed(&g, &elapsed, cols);
        Self::refresh_catalog_bar_with_elapsed(&g, &elapsed, cols);
        if let Some(t) = g.total.take() {
            t.finish();
        }
        if let Some(cb) = g.catalog_bar.take() {
            cb.finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_album_track_progress_with_colon_in_title() {
        assert_eq!(
            parse_album_track_progress("Album: Vol 1: 3/8 track(s) done"),
            Some((3, 8))
        );
        assert_eq!(
            parse_album_track_progress("Her Name Is Love: 0/12 track(s) done"),
            Some((0, 12))
        );
        assert_eq!(parse_album_track_progress("Preparing ALBUM 'X'…"), None);
    }

    #[test]
    fn formats_album_bar_prefix_and_status() {
        assert_eq!(
            format_album_bar_prefix("album", "Her Name Is Love", DEFAULT_LABEL_WIDTH),
            "Album: Her Name Is Love"
        );
        assert_eq!(
            format_album_bar_prefix("ep", "Midnight", DEFAULT_LABEL_WIDTH),
            "EP: Midnight"
        );
        assert_eq!(
            format_album_bar_prefix(
                "album",
                "A Very Long Album Name That Definitely Exceeds Column Width",
                DEFAULT_LABEL_WIDTH,
            )
            .chars()
            .count(),
            DEFAULT_LABEL_WIDTH
        );
        assert_eq!(
            format_album_bar_prefix(
                "album",
                "A Very Long Album Name That Definitely Exceeds Column Width",
                80,
            ),
            "Album: A Very Long Album Name That Definitely Exceeds Column Width"
        );
        assert_eq!(format_album_bar_status(0, 0), "preparing");
        assert_eq!(format_album_bar_status(3, 8), "3/8 tracks");
        assert_eq!(format_album_bar_status(100, 120), "100/120");
    }

    #[test]
    fn computes_dynamic_label_width_and_caps_lines() {
        // Wide terminal: expands to fit long labels without stretching short ones.
        assert_eq!(effective_label_width(20, Some(200), 0), DEFAULT_LABEL_WIDTH);
        assert_eq!(effective_label_width(64, Some(200), 0), 64);
        assert_eq!(effective_label_width(180, Some(200), 0), 200 - 1 - TOTAL_CHROME_NO_MSG - TOTAL_MSG_MIN_RESERVE);

        // Narrow terminal: shrinks to keep rows on one line.
        assert_eq!(effective_label_width(60, Some(100), 0), 38);
        assert_eq!(effective_label_width(60, Some(80), 0), 18);
        // No terminal size: falls back to default width.
        assert_eq!(effective_label_width(60, None, 0), DEFAULT_LABEL_WIDTH);

        // Cap reserve shrinks label width when a wider speed cap message is shown.
        assert!(effective_label_width(120, Some(120), 32) < effective_label_width(120, Some(120), 0));

        // Finished lines stay untruncated when they fit and cap at cols - 1 otherwise.
        let long = "✓ Masicka, Tarrus Riley, Dunw3ll - Corner (Official Audio)";
        assert_eq!(fit_line(long, Some(200)), long);
        assert_eq!(fit_line(long, Some(30)).chars().count(), 29);
        assert_eq!(fit_line(long, None), long);

        // Total bar msg truncates only on ultra-narrow terminals.
        assert_eq!(
            fit_bar_msg("01:11  ↓ 968 KB/s", 18, Some(80)),
            "01:11  ↓ 968 KB/s"
        );
        assert_eq!(
            fit_bar_msg("01:11  ↓ 968 KB/s", 12, Some(65)).chars().count(),
            9
        );
    }
}
