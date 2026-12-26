use std::env;
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::Args;
use serde_json::{json, Value};
use sonic_core::update::{
    download_asset, fetch_latest_release, fetch_latest_release_fast, fetch_release_by_version,
    is_newer_version, normalize_tag, normalize_version, DEFAULT_REPO,
};
use sonic_core::{AppError, AppResult};

const UPDATE_CACHE_FILE: &str = "update-check.json";
const UPDATE_CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;
const FAST_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Args, Debug)]
pub struct SelfUpdateArgs {
    /// Target version to install (e.g. 1.0.9 or v1.0.9). Defaults to latest.
    pub version: Option<String>,

    /// Only check if an update is available; do not download or install
    #[arg(long)]
    pub check: bool,

    /// Reinstall even if already on the target version
    #[arg(long)]
    pub force: bool,
}

fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn repo() -> String {
    env::var("SONIC_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(UPDATE_CACHE_FILE)
}

fn read_cache(data_dir: &Path) -> Option<(u64, String)> {
    let raw = fs::read_to_string(cache_path(data_dir)).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let last_checked = val.get("last_checked_unix")?.as_u64()?;
    let latest_version = val.get("latest_version")?.as_str()?.to_string();
    Some((last_checked, latest_version))
}

fn write_cache(data_dir: &Path, latest_version: &str) {
    let _ = fs::create_dir_all(data_dir);
    let payload = json!({
        "last_checked_unix": unix_now(),
        "latest_version": normalize_version(latest_version),
    });
    let _ = fs::write(cache_path(data_dir), payload.to_string());
}

fn target_asset_name() -> AppResult<&'static str> {
    match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => Ok("sonic-cli-x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("sonic-cli-aarch64-unknown-linux-gnu"),
        ("macos", "x86_64") => Ok("sonic-cli-x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("sonic-cli-aarch64-apple-darwin"),
        ("windows", "x86_64") => Ok("sonic-cli-x86_64-pc-windows-msvc.exe"),
        ("windows", "aarch64") => Ok("sonic-cli-aarch64-pc-windows-msvc.exe"),
        (os, arch) => Err(AppError::Other(format!(
            "No prebuilt sonic-cli binary is published for {os}/{arch}"
        ))),
    }
}

fn old_binary_path(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

/// Remove a leftover `.old` executable from a previous Windows self-update.
pub fn cleanup_old_binary() {
    if cfg!(windows) {
        if let Ok(exe) = env::current_exe() {
            let old = old_binary_path(&exe);
            if old.exists() {
                let _ = fs::remove_file(old);
            }
        }
    }
}

fn print_update_notice(current: &str, latest: &str, repo: &str) {
    let tag = normalize_tag(latest);
    eprintln!();
    eprintln!("Update available! {current} → {latest}");
    eprintln!("Changelog: https://github.com/{repo}/releases/tag/{tag}");
    eprintln!("Run `sonic-cli self-update` to update.");
}

fn update_check_disabled() -> bool {
    for var in ["SONIC_NO_UPDATE_CHECK", "NO_UPDATE_NOTIFIER", "CI"] {
        if let Ok(val) = env::var(var) {
            if !val.trim().is_empty() && val.trim() != "0" {
                return true;
            }
        }
    }
    false
}

/// Non-intrusive version check (cached for 24h) modeled after pnpm's notifier.
pub async fn maybe_notify_update(data_dir: &Path) {
    if update_check_disabled() || !std::io::stderr().is_terminal() {
        return;
    }

    let current = current_version();
    let repo = repo();
    let now = unix_now();

    let latest = match read_cache(data_dir) {
        Some((last_checked, cached_version))
            if now.saturating_sub(last_checked) < UPDATE_CHECK_INTERVAL_SECS =>
        {
            cached_version
        }
        _ => match fetch_latest_release_fast(&repo, FAST_CHECK_TIMEOUT).await {
            Ok(release) => {
                let ver = release.version().to_string();
                write_cache(data_dir, &ver);
                ver
            }
            Err(_) => {
                // Still avoid hammering GitHub on every invocation while offline.
                write_cache(data_dir, current);
                return;
            }
        },
    };

    if is_newer_version(&latest, current) {
        print_update_notice(current, &latest, &repo);
    }
}

fn make_executable(path: &Path) -> AppResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)
            .map_err(|e| {
                AppError::Other(format!("Failed to read downloaded binary metadata: {e}"))
            })?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)
            .map_err(|e| AppError::Other(format!("Failed to mark binary executable: {e}")))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn replace_binary(tmp: &Path, exe: &Path) -> AppResult<()> {
    #[cfg(windows)]
    {
        let backup = old_binary_path(exe);
        let _ = fs::remove_file(&backup);
        fs::rename(exe, &backup).map_err(|e| {
            AppError::Other(format!(
                "Failed to move running binary aside ({}): {e}",
                backup.display()
            ))
        })?;
        if let Err(err) = fs::rename(tmp, exe) {
            let _ = fs::rename(&backup, exe);
            return Err(AppError::Other(format!(
                "Failed to install new binary ({}): {err}",
                exe.display()
            )));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp, exe).map_err(|e| {
            AppError::Other(format!(
                "Failed to replace binary at {}: {e}",
                exe.display()
            ))
        })
    }
}

