pub mod capture;
pub mod desktop_overlay;
pub mod mcp_bridge;
pub mod mcp_server;
pub mod models;
pub mod ocr;
pub mod persistence;
pub mod redactor;
pub mod safe_screen_window;
pub mod win32_apps;

use capture::{FrozenState, OcrCache};
use desktop_overlay::{OverlayConfig, OverlayController};
use models::{
    default_rules, DetectedApp, EngineSnapshot, PreviewFrame, ProtectionRule, RedactionMode,
    RuleCategory, ShareMode,
};
use persistence::{
    default_freeze_shortcut, load_settings_from_path, save_settings_to_path, PersistedSettings,
};
use redactor::CleanBackground;
use safe_screen_window::SafeScreenHandle;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

fn lock_safe<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct CachedFrame {
    pub captured_at: Instant,
    pub max_width: u32,
    pub frame: PreviewFrame,
}

#[derive(Default)]
pub struct FpsTracker {
    pub last_tick: Option<Instant>,
    pub smoothed_fps: f32,
}

pub struct AppState {
    pub live: Mutex<bool>,
    pub share_mode: Mutex<ShareMode>,
    pub panic_blackout: Mutex<bool>,
    /// Master switch: whether the Freeze custom keybind feature is armed in Windows.
    /// Pressing the custom keybind NEVER turns this toggle off — it only flips `screen_frozen`.
    pub freeze_enabled: Mutex<bool>,
    /// True while the user is actively recording a new Freeze shortcut in the UI.
    pub freeze_recording: Mutex<bool>,
    /// Active frozen state toggled by pressing the custom keybind while `freeze_enabled == true`.
    pub screen_frozen: Mutex<bool>,
    pub freeze_shortcut: Mutex<String>,
    pub freeze_shortcut_parsed: Mutex<Shortcut>,
    pub capture_bypass_enabled: Mutex<bool>,
    pub always_on_top: Mutex<bool>,
    pub rules: Mutex<Vec<ProtectionRule>>,
    pub safe_screen: Arc<SafeScreenHandle>,
    pub overlay: Arc<OverlayController>,
    pub clean_bg: Arc<Mutex<CleanBackground>>,
    pub ocr_cache: Arc<Mutex<OcrCache>>,
    pub cached_audience_frame: Arc<Mutex<Option<CachedFrame>>>,
    pub cached_local_frame: Arc<Mutex<Option<CachedFrame>>>,
    pub frozen_state: Arc<Mutex<Option<FrozenState>>>,
    pub fps_tracker: Arc<Mutex<FpsTracker>>,
    pub last_latency_ms: Arc<Mutex<f32>>,
}

impl AppState {
    pub(crate) fn invalidate_frame_caches(&self) {
        *lock_safe(&self.cached_audience_frame) = None;
        *lock_safe(&self.cached_local_frame) = None;
    }

    pub(crate) fn sync_overlay(&self) {
        let cfg = OverlayConfig {
            live: *lock_safe(&self.live),
            share_mode: *lock_safe(&self.share_mode),
            panic_blackout: *lock_safe(&self.panic_blackout),
            rules: lock_safe(&self.rules).clone(),
        };
        self.overlay.update(cfg);
    }
}

impl Default for AppState {
    fn default() -> Self {
        let initial_rules = default_rules();
        let default_sc_str = default_freeze_shortcut();
        let default_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyF);
        let overlay = OverlayController::new(OverlayConfig {
            live: true,
            share_mode: ShareMode::SafeScreen,
            panic_blackout: false,
            rules: initial_rules.clone(),
        });
        Self {
            live: Mutex::new(true),
            share_mode: Mutex::new(ShareMode::SafeScreen),
            panic_blackout: Mutex::new(false),
            freeze_enabled: Mutex::new(false),
            freeze_recording: Mutex::new(false),
            screen_frozen: Mutex::new(false),
            freeze_shortcut: Mutex::new(default_sc_str),
            freeze_shortcut_parsed: Mutex::new(default_sc),
            capture_bypass_enabled: Mutex::new(true),
            always_on_top: Mutex::new(true),
            rules: Mutex::new(initial_rules),
            safe_screen: SafeScreenHandle::new(),
            overlay,
            clean_bg: Arc::new(Mutex::new(CleanBackground::default())),
            ocr_cache: Arc::new(Mutex::new(OcrCache::default())),
            cached_audience_frame: Arc::new(Mutex::new(None)),
            cached_local_frame: Arc::new(Mutex::new(None)),
            frozen_state: Arc::new(Mutex::new(None)),
            fps_tracker: Arc::new(Mutex::new(FpsTracker::default())),
            last_latency_ms: Arc::new(Mutex::new(0.0)),
        }
    }
}

