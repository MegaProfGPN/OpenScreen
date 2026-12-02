pub mod capture;
pub mod mcp_bridge;
pub mod mcp_server;
pub mod models;
pub mod ocr;
pub mod redactor;
pub mod win32_apps;

use models::{
    default_rules, DetectedApp, EngineSnapshot, PreviewFrame, ProtectionRule, RedactionMode,
};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub struct AppState {
    pub live: Mutex<bool>,
    pub panic_blackout: Mutex<bool>,
    pub capture_bypass_enabled: Mutex<bool>,
    pub rules: Mutex<Vec<ProtectionRule>>,
    pub clean_bg_cache: Mutex<Option<Vec<u8>>>,
    pub last_latency_ms: Mutex<f32>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            live: Mutex::new(true),
            panic_blackout: Mutex::new(false),
            capture_bypass_enabled: Mutex::new(true),
            rules: Mutex::new(default_rules()),
            clean_bg_cache: Mutex::new(None),
            last_latency_ms: Mutex::new(4.2),
        }
    }
}

pub(crate) fn apply_bypass_to_main(app: &AppHandle, enabled: bool) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        // Sync Tauri's native content-protection state first
        let _ = window.set_content_protected(enabled);

        #[cfg(windows)]
        {
            let hwnd = window.hwnd().map_err(|e| e.to_string())?;
            win32_apps::set_window_capture_bypass(hwnd.0 as isize, enabled)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn build_snapshot(app: &AppHandle, state: &AppState) -> EngineSnapshot {
    let detected = win32_apps::enumerate_detected_apps(std::process::id());
    let live = *state.live.lock().unwrap();
    let panic_blackout = *state.panic_blackout.lock().unwrap();
    let capture_bypass_enabled = *state.capture_bypass_enabled.lock().unwrap();
    let rules = state.rules.lock().unwrap().clone();
    let ocr_latency_ms = *state.last_latency_ms.lock().unwrap();
    let safe_screen_open = app.get_webview_window("safe-screen").is_some();

    EngineSnapshot {
        live,
        panic_blackout,
        capture_bypass_enabled,
        safe_screen_open,
        fps: if live { 60.0 } else { 0.0 },
        ocr_latency_ms,
        rules,
        detected_apps: detected,
    }
}

pub(crate) fn open_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    if let Some(existing) = app.get_webview_window("safe-screen") {
        let _ = existing.set_focus();
        return Ok(true);
    }

    let window = WebviewWindowBuilder::new(
        app,
        "safe-screen",
        WebviewUrl::App("index.html?window=safe-screen".into()),
    )
    .title("OpenScreen Safe Screen")
    .inner_size(1280.0, 720.0)
    .min_inner_size(640.0, 360.0)
    .resizable(true)
    .decorations(true)
    .always_on_top(false)
    .build()
    .map_err(|e| e.to_string())?;

    // Explicitly ensure Safe Screen IS capturable by Zoom, OBS, Discord, and Google Meet.
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        let _ = win32_apps::set_window_capture_bypass(hwnd.0 as isize, false);
    }

    Ok(true)
}

pub(crate) fn close_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    if let Some(existing) = app.get_webview_window("safe-screen") {
        existing.close().map_err(|e| e.to_string())?;
    }
    Ok(false)
}

#[tauri::command]
fn get_snapshot(app: AppHandle, state: State<'_, AppState>) -> EngineSnapshot {
    build_snapshot(&app, &state)
}

#[tauri::command]
fn list_detected_apps() -> Vec<DetectedApp> {
    win32_apps::enumerate_detected_apps(std::process::id())
}

#[tauri::command]
fn set_capture_bypass(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    apply_bypass_to_main(&app, enabled)?;
    *state.capture_bypass_enabled.lock().unwrap() = enabled;
    let _ = app.emit("openscreen://bypass-changed", enabled);
    Ok(enabled)
}

#[tauri::command]
fn set_live(state: State<'_, AppState>, live: bool) -> bool {
    *state.live.lock().unwrap() = live;
    live
}

