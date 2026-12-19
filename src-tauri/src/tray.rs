use crate::models::ProtectionStrategy;
use crate::shortcuts::toggle_screen_freeze_inner;
use crate::state::{
    lock_safe, persist_current_settings, resume_from_tray, set_live_inner,
    set_panic_blackout_inner, sync_main_capture_bypass, AppState,
};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{App, Emitter, Manager};

pub(crate) fn setup_tray_icon(app: &App) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let open_item = MenuItem::with_id(app, "open", "Open OpenScreen", true, None::<&str>)?;
    let toggle_item = MenuItem::with_id(
        app,
        "toggle_live",
        "Toggle Protection (Live / Pass-Through)",
        true,
        None::<&str>,
    )?;
    let freeze_item = MenuItem::with_id(
        app,
        "toggle_freeze",
        "Toggle Freeze Screen",
        true,
        None::<&str>,
    )?;
    let blackout_item = MenuItem::with_id(
        app,
        "toggle_blackout",
        "Toggle Panic Blackout",
        true,
        None::<&str>,
    )?;
    let strategy_item = MenuItem::with_id(
        app,
        "toggle_strategy",
        "Switch Mode (Hide Selected / Show Only)",
        true,
        None::<&str>,
    )?;
    let toast_item = MenuItem::with_id(
        app,
        "toggle_notifications",
        "Toggle Notification Auto-Shield",
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit OpenScreen", true, None::<&str>)?;
    let tray_menu = Menu::with_items(
        app,
        &[
            &open_item,
            &toggle_item,
            &freeze_item,
            &blackout_item,
            &strategy_item,
            &toast_item,
            &quit_item,
        ],
    )?;

    let mut tray_builder = TrayIconBuilder::new()
        .menu(&tray_menu)
        .tooltip("OpenScreen — Click to open, right-click for Quick Controls")
        .show_menu_on_left_click(false)
        .on_menu_event(|app_handle, event| match event.id().as_ref() {
            "open" => {
                let st = app_handle.state::<AppState>();
                resume_from_tray(&st);
                if !st.safe_screen.is_open() {
                    let _ = st.safe_screen.open_background(app_handle.clone());
                }
                if let Some(win) = app_handle.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                let _ = sync_main_capture_bypass(app_handle, &st);
                let _ = app_handle.emit("openscreen://state-changed", ());
            }
            "toggle_live" => {
                let st = app_handle.state::<AppState>();
                let next_live = !*lock_safe(&st.live);
                let _ = set_live_inner(app_handle, &st, next_live);
            }
            "toggle_freeze" => {
                let handle = app_handle.clone();
                std::thread::spawn(move || {
                    let st = handle.state::<AppState>();
                    let _ = toggle_screen_freeze_inner(&handle, &st, false);
                });
            }
            "toggle_blackout" => {
                let st = app_handle.state::<AppState>();
                let next = !*lock_safe(&st.panic_blackout);
                let _ = set_panic_blackout_inner(app_handle, &st, next);
            }
            "toggle_strategy" => {
                let st = app_handle.state::<AppState>();
                let next = match *lock_safe(&st.strategy) {
                    ProtectionStrategy::Blacklist => ProtectionStrategy::Allowlist,
                    ProtectionStrategy::Allowlist => ProtectionStrategy::Blacklist,
                };
                *lock_safe(&st.strategy) = next;
                let _ = sync_main_capture_bypass(app_handle, &st);
                st.invalidate_clean_background();
                st.invalidate_frame_caches();
                persist_current_settings(app_handle, &st);
                let _ = app_handle.emit("openscreen://state-changed", ());
            }
            "toggle_notifications" => {
                let st = app_handle.state::<AppState>();
                let next = {
                    let mut guard = lock_safe(&st.hide_notifications);
                    *guard = !*guard;
                    *guard
                };
                let _ = next;
                st.invalidate_clean_background();
                st.invalidate_frame_caches();
                persist_current_settings(app_handle, &st);
                let _ = app_handle.emit("openscreen://state-changed", ());
            }
            "quit" => {
                let st = app_handle.state::<AppState>();
                st.quitting.store(true, Ordering::SeqCst);
                let _ = st.safe_screen.close(app_handle);
                std::thread::sleep(Duration::from_millis(80));
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app_handle = tray.app_handle();
                let st = app_handle.state::<AppState>();
                resume_from_tray(&st);
                if !st.safe_screen.is_open() {
                    let _ = st.safe_screen.open_background(app_handle.clone());
                }
                if let Some(win) = app_handle.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                let _ = sync_main_capture_bypass(app_handle, &st);
                let _ = app_handle.emit("openscreen://state-changed", ());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        tray_builder = tray_builder.icon(icon);
    }
    let tray = tray_builder.build(app)?;
    Ok(tray)
}
