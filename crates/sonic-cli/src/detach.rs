use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
#[cfg(unix)]
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
#[cfg(unix)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sonic_core::{AppError, AppResult};

const MAX_SLUG_LEN: usize = 48;
#[cfg(unix)]
const TERM_WAIT_STEPS: usize = 30;
#[cfg(unix)]
const TERM_WAIT_STEP: Duration = Duration::from_millis(100);
#[cfg(unix)]
const KILL_WAIT_STEPS: usize = 10;
#[cfg(unix)]
const KILL_WAIT_STEP: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub struct PidRecord {
    pub pid: u32,
    pub pgid: u32,
    pub slug: String,
    pub run_id: String,
    pub log_file: Option<String>,
}

pub struct SpawnedDetached {
    pub slug: String,
    pub pid: u32,
    pub log_file: PathBuf,
}

pub struct PidfileGuard {
    data_dir: PathBuf,
    slug: String,
    run_id: String,
}

impl Drop for PidfileGuard {
    fn drop(&mut self) {
        let _ = remove_pidfile_if_matches(&self.data_dir, &self.slug, &self.run_id);
    }
}

pub fn state_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("detached")
}

pub fn log_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

pub fn pid_path(data_dir: &Path, slug: &str) -> PathBuf {
    state_dir(data_dir).join(format!("{}.pid", slugify(slug)))
}

pub fn default_log_path(data_dir: &Path, slug: &str) -> PathBuf {
    log_dir(data_dir).join(format!("{}.log", slugify(slug)))
}

pub fn slugify(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_SLUG_LEN));
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= MAX_SLUG_LEN {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        "session".to_string()
    } else {
        trimmed
    }
}

/// Parses a bandwidth cap into KB/s (`None` means unlimited).
///
/// Accepts:
/// - `0`, `unlimited`, `none`, `off` => `Ok(None)`
/// - Suffixes (case-insensitive): `B`, `K`/`KB`/`KiB`, `M`/`MB`/`MiB`, `G`/`GB`/`GiB`
/// - Bare numbers are interpreted as KB/s (matching `sonic-core`'s `speed_limit_kbps`).
pub fn parse_bandwidth_kbps(raw: &str) -> AppResult<Option<u64>> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(AppError::Other("--bandwidth cannot be empty".to_string()));
    }
    let low = s.to_ascii_lowercase();
    if matches!(low.as_str(), "0" | "unlimited" | "none" | "off") {
        return Ok(None);
    }

    let split_pos = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    if split_pos == 0 {
        return Err(AppError::Other(format!(
            "Invalid --bandwidth value {raw:?} (expected e.g. 500k, 2m, 1024, or 0)"
        )));
    }

    let (num_str, unit_raw) = s.split_at(split_pos);
    let num: f64 = num_str.parse().map_err(|_| {
        AppError::Other(format!(
            "Invalid --bandwidth number in {raw:?} (expected e.g. 500k, 2m, 1024, or 0)"
        ))
    })?;
    if !num.is_finite() || num < 0.0 {
        return Err(AppError::Other(format!(
            "Invalid --bandwidth value {raw:?}: must be non-negative"
        )));
    }
    if num == 0.0 {
        return Ok(None);
    }

    let unit = unit_raw.trim().to_ascii_lowercase();
    let unit = unit.strip_suffix("/s").unwrap_or(&unit);
    let kbps_f = match unit {
        "" | "k" | "kb" | "kib" => num,
        "m" | "mb" | "mib" => num * 1024.0,
        "g" | "gb" | "gib" => num * 1024.0 * 1024.0,
        "b" => (num / 1024.0).max(1.0),
        _ => {
            return Err(AppError::Other(format!(
                "Invalid --bandwidth unit {unit_raw:?} in {raw:?} (use B, K, M, G)"
            )));
        }
    };

    if !kbps_f.is_finite() || kbps_f > u64::MAX as f64 {
        return Err(AppError::Other(format!(
            "--bandwidth value {raw:?} is out of range"
        )));
    }

    let kbps = kbps_f.ceil() as u64;
    Ok(sonic_core::network::normalize_speed_limit_kbps(Some(kbps)))
}

fn new_run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos:x}", std::process::id())
}