/// Parses a human-readable global shortcut (e.g. `"Ctrl+Shift+F"`, `"Ctrl+Z"`, `"F8"`)
/// into a `(Shortcut, canonical_label)` pair.
pub fn parse_shortcut_string(spec: &str) -> Result<(Shortcut, String), String> {
    let parts: Vec<&str> = spec
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Keybind cannot be empty".into());
    }

    let mut mods = Modifiers::empty();
    let mut has_ctrl = false;
    let mut has_shift = false;
    let mut has_alt = false;
    let mut has_super = false;
    let mut key_token: Option<&str> = None;

    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => {
                mods |= Modifiers::CONTROL;
                has_ctrl = true;
            }
            "shift" => {
                mods |= Modifiers::SHIFT;
                has_shift = true;
            }
            "alt" | "option" => {
                mods |= Modifiers::ALT;
                has_alt = true;
            }
            "super" | "win" | "meta" | "cmd" | "command" => {
                mods |= Modifiers::SUPER;
                has_super = true;
            }
            _ => {
                if key_token.is_some() {
                    return Err("Keybind must contain only one main key".into());
                }
                key_token = Some(part);
            }
        }
    }

    let raw_key =
        key_token.ok_or_else(|| "Keybind must include a key (e.g. F, F8, Space)".to_string())?;
    let (code, key_label, is_function_like) = parse_key_code(raw_key)?;

    if mods.is_empty() && !is_function_like {
        return Err("Include Ctrl, Alt, or Shift (or use a Function/Numpad key like F8)".into());
    }

    let mut label_parts: Vec<&str> = Vec::new();
    if has_ctrl {
        label_parts.push("Ctrl");
    }
    if has_alt {
        label_parts.push("Alt");
    }
    if has_shift {
        label_parts.push("Shift");
    }
    if has_super {
        label_parts.push("Super");
    }
    label_parts.push(key_label);

    let shortcut = Shortcut::new(if mods.is_empty() { None } else { Some(mods) }, code);
    Ok((shortcut, label_parts.join("+")))
}

