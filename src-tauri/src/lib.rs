mod host;
mod tray;

use std::sync::Arc;

use sonic_core::{AppError, AppResult, HostRef};
use tauri::{Emitter, Manager};

use crate::host::TauriHost;

fn host(state: &tauri::State<'_, HostRef>) -> HostRef {
    state.inner().clone()
}

#[tauri::command]
async fn set_spotify_client_token_cmd(token: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || sonic_core::spotify::set_spotify_client_token(token))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_spotify_client_token_cmd() -> Option<String> {
    sonic_core::spotify::spotify_client_token()
}

#[tauri::command]
async fn set_pathfinder_hash_cmd(hash: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || sonic_core::spotify::set_pathfinder_hash(hash))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_pathfinder_hash_cmd() -> Option<String> {
    sonic_core::spotify::pathfinder_hash()
}

#[tauri::command]
async fn set_album_hash_cmd(hash: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || sonic_core::spotify::set_get_album_hash(hash))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_album_hash_cmd() -> Option<String> {
    sonic_core::spotify::get_album_hash()
}

#[tauri::command]
fn log_frontend(level: String, msg: String) {
    match level.as_str() {
        "error" => sonic_core::logger::error(msg),
        "warn" => sonic_core::logger::warn(msg),
        _ => sonic_core::logger::info(msg),
    }
}

#[tauri::command]
fn get_recent_logs() -> Vec<sonic_core::logger::LogLine> {
    sonic_core::logger::recent_logs()
}

#[tauri::command]
async fn fetch_release_notes(version: String) -> Option<String> {
    match sonic_core::update::fetch_release_by_version(sonic_core::update::DEFAULT_REPO, &version)
        .await
    {
        Ok(release) => release.notes().map(ToOwned::to_owned),
        Err(err) => {
            sonic_core::logger::warn(format!(
                "[ReleaseNotes] failed to fetch notes for v{version}: {err}"
            ));
            None
        }
    }
}

#[tauri::command]
async fn analyze(
    state: tauri::State<'_, HostRef>,
    url: String,
) -> Result<sonic_core::AnalyzeResult, AppError> {
    sonic_core::analyze(host(&state), url).await
}

#[tauri::command]
async fn download_track(
    state: tauri::State<'_, HostRef>,
    track: sonic_core::Track,
    opts: sonic_core::DownloadTrackArgs,
) -> AppResult<String> {
    sonic_core::download_track(host(&state), track, opts).await
}

#[tauri::command]
async fn download_batch(
    state: tauri::State<'_, HostRef>,
    tracks: Vec<sonic_core::Track>,
    args: sonic_core::DownloadBatchArgs,
) -> AppResult<String> {
    sonic_core::download_batch(host(&state), tracks, args).await
}

#[tauri::command]
fn cancel_download(state: tauri::State<'_, HostRef>, track_id: String) -> bool {
    state.registry().cancel_track(&track_id)
}

#[tauri::command]
fn cancel_batch(state: tauri::State<'_, HostRef>, track_ids: Vec<String>) -> u32 {
    let reg = state.registry();
    track_ids.iter().filter(|id| reg.cancel_track(id)).count() as u32
}

#[tauri::command]
async fn get_settings(
    state: tauri::State<'_, HostRef>,
) -> AppResult<sonic_core::settings::AppSettings> {
    sonic_core::settings::get_settings(host(&state)).await
}