#[tauri::command]
fn set_panic_blackout(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> bool {
    *state.panic_blackout.lock().unwrap() = enabled;
    let _ = app.emit("openscreen://panic-changed", enabled);
    enabled
}

#[tauri::command]
fn toggle_rule(state: State<'_, AppState>, id: String) -> Vec<ProtectionRule> {
    let mut rules = state.rules.lock().unwrap();
    if let Some(rule) = rules.iter_mut().find(|r| r.id == id) {
        rule.enabled = !rule.enabled;
    }
    rules.clone()
}

#[tauri::command]
fn set_rule_mode(
    state: State<'_, AppState>,
    id: String,
    mode: RedactionMode,
) -> Vec<ProtectionRule> {
    let mut rules = state.rules.lock().unwrap();
    if let Some(rule) = rules.iter_mut().find(|r| r.id == id) {
        rule.mode = mode;
        rule.enabled = true;
    }
    rules.clone()
}

#[tauri::command]
fn upsert_rule(state: State<'_, AppState>, rule: ProtectionRule) -> Vec<ProtectionRule> {
    let mut rules = state.rules.lock().unwrap();
    if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
        *existing = rule;
    } else {
        rules.push(rule);
    }
    rules.clone()
}

#[tauri::command]
fn capture_safe_frame(
    state: State<'_, AppState>,
    audience_view: bool,
    max_width: Option<u32>,
) -> Option<PreviewFrame> {
    let rules = state.rules.lock().unwrap().clone();
    let live = *state.live.lock().unwrap();
    let panic_blackout = *state.panic_blackout.lock().unwrap();
    let detected = win32_apps::enumerate_detected_apps(std::process::id());
    let mut bg = state.clean_bg_cache.lock().unwrap();

    let frame = capture::capture_and_redact_frame(
        &rules,
        &detected,
        &mut bg,
        live,
        panic_blackout,
        audience_view,
        max_width.unwrap_or(960),
    );

    if let Some(ref f) = frame {
        *state.last_latency_ms.lock().unwrap() = f.latency_ms;
    }

    frame
}

#[tauri::command]
fn open_safe_screen(app: AppHandle) -> Result<bool, String> {
    open_safe_screen_inner(&app)
}

#[tauri::command]
fn close_safe_screen(app: AppHandle) -> Result<bool, String> {
    close_safe_screen_inner(&app)
}

#[tauri::command]
fn get_mcp_config_json() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string().replace('\\', "/"))
        .unwrap_or_else(|_| "openscreen.exe".into());

    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "openscreen": {
                "command": exe,
                "args": ["--mcp"]
            }
        }
    }))
    .unwrap_or_default()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyP) {
                        let state = app.state::<AppState>();
                        let mut panic = state.panic_blackout.lock().unwrap();
                        *panic = !*panic;
                        let _ = app.emit("openscreen://panic-changed", *panic);
                        let _ = app.emit("openscreen://state-changed", ());
                    } else if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyB) {
                        let state = app.state::<AppState>();
                        let next = {
                            let mut bypass = state.capture_bypass_enabled.lock().unwrap();
                            *bypass = !*bypass;
                            *bypass
                        };
                        let _ = apply_bypass_to_main(app, next);
                        let _ = app.emit("openscreen://bypass-changed", next);
                        let _ = app.emit("openscreen://state-changed", ());
                    }
                })
                .build(),
        )
        .setup(|app| {
            // Enable WDA_EXCLUDEFROMCAPTURE on OpenScreen's control flyout by default
            // so only the user sees the app during recording & screen sharing.
            let _ = apply_bypass_to_main(app.handle(), true);

            // Register global shortcuts:
            // - Ctrl + Shift + P -> Panic Blackout
            // - Ctrl + Shift + B -> Toggle Capture Bypass (ON/OFF)
            let panic_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
            let bypass_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
            let _ = app.global_shortcut().register(panic_shortcut);
            let _ = app.global_shortcut().register(bypass_shortcut);

            // Start strictly localhost IPC bridge for openscreen-mcp.exe
            mcp_bridge::start_bridge_server(app.handle().clone());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            list_detected_apps,
            set_capture_bypass,
            set_live,
            set_panic_blackout,
            toggle_rule,
            set_rule_mode,
            upsert_rule,
            capture_safe_frame,
            open_safe_screen,
            close_safe_screen,
            get_mcp_config_json,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenScreen");
}