fn parse_key_code(token: &str) -> Result<(Code, &'static str, bool), String> {
    let upper = token.trim().to_ascii_uppercase();
    let normalized = upper
        .strip_prefix("KEY")
        .or_else(|| upper.strip_prefix("DIGIT"))
        .unwrap_or(&upper);

    let res = match normalized {
        "A" => (Code::KeyA, "A", false),
        "B" => (Code::KeyB, "B", false),
        "C" => (Code::KeyC, "C", false),
        "D" => (Code::KeyD, "D", false),
        "E" => (Code::KeyE, "E", false),
        "F" => (Code::KeyF, "F", false),
        "G" => (Code::KeyG, "G", false),
        "H" => (Code::KeyH, "H", false),
        "I" => (Code::KeyI, "I", false),
        "J" => (Code::KeyJ, "J", false),
        "K" => (Code::KeyK, "K", false),
        "L" => (Code::KeyL, "L", false),
        "M" => (Code::KeyM, "M", false),
        "N" => (Code::KeyN, "N", false),
        "O" => (Code::KeyO, "O", false),
        "P" => (Code::KeyP, "P", false),
        "Q" => (Code::KeyQ, "Q", false),
        "R" => (Code::KeyR, "R", false),
        "S" => (Code::KeyS, "S", false),
        "T" => (Code::KeyT, "T", false),
        "U" => (Code::KeyU, "U", false),
        "V" => (Code::KeyV, "V", false),
        "W" => (Code::KeyW, "W", false),
        "X" => (Code::KeyX, "X", false),
        "Y" => (Code::KeyY, "Y", false),
        "Z" => (Code::KeyZ, "Z", false),
        "0" => (Code::Digit0, "0", false),
        "1" => (Code::Digit1, "1", false),
        "2" => (Code::Digit2, "2", false),
        "3" => (Code::Digit3, "3", false),
        "4" => (Code::Digit4, "4", false),
        "5" => (Code::Digit5, "5", false),
        "6" => (Code::Digit6, "6", false),
        "7" => (Code::Digit7, "7", false),
        "8" => (Code::Digit8, "8", false),
        "9" => (Code::Digit9, "9", false),
        "F1" => (Code::F1, "F1", true),
        "F2" => (Code::F2, "F2", true),
        "F3" => (Code::F3, "F3", true),
        "F4" => (Code::F4, "F4", true),
        "F5" => (Code::F5, "F5", true),
        "F6" => (Code::F6, "F6", true),
        "F7" => (Code::F7, "F7", true),
        "F8" => (Code::F8, "F8", true),
        "F9" => (Code::F9, "F9", true),
        "F10" => (Code::F10, "F10", true),
        "F11" => (Code::F11, "F11", true),
        "F12" => (Code::F12, "F12", true),
        "SPACE" | " " => (Code::Space, "Space", false),
        "TAB" => (Code::Tab, "Tab", false),
        "ENTER" | "RETURN" => (Code::Enter, "Enter", false),
        "BACKQUOTE" | "`" | "~" => (Code::Backquote, "`", false),
        "MINUS" | "-" => (Code::Minus, "-", false),
        "EQUAL" | "=" => (Code::Equal, "=", false),
        "BRACKETLEFT" | "[" => (Code::BracketLeft, "[", false),
        "BRACKETRIGHT" | "]" => (Code::BracketRight, "]", false),
        "BACKSLASH" | "\\" => (Code::Backslash, "\\", false),
        "SEMICOLON" | ";" => (Code::Semicolon, ";", false),
        "QUOTE" | "'" => (Code::Quote, "'", false),
        "COMMA" | "," => (Code::Comma, ",", false),
        "PERIOD" | "." => (Code::Period, ".", false),
        "SLASH" | "/" => (Code::Slash, "/", false),
        "INSERT" => (Code::Insert, "Insert", true),
        "DELETE" => (Code::Delete, "Delete", true),
        "HOME" => (Code::Home, "Home", true),
        "END" => (Code::End, "End", true),
        "PAGEUP" => (Code::PageUp, "PageUp", true),
        "PAGEDOWN" => (Code::PageDown, "PageDown", true),
        "PAUSE" => (Code::Pause, "Pause", true),
        "SCROLLLOCK" => (Code::ScrollLock, "ScrollLock", true),
        "NUMPAD0" => (Code::Numpad0, "Numpad0", true),
        "NUMPAD1" => (Code::Numpad1, "Numpad1", true),
        "NUMPAD2" => (Code::Numpad2, "Numpad2", true),
        "NUMPAD3" => (Code::Numpad3, "Numpad3", true),
        "NUMPAD4" => (Code::Numpad4, "Numpad4", true),
        "NUMPAD5" => (Code::Numpad5, "Numpad5", true),
        "NUMPAD6" => (Code::Numpad6, "Numpad6", true),
        "NUMPAD7" => (Code::Numpad7, "Numpad7", true),
        "NUMPAD8" => (Code::Numpad8, "Numpad8", true),
        "NUMPAD9" => (Code::Numpad9, "Numpad9", true),
        "NUMPADADD" => (Code::NumpadAdd, "Numpad+", true),
        "NUMPADSUBTRACT" => (Code::NumpadSubtract, "Numpad-", true),
        "NUMPADMULTIPLY" => (Code::NumpadMultiply, "Numpad*", true),
        "NUMPADDIVIDE" => (Code::NumpadDivide, "Numpad/", true),
        "NUMPADDECIMAL" => (Code::NumpadDecimal, "Numpad.", true),
        "UP" | "ARROWUP" => (Code::ArrowUp, "Up", false),
        "DOWN" | "ARROWDOWN" => (Code::ArrowDown, "Down", false),
        "LEFT" | "ARROWLEFT" => (Code::ArrowLeft, "Left", false),
        "RIGHT" | "ARROWRIGHT" => (Code::ArrowRight, "Right", false),
        other => return Err(format!("Unsupported key: {other}")),
    };
    Ok(res)
}

fn settings_file_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("settings.json"))
}

pub(crate) fn persist_current_settings(app: &AppHandle, state: &AppState) {
    let Some(path) = settings_file_path(app) else {
        return;
    };
    let settings = PersistedSettings {
        capture_bypass_enabled: *lock_safe(&state.capture_bypass_enabled),
        always_on_top: *lock_safe(&state.always_on_top),
        share_mode: *lock_safe(&state.share_mode),
        freeze_enabled: *lock_safe(&state.freeze_enabled),
        freeze_shortcut: lock_safe(&state.freeze_shortcut).clone(),
        rules: lock_safe(&state.rules).clone(),
    };
    let _ = save_settings_to_path(&path, &settings);
}