pub async fn run_self_update(data_dir: &Path, args: SelfUpdateArgs) -> AppResult<()> {
    let current = current_version();
    let repo = repo();

    let release = match &args.version {
        Some(ver) => fetch_release_by_version(&repo, ver).await?,
        None => fetch_latest_release(&repo).await?,
    };
    let target_version = release.version().to_string();

    if args.version.is_none() {
        write_cache(data_dir, &target_version);
    }

    if args.check {
        if target_version == current {
            println!("sonic-cli is up to date (v{current}).");
        } else if is_newer_version(&target_version, current) {
            println!("Update available: v{current} -> v{target_version}");
            if !release.html_url.is_empty() {
                println!("Release: {}", release.html_url);
            }
            println!("Run `sonic-cli self-update` to update.");
        } else {
            println!("Running v{current} (target release is v{target_version}).");
        }
        return Ok(());
    }

    if !args.force && target_version == current {
        println!("The currently active sonic-cli v{current} is already the target version.");
        return Ok(());
    }

    if !args.force && args.version.is_none() && !is_newer_version(&target_version, current) {
        println!("The currently active sonic-cli v{current} is already up to date (latest: v{target_version}).");
        return Ok(());
    }

    let asset_name = target_asset_name()?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| {
            AppError::Other(format!(
                "Release {} does not contain asset '{asset_name}'",
                release.tag_name
            ))
        })?;

    let exe_path = env::current_exe()
        .map_err(|e| AppError::Other(format!("Could not locate current sonic-cli binary: {e}")))?;
    let exe_dir = exe_path.parent().ok_or_else(|| {
        AppError::Other(format!(
            "Could not determine parent directory for {}",
            exe_path.display()
        ))
    })?;

    let tmp_path = exe_dir.join(format!(".sonic-cli-update-{}.tmp", std::process::id()));
    println!("Downloading sonic-cli v{target_version} ({asset_name})...");
    let size = match download_asset(&asset.browser_download_url, &tmp_path).await {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    if let Err(err) = make_executable(&tmp_path).and_then(|()| replace_binary(&tmp_path, &exe_path))
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    println!(
        "Updated sonic-cli: v{current} -> v{target_version} ({:.1} MB)",
        size as f64 / (1024.0 * 1024.0)
    );
    println!("Binary: {}", exe_path.display());

    if let Some(notes) = release.notes() {
        println!("\nRelease notes:\n{notes}");
    } else if !release.html_url.is_empty() {
        println!("Release notes: {}", release.html_url);
    }

    Ok(())
}
