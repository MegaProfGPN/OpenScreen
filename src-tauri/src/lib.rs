pub mod capture;
mod commands;
pub mod mcp_bridge;
pub mod mcp_server;
pub mod models;
pub mod persistence;
pub mod redactor;
pub mod safe_screen_window;
mod shortcuts;
mod state;
mod tray;
pub mod win32_apps;

pub use shortcuts::parse_shortcut_string;
pub(crate) use shortcuts::{
    is_reserved_shortcut, set_freeze_enabled_inner, set_screen_freeze_inner,
    update_freeze_shortcut_inner,
};
pub(crate) use state::{
    build_snapshot, close_safe_screen_inner, lock_safe, merged_detected_apps,
    open_safe_screen_inner, persist_current_settings, render_native_safe_screen_frame,
    resume_from_tray, set_capture_bypass_inner, set_live_inner, set_panic_blackout_inner,
    settings_file_path, sync_main_capture_bypass,
};
pub use state::{AppState, BinaryPreviewCache, CachedFrame, FpsTracker, LatestRawAudienceFrame};

use models::{ProtectionRule, RuleCategory};
use persistence::{default_freeze_shortcut, load_settings_from_path};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Manager, PhysicalPosition, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .plugin(shortcuts::build_global_shortcut_plugin())
        .setup(|app| {
            let state = app.state::<AppState>();
            let persisted = settings_file_path(app.handle())
                .map(|p| load_settings_from_path(&p))
                .unwrap_or_default();

            let cleaned_rules: Vec<ProtectionRule> = persisted
                .rules
                .into_iter()
                .filter(|r| {
                    r.category != RuleCategory::Ocr
                        && r.category != RuleCategory::System
                        && (r.category == RuleCategory::App || r.enabled)
                })
                .collect();

            *lock_safe(&state.capture_bypass_enabled) = persisted.capture_bypass_enabled;
            *lock_safe(&state.always_on_top) = persisted.always_on_top;
            *lock_safe(&state.strategy) = persisted.strategy;
            *lock_safe(&state.cover_style) = persisted.cover_style;
            *lock_safe(&state.hide_notifications) = persisted.hide_notifications;
            *lock_safe(&state.rules) = cleaned_rules;

            let (freeze_sc, canonical_freeze) = parse_shortcut_string(&persisted.freeze_shortcut)
                .ok()
                .filter(|(sc, _)| is_reserved_shortcut(*sc).is_none())
                .unwrap_or_else(|| {
                    (
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyF),
                        default_freeze_shortcut(),
                    )
                });
            *lock_safe(&state.freeze_shortcut) = canonical_freeze;
            *lock_safe(&state.freeze_shortcut_parsed) = freeze_sc;

            let _ = sync_main_capture_bypass(app.handle(), &state);

            // Auto-open the unminimizable `OpenScreen Safe Screen` silently behind user windows
            // so Discord / OBS / all screen recorders can capture it right away!
            let _ = state.safe_screen.open_background(app.handle().clone());

            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_always_on_top(persisted.always_on_top);

                if let Ok(Some(monitor)) = main_win.primary_monitor() {
                    let m_pos = monitor.position();
                    let m_size = monitor.size();
                    let size = main_win.outer_size().ok();
                    let win_w = size.map(|s| s.width as i32).unwrap_or(940);
                    let win_h = size.map(|s| s.height as i32).unwrap_or(560);
                    let x = (m_pos.x + (m_size.width as i32 - win_w) / 2).max(m_pos.x + 16);
                    let y = (m_pos.y + (m_size.height as i32 - win_h) / 2).max(m_pos.y + 16);
                    let _ = main_win.set_position(PhysicalPosition::new(x, y));
                }

                let handle = app.handle().clone();
                let safe_screen_ctrl = Arc::clone(&state.safe_screen);
                let main_win_clone = main_win.clone();
                main_win.on_window_event(move |event| match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        let st = handle.state::<AppState>();
                        if !st.quitting.load(Ordering::SeqCst) {
                            // Hiding the controller preserves active protection (Live, Freeze, Blackout).
                            api.prevent_close();
                            let _ = main_win_clone.hide();
                        } else {
                            let _ = safe_screen_ctrl.close(&handle);
                            std::thread::sleep(Duration::from_millis(80));
                            handle.exit(0);
                        }
                    }
                    WindowEvent::Destroyed => {
                        let _ = safe_screen_ctrl.close(&handle);
                        std::thread::sleep(Duration::from_millis(80));
                        handle.exit(0);
                    }
                    _ => {}
                });
            }

            let _tray = tray::setup_tray_icon(app)?;

            let panic_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
            let bypass_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
            state.panic_shortcut_registered.store(
                app.global_shortcut().register(panic_shortcut).is_ok(),
                Ordering::Release,
            );
            state.bypass_shortcut_registered.store(
                app.global_shortcut().register(bypass_shortcut).is_ok(),
                Ordering::Release,
            );

            let armed = if persisted.freeze_enabled {
                app.global_shortcut().register(freeze_sc).is_ok()
            } else {
                false
            };
            *lock_safe(&state.freeze_enabled) = armed;

            mcp_bridge::start_bridge_server(app.handle().clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::list_detected_apps,
            commands::set_capture_bypass,
            commands::set_freeze_enabled,
            commands::set_freeze_recording,
            commands::set_screen_freeze,
            commands::set_freeze_shortcut,
            commands::set_always_on_top,
            commands::minimize_main_window,
            commands::toggle_maximize_main_window,
            commands::is_main_window_maximized,
            commands::set_live,
            commands::set_panic_blackout,
            commands::set_strategy,
            commands::set_cover_style,
            commands::set_hide_notifications,
            commands::toggle_rule,
            commands::set_rule_mode,
            commands::upsert_rule,
            commands::capture_safe_frame,
            commands::capture_safe_frame_binary,
            commands::open_safe_screen,
            commands::close_safe_screen,
            commands::get_mcp_config_json,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenScreen");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RedactionMode;
    use crate::state::should_hide_openscreen_from_audience;

    #[test]
    fn test_parse_shortcut_string_variants() {
        let (sc1, label1) = parse_shortcut_string("ctrl+shift+f").unwrap();
        assert_eq!(label1, "Ctrl+Shift+F");
        assert_eq!(
            sc1,
            Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyF)
        );

        let (sc2, label2) = parse_shortcut_string("F8").unwrap();
        assert_eq!(label2, "F8");
        assert_eq!(sc2, Shortcut::new(None, Code::F8));

        let (sc3, label3) = parse_shortcut_string("Alt + Space").unwrap();
        assert_eq!(label3, "Alt+Space");
        assert_eq!(sc3, Shortcut::new(Some(Modifiers::ALT), Code::Space));

        // Plain letter without modifier must be rejected
        assert!(parse_shortcut_string("F").is_err());
        assert!(parse_shortcut_string("").is_err());

        // Numpad operator shortcuts must round-trip cleanly (including legacy "Numpad+" format)
        for (input, expected_label, expected_code) in [
            ("Ctrl+NumpadAdd", "Ctrl+NumpadAdd", Code::NumpadAdd),
            ("Ctrl+Numpad+", "Ctrl+NumpadAdd", Code::NumpadAdd),
            (
                "Ctrl+NumpadSubtract",
                "Ctrl+NumpadSubtract",
                Code::NumpadSubtract,
            ),
            ("Ctrl+Numpad-", "Ctrl+NumpadSubtract", Code::NumpadSubtract),
            ("NumpadMultiply", "NumpadMultiply", Code::NumpadMultiply),
            ("Numpad*", "NumpadMultiply", Code::NumpadMultiply),
            ("NumpadDivide", "NumpadDivide", Code::NumpadDivide),
            ("Numpad/", "NumpadDivide", Code::NumpadDivide),
            ("NumpadDecimal", "NumpadDecimal", Code::NumpadDecimal),
            ("Numpad.", "NumpadDecimal", Code::NumpadDecimal),
            ("NumpadEnter", "NumpadEnter", Code::NumpadEnter),
        ] {
            let (sc, label) = parse_shortcut_string(input).expect(input);
            assert_eq!(label, expected_label);
            assert_eq!(sc.key, expected_code);
            let (sc_rt, label_rt) = parse_shortcut_string(&label).expect("roundtrip");
            assert_eq!(sc_rt, sc);
            assert_eq!(label_rt, label);
        }

        // Reserved shortcuts check
        let (panic_sc, _) = parse_shortcut_string("Ctrl+Shift+P").unwrap();
        let (bypass_sc, _) = parse_shortcut_string("Ctrl+Shift+B").unwrap();
        assert!(is_reserved_shortcut(panic_sc).is_some());
        assert!(is_reserved_shortcut(bypass_sc).is_some());
    }

    #[test]
    fn reopening_the_controller_keeps_emergency_protection() {
        let state = AppState::default();
        *lock_safe(&state.panic_blackout) = true;
        *lock_safe(&state.screen_frozen) = true;

        resume_from_tray(&state);
        assert!(*lock_safe(&state.live));
        assert!(*lock_safe(&state.panic_blackout));
        assert!(*lock_safe(&state.screen_frozen));
    }

    #[test]
    fn persist_failure_is_recorded_in_snapshot_and_cleared_on_success() {
        let state = AppState::default();
        let dir =
            std::env::temp_dir().join(format!("openscreen_persist_err_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Pointing target file path at an existing directory guarantees atomic rename fails.
        let bad_target = dir.join("blocked_as_dir");
        std::fs::create_dir_all(&bad_target).unwrap();
        assert!(crate::state::persist_settings_to_path(&state, &bad_target).is_err());
        let snap_err = crate::state::build_snapshot_with_detected(&state, vec![]);
        assert!(
            snap_err.persist_error.is_some(),
            "persist failure must be surfaced in EngineSnapshot"
        );

        let good_target = dir.join("settings.json");
        assert!(crate::state::persist_settings_to_path(&state, &good_target).is_ok());
        let snap_ok = crate::state::build_snapshot_with_detected(&state, vec![]);
        assert!(
            snap_ok.persist_error.is_none(),
            "successful save must clear persist_error"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_should_hide_openscreen_auto_activates_on_any_blur_cover_hide_rule() {
        let mut rule = ProtectionRule {
            id: "app-discord".into(),
            name: "Discord".into(),
            short_name: "Discord".into(),
            source_label: "Discord.exe".into(),
            match_process: Some("discord".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "discord".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Blur,
            pinned: false,
        };

        // Manual off, no rules -> not hidden
        assert!(!should_hide_openscreen_from_audience(false, true, &[]));

        // Manual off, live + Blur/Cover/Hide rule -> auto hidden!
        for mode in [
            RedactionMode::Blur,
            RedactionMode::Cover,
            RedactionMode::Hide,
        ] {
            rule.mode = mode;
            assert!(should_hide_openscreen_from_audience(
                false,
                true,
                &[rule.clone()]
            ));
        }

        // Paused (Pass-Through) with manual off -> not auto hidden
        assert!(!should_hide_openscreen_from_audience(
            false,
            false,
            &[rule.clone()]
        ));

        // Manual ON -> always hidden even when paused or no rules
        assert!(should_hide_openscreen_from_audience(true, false, &[]));
    }
}