pub(crate) fn apply_bypass_to_main(app: &AppHandle, enabled: bool) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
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

pub(crate) fn merged_detected_apps(state: &AppState) -> Vec<DetectedApp> {
    let mut apps = win32_apps::enumerate_detected_apps(std::process::id());
    for hidden in state.overlay.hidden_apps_snapshot() {
        if !apps.iter().any(|a| a.hwnd == hidden.hwnd) {
            apps.push(hidden);
        }
    }
    apps
}

pub(crate) fn build_snapshot(state: &AppState) -> EngineSnapshot {
    let detected = merged_detected_apps(state);
    let live = *lock_safe(&state.live);
    let share_mode = *lock_safe(&state.share_mode);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let freeze_enabled = *lock_safe(&state.freeze_enabled);
    let screen_frozen = *lock_safe(&state.screen_frozen);
    let freeze_shortcut = lock_safe(&state.freeze_shortcut).clone();
    let capture_bypass_enabled = *lock_safe(&state.capture_bypass_enabled);
    let always_on_top = *lock_safe(&state.always_on_top);
    let rules = lock_safe(&state.rules).clone();
    let ocr_latency_ms = *lock_safe(&state.last_latency_ms);
    let safe_screen_open = state.safe_screen.is_open();
    let safe_screen_minimized = state.safe_screen.is_minimized();
    let safe_screen_renderer = state.safe_screen.renderer_name();
    let fps = if live {
        let tracked = lock_safe(&state.fps_tracker).smoothed_fps;
        if tracked > 0.5 {
            tracked
        } else {
            10.0
        }
    } else {
        0.0
    };

    EngineSnapshot {
        live,
        share_mode,
        panic_blackout,
        freeze_enabled,
        screen_frozen,
        freeze_shortcut,
        capture_bypass_enabled,
        always_on_top,
        safe_screen_open,
        safe_screen_minimized,
        safe_screen_renderer,
        fps,
        ocr_latency_ms,
        rules,
        detected_apps: detected,
    }
}

pub(crate) fn set_share_mode_inner(
    app: &AppHandle,
    state: &AppState,
    mode: ShareMode,
) -> ShareMode {
    *lock_safe(&state.share_mode) = mode;
    if mode == ShareMode::EntireScreen && state.safe_screen.is_open() {
        let _ = state.safe_screen.close(app);
    }
    state.sync_overlay();
    state.invalidate_frame_caches();
    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    mode
}

/// Renders one fresh audience frame (or live-clock-patched frozen frame) directly for the
/// native Win32 `OpenScreen Safe Screen` window, and updates `cached_audience_frame` for the PIP flyout.
/// When frozen, returns `Some` ONLY once per second when the taskbar clock ticks (16x lower CPU!).
pub(crate) fn render_native_safe_screen_frame(app: &AppHandle) -> Option<(Vec<u8>, u32, u32)> {
    let state = app.state::<AppState>();
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen {
        let mut guard = lock_safe(&state.frozen_state);
        if let Some(ref mut frozen) = *guard {
            let (preview, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
            if !changed {
                return None;
            }
            let bgra = capture::rgba_to_bgra(&frozen.rgba);
            let w = frozen.width;
            let h = frozen.height;
            *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                captured_at: Instant::now(),
                max_width: 1280,
                frame: preview,
            });
            return Some((bgra, w, h));
        }
    }

    let rules = lock_safe(&state.rules).clone();
    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
    let detected = win32_apps::enumerate_detected_apps(std::process::id());
    let taskbar_rect = win32_apps::get_taskbar_rect();
    let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();

    let mut bg = lock_safe(&state.clean_bg);
    let mut ocr = lock_safe(&state.ocr_cache);
    let req = capture::CaptureRequest {
        rules: &rules,
        detected_apps: &detected,
        safe_screen_visible_rects: &safe_screen_visible,
        taskbar_rect,
        taskbar_clock_rect,
        live,
        panic_blackout,
        audience_view: true,
        max_width: 1280,
    };

    let (preview, fs) = capture::capture_and_redact_with_frozen_state(&req, &mut bg, &mut ocr)?;
    let bgra = capture::rgba_to_bgra(&fs.rgba);
    let w = fs.width;
    let h = fs.height;

    *lock_safe(&state.last_latency_ms) = preview.latency_ms;
    let now = Instant::now();
    {
        let mut tracker = lock_safe(&state.fps_tracker);
        if let Some(prev) = tracker.last_tick {
            let dt = now.duration_since(prev).as_secs_f32();
            if dt > 0.005 && dt < 2.0 {
                let inst_fps = 1.0 / dt;
                tracker.smoothed_fps = if tracker.smoothed_fps <= 0.1 {
                    inst_fps
                } else {
                    tracker.smoothed_fps * 0.7 + inst_fps * 0.3
                };
            }
        }
        tracker.last_tick = Some(now);
    }

    if live && !panic_blackout && screen_frozen {
        *lock_safe(&state.frozen_state) = Some(fs);
    }

    *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
        captured_at: now,
        max_width: 1280,
        frame: preview,
    });

    Some((bgra, w, h))
}