pub fn write_pidfile(data_dir: &Path, record: &PidRecord) -> AppResult<PathBuf> {
    let path = pid_path(data_dir, &record.slug);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::Other(format!("Failed to create detached state dir: {e}")))?;
    }
    let body = json!({
        "pid": record.pid,
        "pgid": record.pgid,
        "slug": record.slug,
        "run_id": record.run_id,
        "log_file": record.log_file,
    });
    let tmp = path.with_extension(format!("pid.{}.{}.tmp", std::process::id(), record.run_id));
    fs::write(
        &tmp,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&body).unwrap_or_default()
        ),
    )
    .map_err(|e| AppError::Other(format!("Failed to write pidfile: {e}")))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(AppError::Other(format!("Failed to finalize pidfile: {e}")));
    }
    Ok(path)
}

pub fn read_pidfile(path: &Path) -> Option<PidRecord> {
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let pid = val.get("pid")?.as_u64()? as u32;
    let pgid = val
        .get("pgid")
        .and_then(Value::as_u64)
        .unwrap_or(pid as u64) as u32;
    let slug = val.get("slug")?.as_str()?.to_string();
    let run_id = val
        .get("run_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let log_file = val
        .get("log_file")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Some(PidRecord {
        pid,
        pgid,
        slug,
        run_id,
        log_file,
    })
}

pub fn remove_pidfile_if_matches(data_dir: &Path, slug: &str, run_id: &str) -> bool {
    let path = pid_path(data_dir, slug);
    if !run_id.is_empty() {
        if let Some(record) = read_pidfile(&path) {
            if !record.run_id.is_empty() && record.run_id != run_id {
                return false;
            }
        }
    }
    fs::remove_file(&path).is_ok()
}

pub fn claim_detached_worker(
    data_dir: &Path,
    slug: &str,
    run_id: Option<String>,
    log_file: Option<&Path>,
) -> AppResult<PidfileGuard> {
    let slug = slugify(slug);
    let run_id = run_id.filter(|s| !s.is_empty()).unwrap_or_else(new_run_id);
    let pid = std::process::id();
    let pgid = current_pgid(pid);
    write_pidfile(
        data_dir,
        &PidRecord {
            pid,
            pgid,
            slug: slug.clone(),
            run_id: run_id.clone(),
            log_file: log_file.map(|p| p.to_string_lossy().into_owned()),
        },
    )?;
    Ok(PidfileGuard {
        data_dir: data_dir.to_path_buf(),
        slug,
        run_id,
    })
}

/// Filters parent-only flags (`--detach`, `--cancel`, `--detached-run`, `--run-id`)
/// from an argv slice before re-execing the detached child.
pub fn filter_detached_args(args: &[OsString]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = arg.to_string_lossy();
        if s == "--detach" {
            continue;
        }
        if matches!(s.as_ref(), "--cancel" | "--detached-run" | "--run-id") {
            skip_next = true;
            continue;
        }
        if s.starts_with("--cancel=")
            || s.starts_with("--detached-run=")
            || s.starts_with("--run-id=")
        {
            continue;
        }
        out.push(arg.clone());
    }
    out
}

pub fn filter_detached_selection_args(raw_args: &[OsString]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(raw_args.len());
    let mut skip_next = false;
    for arg in raw_args {
        if skip_next {
            skip_next = false;
            continue;
        }
        let s = arg.to_string_lossy();
        if matches!(s.as_ref(), "--detach" | "--select" | "--status-only") {
            continue;
        }
        if matches!(
            s.as_ref(),
            "--cancel" | "--detached-run" | "--run-id" | "--albums" | "--singles" | "--songs"
        ) {
            skip_next = true;
            continue;
        }
        if s.starts_with("--cancel=")
            || s.starts_with("--detached-run=")
            || s.starts_with("--run-id=")
            || s.starts_with("--albums=")
            || s.starts_with("--albums[")
            || s.starts_with("--singles=")
            || s.starts_with("--singles[")
            || s.starts_with("--songs=")
            || s.starts_with("--songs[")
        {
            continue;
        }
        out.push(arg.clone());
    }
    out
}