#[tauri::command]
async fn set_download_folder(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    folder: String,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings = sonic_core::settings::set_download_folder(host(&state), folder).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
async fn set_youtube_cookies(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    cookies: Option<String>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings = sonic_core::settings::set_youtube_cookies(host(&state), cookies).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
async fn set_cookies_from_browser(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    browser: Option<String>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings = sonic_core::settings::set_cookies_from_browser(host(&state), browser).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
async fn set_download_concurrency(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    concurrency: Option<usize>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings =
        sonic_core::settings::set_download_concurrency(host(&state), concurrency).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
async fn set_ytdlp_clients(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    clients: Option<String>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings = sonic_core::settings::set_ytdlp_clients(host(&state), clients).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
fn get_network_status() -> sonic_core::NetworkStatus {
    sonic_core::network::current_network_status()
}

#[tauri::command]
async fn set_speed_limit_kbps(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    limit_kbps: Option<u64>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings = sonic_core::settings::set_speed_limit_kbps(host(&state), limit_kbps).await?;
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
async fn set_tray_behavior(
    app: tauri::AppHandle,
    state: tauri::State<'_, HostRef>,
    close_to_tray: Option<bool>,
    minimize_to_tray: Option<bool>,
) -> AppResult<sonic_core::settings::AppSettings> {
    let settings =
        sonic_core::settings::set_tray_behavior(host(&state), close_to_tray, minimize_to_tray)
            .await?;
    tray::set_behavior_flags(settings.close_to_tray, settings.minimize_to_tray);
    let _ = app.emit("settings-updated", &settings);
    Ok(settings)
}

#[tauri::command]
fn hide_to_tray(app: tauri::AppHandle) {
    tray::hide_main_window(&app);
}

#[tauri::command]
fn show_from_tray(app: tauri::AppHandle) {
    tray::show_main_window(&app);
}

#[tauri::command]
async fn discover_artist_catalog(
    state: tauri::State<'_, HostRef>,
    req: sonic_core::CatalogDiscoverRequest,
) -> AppResult<sonic_core::CatalogDiscoverResult> {
    sonic_core::discover_artist_catalog(host(&state), req).await
}

#[tauri::command]
async fn download_artist_catalog(
    state: tauri::State<'_, HostRef>,
    req: sonic_core::CatalogDownloadRequest,
) -> AppResult<sonic_core::CatalogDownloadResult> {
    sonic_core::download_artist_catalog(host(&state), req).await
}

#[tauri::command]
fn cancel_artist_catalog(state: tauri::State<'_, HostRef>) -> bool {
    sonic_core::cancel_artist_catalog(state.inner())
}

#[tauri::command]
async fn fix_artist_folder(
    state: tauri::State<'_, HostRef>,
    req: sonic_core::FixTagsRequest,
) -> AppResult<sonic_core::FixTagsResult> {
    sonic_core::fix_artist_folder(host(&state), req).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let runtime: HostRef = Arc::new(TauriHost::new(app.handle().clone()));
            app.manage(runtime.clone());
            sonic_core::logger::init(runtime.clone());
            sonic_core::logger::info(format!("SonicRipper {}", app.package_info().version));

            let sync_host = runtime.clone();
            if let Ok(persisted) =
                tauri::async_runtime::block_on(sonic_core::settings::load_settings(&runtime))
            {
                sonic_core::network::set_speed_limit_kbps(persisted.speed_limit_kbps);
                tray::set_behavior_flags(persisted.close_to_tray, persisted.minimize_to_tray);
            }

            let initial_network = sonic_core::network::current_network_status();
            if let Err(err) = tray::init_tray(app.handle(), &initial_network) {
                sonic_core::logger::warn(format!("[Tray] failed to initialize tray icon: {err}"));
            }

            let monitor_host = runtime.clone();
            tauri::async_runtime::spawn(async move {
                sonic_core::settings::sync_persisted_youtube_cookies(&sync_host).await;
                sonic_core::network::start_monitor(monitor_host);
            });

            std::panic::set_hook(Box::new(|info| {
                sonic_core::logger::error(info.to_string());
            }));
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if !tray::allow_exit() && tray::close_to_tray_enabled() {
                    api.prevent_close();
                    tray::hide_main_window(window.app_handle());
                }
            }
            tauri::WindowEvent::Resized(_)
                if tray::minimize_to_tray_enabled() && window.is_minimized().unwrap_or(false) =>
            {
                tray::hide_main_window(window.app_handle());
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            analyze,
            log_frontend,
            get_recent_logs,
            fetch_release_notes,
            download_track,
            download_batch,
            cancel_download,
            cancel_batch,
            get_settings,
            set_download_folder,
            set_youtube_cookies,
            set_cookies_from_browser,
            set_download_concurrency,
            set_ytdlp_clients,
            get_network_status,
            set_speed_limit_kbps,
            set_tray_behavior,
            hide_to_tray,
            show_from_tray,
            set_spotify_client_token_cmd,
            get_spotify_client_token_cmd,
            set_pathfinder_hash_cmd,
            get_pathfinder_hash_cmd,
            set_album_hash_cmd,
            get_album_hash_cmd,
            discover_artist_catalog,
            download_artist_catalog,
            cancel_artist_catalog,
            fix_artist_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