/// Arms or disarms the Freeze Safe Screen & cursor feature toggle in Windows.
/// - `enabled = true`: registers the custom keybind globally so pressing it toggles FROZEN <-> LIVE
///   while the Toggle itself stays ON.
/// - `enabled = false`: unregisters the custom keybind (restoring normal keys like Ctrl+Z) and
///   unfreezes the screen if it was frozen.
pub(crate) fn set_freeze_enabled_inner(
    app: &AppHandle,
    state: &AppState,
    enabled: bool,
) -> Result<bool, String> {
    let sc = *lock_safe(&state.freeze_shortcut_parsed);
    let recording = *lock_safe(&state.freeze_recording);
    if enabled {
        if !recording {
            let _ = app.global_shortcut().unregister(sc);
            app.global_shortcut()
                .register(sc)
                .map_err(|e| format!("Could not activate Freeze keybind: {e}"))?;
        }
        *lock_safe(&state.freeze_enabled) = true;
    } else {
        let _ = app.global_shortcut().unregister(sc);
        *lock_safe(&state.freeze_enabled) = false;
        if *lock_safe(&state.screen_frozen) {
            let _ = set_screen_freeze_inner(app, state, false);
        }
    }

    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(enabled)
}

/// Locks or releases the active frozen frame (triggered by pressing the custom keybind while
/// `freeze_enabled == true`, or directly via MCP). Does NOT turn off `freeze_enabled`.
pub(crate) fn set_screen_freeze_inner(app: &AppHandle, state: &AppState, frozen: bool) -> bool {
    if frozen {
        let rules = lock_safe(&state.rules).clone();
        let live = *lock_safe(&state.live);
        let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let mut bg = lock_safe(&state.clean_bg);
        let mut ocr = lock_safe(&state.ocr_cache);
        let req = capture::CaptureRequest {
            rules: &rules,
            detected_apps: &detected,
            safe_screen_visible_rects: &safe_screen_visible,
            taskbar_rect,
            taskbar_clock_rect,
            live,
            // Always capture non-blackout scene so uncovering Panic Blackout won't reveal a stuck black freeze!
            panic_blackout: false,
            audience_view: true,
            max_width: 1280,
        };
        let captured = capture::capture_and_redact_with_frozen_state(&req, &mut bg, &mut ocr);

        if let Some((preview, fs)) = captured {
            let bgra = capture::rgba_to_bgra(&fs.rgba);
            let w = fs.width;
            let h = fs.height;
            *lock_safe(&state.frozen_state) = Some(fs);
            *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                captured_at: Instant::now(),
                max_width: 1280,
                frame: preview,
            });
            if !*lock_safe(&state.panic_blackout) {
                state.safe_screen.push_frame(bgra, w, h);
            }
        }
        *lock_safe(&state.screen_frozen) = true;
    } else {
        *lock_safe(&state.screen_frozen) = false;
        *lock_safe(&state.frozen_state) = None;
        state.invalidate_frame_caches();
    }

    let _ = app.emit("openscreen://freeze-changed", frozen);
    let _ = app.emit("openscreen://state-changed", ());
    frozen
}