pub fn spawn_detached(
    data_dir: &Path,
    raw_slug: &str,
    log_override: Option<&Path>,
) -> AppResult<SpawnedDetached> {
    let raw_args: Vec<OsString> = env::args_os().skip(1).collect();
    let child_args = filter_detached_args(&raw_args);
    spawn_detached_with_args(data_dir, raw_slug, log_override, child_args)
}

pub fn spawn_detached_with_args(
    data_dir: &Path,
    raw_slug: &str,
    log_override: Option<&Path>,
    mut child_args: Vec<OsString>,
) -> AppResult<SpawnedDetached> {
    if cfg!(not(unix)) {
        return Err(AppError::Other(
            "--detach is currently supported on Unix platforms only".to_string(),
        ));
    }
    let slug = slugify(raw_slug);
    let existing_path = pid_path(data_dir, &slug);
    if let Some(existing) = read_pidfile(&existing_path) {
        if is_alive(existing.pid, existing.pgid) {
            return Err(AppError::Other(format!(
                "Detached session '{slug}' is already running (pid {}). Stop it with: sonic-cli --cancel {slug}",
                existing.pid
            )));
        }
        let _ = fs::remove_file(&existing_path);
    }

    let log_file = log_override
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_log_path(data_dir, &slug));
    if let Some(parent) = log_file.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AppError::Other(format!("Failed to create log directory: {e}")))?;
    }

    let stdout_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_file)
        .map_err(|e| {
            AppError::Other(format!(
                "Failed to open log file {}: {e}",
                log_file.display()
            ))
        })?;
    let stderr_file = stdout_file
        .try_clone()
        .map_err(|e| AppError::Other(format!("Failed to duplicate log file handle: {e}")))?;

    let exe = env::current_exe()
        .map_err(|e| AppError::Other(format!("Failed to resolve current executable: {e}")))?;
    let run_id = new_run_id();
    child_args.push(OsString::from("--detached-run"));
    child_args.push(OsString::from(&slug));
    child_args.push(OsString::from("--run-id"));
    child_args.push(OsString::from(&run_id));

    let mut cmd = StdCommand::new(exe);
    cmd.args(child_args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child = cmd
        .spawn()
        .map_err(|e| AppError::Other(format!("Failed to spawn detached process: {e}")))?;
    let pid = child.id();

    // Write pidfile immediately so a fast --cancel before the child enters main() succeeds.
    write_pidfile(
        data_dir,
        &PidRecord {
            pid,
            pgid: pid,
            slug: slug.clone(),
            run_id,
            log_file: Some(log_file.to_string_lossy().into_owned()),
        },
    )?;

    Ok(SpawnedDetached {
        slug,
        pid,
        log_file,
    })
}

pub fn cancel_detached(data_dir: &Path, target: &str) -> AppResult<Vec<String>> {
    if cfg!(not(unix)) {
        return Err(AppError::Other(
            "--cancel is currently supported on Unix platforms only".to_string(),
        ));
    }
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err(AppError::Other(
            "--cancel requires a session name, PID, or 'all'".to_string(),
        ));
    }

    let dir = state_dir(data_dir);
    let mut messages = Vec::new();
    let matches = find_matching_pidfiles(&dir, trimmed);

    if matches.is_empty() {
        return Err(AppError::Other(format!(
            "No detached session found for '{trimmed}'"
        )));
    }

    for (path, record) in matches {
        if !is_alive(record.pid, record.pgid) {
            let _ = fs::remove_file(&path);
            messages.push(format!(
                "No running detached session found for '{}' (removed stale pidfile)",
                record.slug
            ));
            continue;
        }

        let stopped = terminate_group(record.pid, record.pgid);
        let _ = fs::remove_file(&path);
        if stopped {
            messages.push(format!(
                "Stopped detached session '{}' (pid {})",
                record.slug, record.pid
            ));
        } else {
            messages.push(format!(
                "Sent kill signal to detached session '{}' (pid {})",
                record.slug, record.pid
            ));
        }
    }

    Ok(messages)
}

fn find_matching_pidfiles(dir: &Path, target: &str) -> Vec<(PathBuf, PidRecord)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let target_all = target.eq_ignore_ascii_case("all");
    let target_pid = target.parse::<u32>().ok();
    let target_slug = slugify(target);

    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("pid") {
            continue;
        }
        let Some(record) = read_pidfile(&path) else {
            continue;
        };
        let matched = target_all
            || target_pid == Some(record.pid)
            || record.slug == target_slug
            || record.slug == target;
        if matched {
            out.push((path, record));
        }
    }
    out
}

