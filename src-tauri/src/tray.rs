use std::sync::atomic::{AtomicBool, Ordering};

use sonic_core::{HostRef, NetworkStatus};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent, TrayIconId};
use tauri::{AppHandle, Emitter, Manager, Wry};

pub const TRAY_ID: &str = "main-tray";

static ALLOW_EXIT: AtomicBool = AtomicBool::new(false);
static CLOSE_TO_TRAY: AtomicBool = AtomicBool::new(true);
static MINIMIZE_TO_TRAY: AtomicBool = AtomicBool::new(false);

const LIMIT_PRESETS: &[(&str, Option<u64>, &str)] = &[
    ("tray_limit_unlimited", None, "Unlimited"),
    ("tray_limit_256", Some(256), "256 KB/s"),
    ("tray_limit_512", Some(512), "512 KB/s"),
    ("tray_limit_1024", Some(1024), "1 MB/s"),
    ("tray_limit_2048", Some(2048), "2 MB/s"),
    ("tray_limit_5120", Some(5120), "5 MB/s"),
    ("tray_limit_10240", Some(10240), "10 MB/s"),
];

pub struct TrayState {
    toggle_item: MenuItem<Wry>,
    speed_item: MenuItem<Wry>,
    limit_presets: Vec<(Option<u64>, CheckMenuItem<Wry>)>,
    limit_custom: CheckMenuItem<Wry>,
    tray_id: TrayIconId,
}

pub fn allow_exit() -> bool {
    ALLOW_EXIT.load(Ordering::SeqCst)
}

pub fn close_to_tray_enabled() -> bool {
    CLOSE_TO_TRAY.load(Ordering::Relaxed)
}

pub fn minimize_to_tray_enabled() -> bool {
    MINIMIZE_TO_TRAY.load(Ordering::Relaxed)
}

pub fn set_behavior_flags(close_to_tray: Option<bool>, minimize_to_tray: Option<bool>) {
    CLOSE_TO_TRAY.store(close_to_tray.unwrap_or(true), Ordering::Relaxed);
    MINIMIZE_TO_TRAY.store(minimize_to_tray.unwrap_or(false), Ordering::Relaxed);
}

pub fn format_speed(bytes_per_sec: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let bps = bytes_per_sec as f64;
    if bps >= GB {
        format!("{:.2} GB/s", bps / GB)
    } else if bps >= MB {
        format!("{:.2} MB/s", bps / MB)
    } else if bps >= KB {
        format!("{:.0} KB/s", bps / KB)
    } else {
        format!("{bytes_per_sec} B/s")
    }
}

pub fn format_limit_kbps(kbps: u64) -> String {
    if kbps >= 1024 && kbps.is_multiple_of(1024) {
        format!("{} MB/s", kbps / 1024)
    } else if kbps >= 1024 {
        format!("{:.1} MB/s", kbps as f64 / 1024.0)
    } else {
        format!("{kbps} KB/s")
    }
}

pub fn show_main_window(app: &AppHandle<Wry>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    sync_window_toggle_label(app, true);
}

pub fn hide_main_window(app: &AppHandle<Wry>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    sync_window_toggle_label(app, false);
}

pub fn toggle_main_window(app: &AppHandle<Wry>) {
    let should_hide = app
        .get_webview_window("main")
        .map(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false))
        .unwrap_or(false);

    if should_hide {
        hide_main_window(app);
    } else {
        show_main_window(app);
    }
}

pub fn sync_window_toggle_label(app: &AppHandle<Wry>, visible: bool) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(state) = app_handle.try_state::<TrayState>() {
            let label = if visible {
                "Hide to Tray"
            } else {
                "Show SonicRipper"
            };
            let _ = state.toggle_item.set_text(label);
        }
    });
}

static LAST_TRAY_STATUS: std::sync::Mutex<Option<NetworkStatus>> = std::sync::Mutex::new(None);