pub(crate) fn update_freeze_shortcut_inner(
    app: &AppHandle,
    state: &AppState,
    shortcut_spec: &str,
) -> Result<String, String> {
    let (new_sc, canonical) = parse_shortcut_string(shortcut_spec)?;

    let panic_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
    let bypass_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
    if new_sc == panic_sc {
        return Err("Ctrl+Shift+P is reserved for Instant Blackout".into());
    }
    if new_sc == bypass_sc {
        return Err("Ctrl+Shift+B is reserved for Capture Bypass".into());
    }

    let is_armed = *lock_safe(&state.freeze_enabled);
    let is_recording = *lock_safe(&state.freeze_recording);
    let old_sc = *lock_safe(&state.freeze_shortcut_parsed);

    // Only register immediately if armed AND not currently inside recording mode
    // (when recording finishes, `set_freeze_recording(false)` registers the updated key once).
    if is_armed && !is_recording {
        let _ = app.global_shortcut().unregister(old_sc);
        if let Err(err) = app.global_shortcut().register(new_sc) {
            let _ = app.global_shortcut().register(old_sc);
            return Err(format!("Could not register shortcut {canonical}: {err}"));
        }
    }

    *lock_safe(&state.freeze_shortcut_parsed) = new_sc;
    *lock_safe(&state.freeze_shortcut) = canonical.clone();
    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(canonical)
}

pub(crate) fn open_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    state.safe_screen.open(app.clone())
}

pub(crate) fn close_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    state.safe_screen.close(app)
}

#[tauri::command]
fn get_snapshot(state: State<'_, AppState>) -> EngineSnapshot {
    build_snapshot(&state)
}

#[tauri::command]
fn list_detected_apps(state: State<'_, AppState>) -> Vec<DetectedApp> {
    merged_detected_apps(&state)
}

#[tauri::command]
fn set_share_mode(app: AppHandle, state: State<'_, AppState>, mode: ShareMode) -> ShareMode {
    set_share_mode_inner(&app, &state, mode)
}

#[tauri::command]
fn set_capture_bypass(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    apply_bypass_to_main(&app, enabled)?;
    *lock_safe(&state.capture_bypass_enabled) = enabled;
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://bypass-changed", enabled);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(enabled)
}

#[tauri::command]
fn set_freeze_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    set_freeze_enabled_inner(&app, &state, enabled)
}

#[tauri::command]
fn set_freeze_recording(app: AppHandle, state: State<'_, AppState>, recording: bool) {
    let prev = {
        let mut rec = lock_safe(&state.freeze_recording);
        let p = *rec;
        *rec = recording;
        p
    };
    if prev == recording {
        return;
    }

    let is_armed = *lock_safe(&state.freeze_enabled);
    if !is_armed {
        return;
    }

    let sc = *lock_safe(&state.freeze_shortcut_parsed);
    if recording {
        let _ = app.global_shortcut().unregister(sc);
    } else {
        let _ = app.global_shortcut().unregister(sc);
        if app.global_shortcut().register(sc).is_err() {
            *lock_safe(&state.freeze_enabled) = false;
            persist_current_settings(&app, &state);
            let _ = app.emit("openscreen://state-changed", ());
        }
    }
}

#[tauri::command]
fn set_screen_freeze(app: AppHandle, state: State<'_, AppState>, frozen: bool) -> bool {
    set_screen_freeze_inner(&app, &state, frozen)
}

#[tauri::command]
fn set_freeze_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    shortcut: String,
) -> Result<String, String> {
    update_freeze_shortcut_inner(&app, &state, &shortcut)
}

#[tauri::command]
fn set_always_on_top(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("main") {
        win.set_always_on_top(enabled).map_err(|e| e.to_string())?;
    }
    *lock_safe(&state.always_on_top) = enabled;
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(enabled)
}

#[tauri::command]
fn minimize_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_live(app: AppHandle, state: State<'_, AppState>, live: bool) -> bool {
    *lock_safe(&state.live) = live;
    if !live {
        lock_safe(&state.fps_tracker).smoothed_fps = 0.0;
        // Release active freeze cleanly when pausing engine to Standby
        if *lock_safe(&state.screen_frozen) {
            *lock_safe(&state.screen_frozen) = false;
            *lock_safe(&state.frozen_state) = None;
            let _ = app.emit("openscreen://freeze-changed", false);
        }
    }
    state.sync_overlay();
    state.invalidate_frame_caches();
    let _ = app.emit("openscreen://state-changed", ());
    live
}