#[cfg(unix)]
fn current_pgid(_pid: u32) -> u32 {
    unsafe { libc::getpgrp() as u32 }
}

#[cfg(not(unix))]
fn current_pgid(pid: u32) -> u32 {
    pid
}

#[cfg(unix)]
fn is_alive(pid: u32, pgid: u32) -> bool {
    unsafe {
        if pgid > 0 {
            let rc = libc::kill(-(pgid as libc::pid_t), 0);
            if rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
                return true;
            }
        }
        if libc::kill(pid as libc::pid_t, 0) == 0 {
            return true;
        }
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

#[cfg(not(unix))]
fn is_alive(_pid: u32, _pgid: u32) -> bool {
    false
}

#[cfg(unix)]
fn signal_group(pid: u32, pgid: u32, sig: libc::c_int) {
    unsafe {
        let rc = if pgid > 0 {
            libc::killpg(pgid as libc::pid_t, sig)
        } else {
            -1
        };
        if rc != 0 {
            let _ = libc::kill(pid as libc::pid_t, sig);
        }
    }
}

#[cfg(unix)]
fn terminate_group(pid: u32, pgid: u32) -> bool {
    signal_group(pid, pgid, libc::SIGTERM);
    for _ in 0..TERM_WAIT_STEPS {
        if !is_alive(pid, pgid) {
            return true;
        }
        std::thread::sleep(TERM_WAIT_STEP);
    }
    signal_group(pid, pgid, libc::SIGKILL);
    for _ in 0..KILL_WAIT_STEPS {
        if !is_alive(pid, pgid) {
            return true;
        }
        std::thread::sleep(KILL_WAIT_STEP);
    }
    !is_alive(pid, pgid)
}

#[cfg(not(unix))]
fn terminate_group(_pid: u32, _pgid: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugifies_names_and_urls() {
        assert_eq!(slugify("Marvin Gaye"), "marvin-gaye");
        assert_eq!(slugify("  Cleo Sol!!  "), "cleo-sol");
        assert_eq!(slugify("!!!"), "session");
        assert!(slugify(&"a".repeat(80)).len() <= MAX_SLUG_LEN);
    }

    #[test]
    fn parses_bandwidth_units() {
        assert_eq!(parse_bandwidth_kbps("0").unwrap(), None);
        assert_eq!(parse_bandwidth_kbps("unlimited").unwrap(), None);
        assert_eq!(parse_bandwidth_kbps("500k").unwrap(), Some(500));
        assert_eq!(parse_bandwidth_kbps("500KB/s").unwrap(), Some(500));
        assert_eq!(parse_bandwidth_kbps("2m").unwrap(), Some(2048));
        assert_eq!(parse_bandwidth_kbps("1.5M").unwrap(), Some(1536));
        assert_eq!(parse_bandwidth_kbps("1024").unwrap(), Some(1024));
        assert_eq!(parse_bandwidth_kbps("1g").unwrap(), Some(1_000_000)); // clamped to MAX_SPEED_LIMIT_KBPS
        assert!(parse_bandwidth_kbps("abc").is_err());
        assert!(parse_bandwidth_kbps("-500k").is_err());
    }

    #[test]
    fn filters_parent_only_flags() {
        let args: Vec<OsString> = [
            "catalog",
            "Sade",
            "--detach",
            "--bandwidth",
            "500k",
            "--cancel",
            "old",
            "--detached-run=prev",
            "--run-id",
            "r1",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let filtered: Vec<String> = filter_detached_args(&args)
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(filtered, vec!["catalog", "Sade", "--bandwidth", "500k"]);
    }

    #[test]
    fn filters_selection_flags_for_detached_handoff() {
        let args: Vec<OsString> = [
            "catalog",
            "Sade",
            "--select",
            "--status-only",
            "--albums[1,2]",
            "--singles",
            "all",
            "--songs['Smooth Operator']",
            "--bandwidth",
            "500k",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        let filtered: Vec<String> = filter_detached_selection_args(&args)
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        assert_eq!(filtered, vec!["catalog", "Sade", "--bandwidth", "500k"]);
    }
}