pub fn sync_network_status(app: &AppHandle<Wry>, status: NetworkStatus) {
    let limit_changed = {
        let mut last = LAST_TRAY_STATUS.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_ref() == Some(&status) {
            return;
        }
        let changed = last
            .as_ref()
            .map(|prev| prev.limit_kbps != status.limit_kbps)
            .unwrap_or(true);
        *last = Some(status.clone());
        changed
    };

    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(state) = app_handle.try_state::<TrayState>() else {
            return;
        };

        let speed_part = if status.bytes_per_sec > 0 || status.active_downloads > 0 {
            format!("↓ {}", format_speed(status.bytes_per_sec))
        } else {
            "Idle".to_string()
        };
        let cap_part = status
            .limit_kbps
            .map(|k| format!(" · Cap {}", format_limit_kbps(k)))
            .unwrap_or_else(|| " · Unlimited".to_string());
        let menu_text = format!("Speed: {speed_part}{cap_part}");
        let _ = state.speed_item.set_text(menu_text);

        if limit_changed {
            let mut matched_preset = false;
            for (preset_limit, item) in &state.limit_presets {
                let is_match = *preset_limit == status.limit_kbps;
                if is_match {
                    matched_preset = true;
                }
                let _ = item.set_checked(is_match);
            }

            if let Some(custom_kbps) = status.limit_kbps.filter(|_| !matched_preset) {
                let _ = state
                    .limit_custom
                    .set_text(format!("Custom ({})", format_limit_kbps(custom_kbps)));
                let _ = state.limit_custom.set_checked(true);
            } else {
                let _ = state.limit_custom.set_text("Custom (Set in App)");
                let _ = state.limit_custom.set_checked(false);
            }
        }

        if let Some(tray) = app_handle.tray_by_id(&state.tray_id) {
            let tooltip = if status.bytes_per_sec > 0 || status.active_downloads > 0 {
                format!("SonicRipper — {speed_part}{cap_part}")
            } else if let Some(limit) = status.limit_kbps {
                format!("SonicRipper — Idle (Cap {})", format_limit_kbps(limit))
            } else {
                "SonicRipper — Idle".to_string()
            };
            let _ = tray.set_tooltip(Some(tooltip));
        }
    });
}

pub fn init_tray(app: &AppHandle<Wry>, initial_status: &NetworkStatus) -> tauri::Result<()> {
    let toggle_item = MenuItem::with_id(
        app,
        "tray_toggle_window",
        "Hide to Tray",
        true,
        None::<&str>,
    )?;
    let speed_item = MenuItem::with_id(
        app,
        "tray_speed_info",
        "Speed: Idle · Unlimited",
        false,
        None::<&str>,
    )?;

    let mut limit_presets = Vec::with_capacity(LIMIT_PRESETS.len());
    for &(id, value, label) in LIMIT_PRESETS {
        let checked = value == initial_status.limit_kbps;
        let item = CheckMenuItem::with_id(app, id, label, true, checked, None::<&str>)?;
        limit_presets.push((value, item));
    }
    let limit_custom = CheckMenuItem::with_id(
        app,
        "tray_limit_custom",
        "Custom (Set in App)",
        false,
        false,
        None::<&str>,
    )?;

    let mut limit_refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = limit_presets
        .iter()
        .map(|(_, item)| item as &dyn tauri::menu::IsMenuItem<Wry>)
        .collect();
    let custom_sep = PredefinedMenuItem::separator(app)?;
    limit_refs.push(&custom_sep);
    limit_refs.push(&limit_custom);

    let limit_submenu = Submenu::with_items(app, "Speed Limit", true, &limit_refs)?;

    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray_quit", "Quit SonicRipper", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle_item,
            &speed_item,
            &sep1,
            &limit_submenu,
            &sep2,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("SonicRipper — Idle")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if id == "tray_toggle_window" {
                toggle_main_window(app);
                return;
            }
            if id == "tray_quit" {
                ALLOW_EXIT.store(true, Ordering::SeqCst);
                if let Some(host_state) = app.try_state::<HostRef>() {
                    let host = host_state.inner();
                    sonic_core::cancel_artist_catalog(host);
                    host.registry().cancel_all();
                }
                app.exit(0);
                return;
            }
            if let Some((_, limit, _)) = LIMIT_PRESETS.iter().find(|(pid, _, _)| *pid == id) {
                let target_limit = *limit;
                let app_handle = app.clone();
                if let Some(host_state) = app.try_state::<HostRef>() {
                    let host = host_state.inner().clone();
                    tauri::async_runtime::spawn(async move {
                        if let Ok(settings) =
                            sonic_core::settings::set_speed_limit_kbps(host, target_limit).await
                        {
                            let _ = app_handle.emit("settings-updated", &settings);
                        }
                    });
                }
            }
        })
        .on_tray_icon_event(|tray, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                toggle_main_window(tray.app_handle());
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;

    app.manage(TrayState {
        toggle_item,
        speed_item,
        limit_presets,
        limit_custom,
        tray_id: TrayIconId::new(TRAY_ID),
    });

    sync_network_status(app, initial_status.clone());
    Ok(())
}