#[tauri::command]
fn set_panic_blackout(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> bool {
    *lock_safe(&state.panic_blackout) = enabled;
    state.sync_overlay();
    state.invalidate_frame_caches();
    let _ = app.emit("openscreen://panic-changed", enabled);
    let _ = app.emit("openscreen://state-changed", ());
    enabled
}

#[tauri::command]
fn toggle_rule(app: AppHandle, state: State<'_, AppState>, id: String) -> Vec<ProtectionRule> {
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(idx) = rules.iter().position(|r| r.id == id) {
            let next_enabled = !rules[idx].enabled;
            // Remove dynamic custom rules when toggled OFF so they never pile up in settings.json
            if !next_enabled && !rules[idx].pinned && rules[idx].category != RuleCategory::Ocr {
                rules.remove(idx);
            } else {
                rules[idx].enabled = next_enabled;
            }
        }
        rules.clone()
    };
    state.sync_overlay();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
fn set_rule_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    mode: RedactionMode,
) -> Vec<ProtectionRule> {
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(rule) = rules.iter_mut().find(|r| r.id == id) {
            rule.mode = mode;
            rule.enabled = true;
        }
        rules.clone()
    };
    state.sync_overlay();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
fn upsert_rule(
    app: AppHandle,
    state: State<'_, AppState>,
    rule: ProtectionRule,
) -> Vec<ProtectionRule> {
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(existing) = rules.iter_mut().find(|r| r.id == rule.id) {
            *existing = rule;
        } else {
            rules.push(rule);
        }
        rules.clone()
    };
    state.sync_overlay();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
async fn capture_safe_frame(
    state: State<'_, AppState>,
    audience_view: bool,
    max_width: Option<u32>,
) -> Result<Option<PreviewFrame>, String> {
    let target_w = max_width.unwrap_or(1280).max(1280);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen && audience_view {
        let mut guard = lock_safe(&state.frozen_state);
        if let Some(ref mut frozen) = *guard {
            let updated = capture::refresh_frozen_frame(frozen);
            return Ok(Some(updated));
        }
    }

    let cache_arc = if audience_view {
        Arc::clone(&state.cached_audience_frame)
    } else {
        Arc::clone(&state.cached_local_frame)
    };

    {
        let cache = lock_safe(&cache_arc);
        if let Some(ref c) = *cache {
            if c.max_width >= target_w && c.captured_at.elapsed() < Duration::from_millis(120) {
                return Ok(Some(c.frame.clone()));
            }
        }
    }

    let rules = lock_safe(&state.rules).clone();
    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();

    let clean_bg_arc = Arc::clone(&state.clean_bg);
    let ocr_cache_arc = Arc::clone(&state.ocr_cache);
    let frozen_state_arc = Arc::clone(&state.frozen_state);
    let fps_arc = Arc::clone(&state.fps_tracker);
    let latency_arc = Arc::clone(&state.last_latency_ms);

    let frame = tauri::async_runtime::spawn_blocking(move || {
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let mut bg = lock_safe(&clean_bg_arc);
        let mut ocr = lock_safe(&ocr_cache_arc);
        let req = capture::CaptureRequest {
            rules: &rules,
            detected_apps: &detected,
            safe_screen_visible_rects: &safe_screen_visible,
            taskbar_rect,
            taskbar_clock_rect,
            live,
            panic_blackout,
            audience_view,
            max_width: target_w,
        };

        let out = capture::capture_and_redact_with_frozen_state(&req, &mut bg, &mut ocr);

        if let Some((f, fs)) = out {
            *lock_safe(&latency_arc) = f.latency_ms;

            let now = Instant::now();
            {
                let mut tracker = lock_safe(&fps_arc);
                if let Some(prev) = tracker.last_tick {
                    let dt = now.duration_since(prev).as_secs_f32();
                    if dt > 0.005 && dt < 2.0 {
                        let inst_fps = 1.0 / dt;
                        tracker.smoothed_fps = if tracker.smoothed_fps <= 0.1 {
                            inst_fps
                        } else {
                            tracker.smoothed_fps * 0.7 + inst_fps * 0.3
                        };
                    }
                }
                tracker.last_tick = Some(now);
            }

            if live && !panic_blackout && screen_frozen && audience_view {
                *lock_safe(&frozen_state_arc) = Some(fs);
            }

            *lock_safe(&cache_arc) = Some(CachedFrame {
                captured_at: now,
                max_width: target_w,
                frame: f.clone(),
            });

            Some(f)
        } else {
            None
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(frame)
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
                    let state = app.state::<AppState>();
                    let freeze_sc = *lock_safe(&state.freeze_shortcut_parsed);

                    if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyP) {
                        let next = {
                            let mut panic = lock_safe(&state.panic_blackout);
                            *panic = !*panic;
                            *panic
                        };
                        state.sync_overlay();
                        state.invalidate_frame_caches();
                        let _ = app.emit("openscreen://panic-changed", next);
                        let _ = app.emit("openscreen://state-changed", ());
                    } else if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyB) {
                        let next = {
                            let mut bypass = lock_safe(&state.capture_bypass_enabled);
                            *bypass = !*bypass;
                            *bypass
                        };
                        let _ = apply_bypass_to_main(app, next);
                        persist_current_settings(app, &state);
                        let _ = app.emit("openscreen://bypass-changed", next);
                        let _ = app.emit("openscreen://state-changed", ());
                    } else if *shortcut == freeze_sc
                        && *lock_safe(&state.freeze_enabled)
                        && !*lock_safe(&state.freeze_recording)
                    {
                        // Pressing the Freeze custom keybind ONLY toggles active screen freeze
                        // (FROZEN <-> ARMED/LIVE) on a worker thread so UI never stalls.
                        // The master Freeze Toggle stays ON!
                        let next = !*lock_safe(&state.screen_frozen);
                        let app_handle = app.clone();
                        std::thread::spawn(move || {
                            let st = app_handle.state::<AppState>();
                            let _ = set_screen_freeze_inner(&app_handle, &st, next);
                        });
                    }
                })
                .build(),
        )
        .setup(|app| {
            let state = app.state::<AppState>();
            let persisted = settings_file_path(app.handle())
                .map(|p| load_settings_from_path(&p))
                .unwrap_or_default();

            // Clean up any stale disabled custom rules from older settings files
            let cleaned_rules: Vec<ProtectionRule> = persisted
                .rules
                .into_iter()
                .filter(|r| r.pinned || r.category == RuleCategory::Ocr || r.enabled)
                .collect();

            *lock_safe(&state.capture_bypass_enabled) = persisted.capture_bypass_enabled;
            *lock_safe(&state.always_on_top) = persisted.always_on_top;
            *lock_safe(&state.share_mode) = persisted.share_mode;
            *lock_safe(&state.rules) = cleaned_rules;
            state.sync_overlay();

            // Start the native Win32 Direct Desktop Shield thread (active ONLY in EntireScreen mode)
            desktop_overlay::start_overlay_thread(Arc::clone(&state.overlay));

            let (freeze_sc, canonical_freeze) = parse_shortcut_string(&persisted.freeze_shortcut)
                .unwrap_or_else(|_| {
                    (
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyF),
                        default_freeze_shortcut(),
                    )
                });
            *lock_safe(&state.freeze_shortcut) = canonical_freeze;
            *lock_safe(&state.freeze_shortcut_parsed) = freeze_sc;

            let _ = apply_bypass_to_main(app.handle(), persisted.capture_bypass_enabled);

            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.set_always_on_top(persisted.always_on_top);

                if let Ok(Some(monitor)) = main_win.primary_monitor() {
                    let m_pos = monitor.position();
                    let m_size = monitor.size();
                    let win_w = main_win.outer_size().map(|s| s.width as i32).unwrap_or(460);
                    let x = (m_pos.x + m_size.width as i32 - win_w - 28).max(m_pos.x + 16);
                    let y = m_pos.y + 36;
                    let _ = main_win.set_position(PhysicalPosition::new(x, y));
                }

                let handle = app.handle().clone();
                let safe_screen_ctrl = Arc::clone(&state.safe_screen);
                let overlay_ctrl = Arc::clone(&state.overlay);
                main_win.on_window_event(move |event| {
                    if matches!(event, WindowEvent::Destroyed) {
                        overlay_ctrl.request_shutdown();
                        let _ = safe_screen_ctrl.close(&handle);
                        std::thread::sleep(Duration::from_millis(90));
                        handle.exit(0);
                    }
                });
            }

            let panic_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
            let bypass_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
            let _ = app.global_shortcut().register(panic_shortcut);
            let _ = app.global_shortcut().register(bypass_shortcut);

            // Honestly report armed state: only mark `freeze_enabled = true` if OS registration succeeds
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
            get_snapshot,
            list_detected_apps,
            set_share_mode,
            set_capture_bypass,
            set_freeze_enabled,
            set_freeze_recording,
            set_screen_freeze,
            set_freeze_shortcut,
            set_always_on_top,
            minimize_main_window,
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
