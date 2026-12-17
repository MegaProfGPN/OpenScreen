pub mod capture;
pub mod mcp_bridge;
pub mod mcp_server;
pub mod models;
pub mod persistence;
pub mod redactor;
pub mod safe_screen_window;
pub mod win32_apps;

use capture::{FrozenState, TaskbarButtonCache};
use models::{
    auto_register_new_apps, default_rules, CoverStyle, DetectedApp, EngineSnapshot, PreviewFrame,
    ProtectionRule, ProtectionStrategy, RedactionMode, RuleCategory,
};
use persistence::{
    default_freeze_shortcut, load_settings_from_path, save_settings_to_path, PersistedSettings,
};
use redactor::CleanBackground;
use safe_screen_window::SafeScreenHandle;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WindowEvent};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub(crate) fn lock_safe<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct CachedFrame {
    pub captured_at: Instant,
    pub max_width: u32,
    pub source_seq: u64,
    pub frame: PreviewFrame,
}

/// Zero-copy shared BGRA audience framebuffer produced by the high-FPS D3D11 Safe Screen loop
/// so the Broadcast Studio UI can encode a crisp 560px JPEG preview on demand (~4ms) with
/// ZERO duplicate desktop `BitBlt` and ZERO JPEG overhead on the Safe Screen thread!
pub struct LatestRawAudienceFrame {
    pub seq: u64,
    pub captured_at: Instant,
    pub bgra: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub masked_regions: usize,
    pub latency_ms: f32,
}

#[derive(Default)]
pub struct FpsTracker {
    pub last_tick: Option<Instant>,
    pub smoothed_fps: f32,
}

pub type BinaryPreviewCache = Arc<Mutex<Option<(u64, u32, Vec<u8>)>>>;

pub struct AppState {
    pub live: Mutex<bool>,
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
    pub strategy: Mutex<ProtectionStrategy>,
    pub cover_style: Mutex<CoverStyle>,
    pub hide_notifications: Mutex<bool>,
    pub rules: Mutex<Vec<ProtectionRule>>,
    pub safe_screen: Arc<SafeScreenHandle>,
    pub clean_bg: Arc<Mutex<CleanBackground>>,
    pub taskbar_cache: Arc<Mutex<TaskbarButtonCache>>,
    pub cached_audience_frame: Arc<Mutex<Option<CachedFrame>>>,
    pub cached_local_frame: Arc<Mutex<Option<CachedFrame>>>,
    // Track raw binary preview cache so identical seq skips re-encoding completely!
    pub cached_audience_bin: BinaryPreviewCache,
    pub cached_local_bin: BinaryPreviewCache,
    pub latest_audience_raw: Arc<Mutex<Option<LatestRawAudienceFrame>>>,
    pub latest_local_raw: Arc<Mutex<Option<LatestRawAudienceFrame>>>,
    pub audience_frame_seq: std::sync::atomic::AtomicU64,
    pub local_frame_seq: std::sync::atomic::AtomicU64,
    pub scene_gen: std::sync::atomic::AtomicU64,
    pub last_local_preview_request: Mutex<Option<Instant>>,
    pub frozen_state: Arc<Mutex<Option<FrozenState>>>,
    pub frozen_frame_seq: Arc<std::sync::atomic::AtomicU64>,
    pub frozen_needs_present: Arc<AtomicBool>,
    pub freeze_transition_lock: Mutex<()>,
    pub fps_tracker: Arc<Mutex<FpsTracker>>,
    pub last_latency_ms: Arc<Mutex<f32>>,
    pub quitting: AtomicBool,
}

/// Switches OpenScreen into Pass-Through mode when hidden to the System Tray:
/// turns off all redaction, blackout, and freeze while keeping `OpenScreen Safe Screen`
/// alive so Discord / OBS continues streaming plain Screen 1 without disconnecting.
pub(crate) fn enter_pass_through_mode(state: &AppState) {
    *lock_safe(&state.live) = false;
    *lock_safe(&state.panic_blackout) = false;
    {
        let _freeze_guard = lock_safe(&state.freeze_transition_lock);
        *lock_safe(&state.screen_frozen) = false;
        *lock_safe(&state.frozen_state) = None;
    }
    lock_safe(&state.fps_tracker).smoothed_fps = 0.0;
    state.invalidate_frame_caches();
}

/// Resumes live privacy protection when the user reopens OpenScreen from the System Tray.
pub(crate) fn resume_from_tray(state: &AppState) {
    *lock_safe(&state.live) = true;
    state.invalidate_frame_caches();
}

impl AppState {
    pub(crate) fn invalidate_frame_caches(&self) {
        self.scene_gen.fetch_add(1, Ordering::AcqRel);
        self.frozen_needs_present.store(true, Ordering::Release);
        *lock_safe(&self.cached_audience_frame) = None;
        *lock_safe(&self.cached_local_frame) = None;
        *lock_safe(&self.cached_audience_bin) = None;
        *lock_safe(&self.cached_local_bin) = None;
        *lock_safe(&self.latest_audience_raw) = None;
        *lock_safe(&self.latest_local_raw) = None;
    }
}

impl Default for AppState {
    fn default() -> Self {
        let initial_rules = default_rules();
        let default_sc_str = default_freeze_shortcut();
        let default_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyF);
        Self {
            live: Mutex::new(true),
            panic_blackout: Mutex::new(false),
            freeze_enabled: Mutex::new(false),
            freeze_recording: Mutex::new(false),
            screen_frozen: Mutex::new(false),
            freeze_shortcut: Mutex::new(default_sc_str),
            freeze_shortcut_parsed: Mutex::new(default_sc),
            capture_bypass_enabled: Mutex::new(true),
            always_on_top: Mutex::new(true),
            strategy: Mutex::new(ProtectionStrategy::Blacklist),
            cover_style: Mutex::new(CoverStyle::Solid),
            hide_notifications: Mutex::new(true),
            rules: Mutex::new(initial_rules),
            safe_screen: SafeScreenHandle::new(),
            clean_bg: Arc::new(Mutex::new(CleanBackground::new_bgra())),
            taskbar_cache: Arc::new(Mutex::new(TaskbarButtonCache::default())),
            cached_audience_frame: Arc::new(Mutex::new(None)),
            cached_local_frame: Arc::new(Mutex::new(None)),
            cached_audience_bin: Arc::new(Mutex::new(None)),
            cached_local_bin: Arc::new(Mutex::new(None)),
            latest_audience_raw: Arc::new(Mutex::new(None)),
            latest_local_raw: Arc::new(Mutex::new(None)),
            audience_frame_seq: std::sync::atomic::AtomicU64::new(1),
            local_frame_seq: std::sync::atomic::AtomicU64::new(1),
            scene_gen: std::sync::atomic::AtomicU64::new(1),
            last_local_preview_request: Mutex::new(None),
            frozen_state: Arc::new(Mutex::new(None)),
            frozen_frame_seq: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            frozen_needs_present: Arc::new(AtomicBool::new(false)),
            freeze_transition_lock: Mutex::new(()),
            fps_tracker: Arc::new(Mutex::new(FpsTracker::default())),
            last_latency_ms: Arc::new(Mutex::new(0.0)),
            quitting: AtomicBool::new(false),
        }
    }
}

pub(crate) fn is_reserved_shortcut(sc: Shortcut) -> Option<&'static str> {
    let panic_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
    let bypass_sc = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
    if sc == panic_sc {
        return Some("Ctrl+Shift+P is reserved for Instant Blackout");
    }
    if sc == bypass_sc {
        return Some("Ctrl+Shift+B is reserved for Capture Bypass");
    }
    None
}

/// Parses a human-readable global shortcut (e.g. `"Ctrl+Shift+F"`, `"Ctrl+Z"`, `"F8"`)
/// into a `(Shortcut, canonical_label)` pair.
pub fn parse_shortcut_string(spec: &str) -> Result<(Shortcut, String), String> {
    // Handle legacy canonical `"Numpad+"` (which contains a literal `+`) before splitting on `+`
    let normalized_spec = {
        let trimmed = spec.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(pos) = lower.rfind("numpad+") {
            let mut s = String::with_capacity(trimmed.len() + 2);
            s.push_str(&trimmed[..pos]);
            s.push_str("NumpadAdd");
            s.push_str(&trimmed[pos + "numpad+".len()..]);
            s
        } else {
            trimmed.to_string()
        }
    };

    let parts: Vec<&str> = normalized_spec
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
        "NUMPADADD" | "NUMPAD+" => (Code::NumpadAdd, "NumpadAdd", true),
        "NUMPADSUBTRACT" | "NUMPAD-" => (Code::NumpadSubtract, "NumpadSubtract", true),
        "NUMPADMULTIPLY" | "NUMPAD*" => (Code::NumpadMultiply, "NumpadMultiply", true),
        "NUMPADDIVIDE" | "NUMPAD/" => (Code::NumpadDivide, "NumpadDivide", true),
        "NUMPADDECIMAL" | "NUMPAD." => (Code::NumpadDecimal, "NumpadDecimal", true),
        "NUMPADENTER" => (Code::NumpadEnter, "NumpadEnter", true),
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
        freeze_enabled: *lock_safe(&state.freeze_enabled),
        freeze_shortcut: lock_safe(&state.freeze_shortcut).clone(),
        strategy: *lock_safe(&state.strategy),
        cover_style: *lock_safe(&state.cover_style),
        hide_notifications: *lock_safe(&state.hide_notifications),
        rules: lock_safe(&state.rules).clone(),
    };
    let _ = save_settings_to_path(&path, &settings);
}

/// Returns `true` whenever the OpenScreen control window (and its taskbar icon) should be
/// invisible on the audience / recording screen: either when `Hide OpenScreen` is manually ON,
/// OR automatically whenever `live` is ON and any Blur / Cover / Hide rule is enabled.
pub(crate) fn should_hide_openscreen_from_audience(
    manual_bypass: bool,
    live: bool,
    rules: &[ProtectionRule],
) -> bool {
    manual_bypass || (live && rules.iter().any(|r| r.enabled))
}

pub(crate) fn sync_main_capture_bypass(app: &AppHandle, state: &AppState) -> Result<(), String> {
    let manual = *lock_safe(&state.capture_bypass_enabled);
    let live = *lock_safe(&state.live);
    let strategy = *lock_safe(&state.strategy);
    let rules = lock_safe(&state.rules).clone();
    let effective = (live && strategy == ProtectionStrategy::Allowlist)
        || should_hide_openscreen_from_audience(manual, live, &rules);
    apply_bypass_to_main(app, effective)
}

pub(crate) fn apply_bypass_to_main(app: &AppHandle, enabled: bool) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        #[cfg(windows)]
        {
            // Call pure `WDA_EXCLUDEFROMCAPTURE` (0x11) directly on Windows — avoid Tauri's
            // `set_content_protected` which uses `WDA_MONITOR` (0x01, black box in capture).
            let hwnd = window.hwnd().map_err(|e| e.to_string())?;
            win32_apps::set_window_capture_bypass(hwnd.0 as isize, enabled)
                .map_err(|e| e.to_string())?;
        }
        #[cfg(not(windows))]
        {
            let _ = window.set_content_protected(enabled);
        }
    }
    Ok(())
}

/// Auto-enables protection for any newly opened app during multitasking (when in `Blacklist`
/// mode) so its toggle is ON immediately without waiting for the user to click it manually.
/// Fast zero-write path when all detected apps already have a rule (enabled or opted-out).
pub(crate) fn auto_protect_detected_apps(
    app: &AppHandle,
    state: &AppState,
    detected: &[DetectedApp],
) -> Vec<ProtectionRule> {
    let strategy = *lock_safe(&state.strategy);
    let (changed, rules_snapshot) = {
        let mut rules = lock_safe(&state.rules);
        let did_change = auto_register_new_apps(&mut rules, detected, strategy);
        (did_change, rules.clone())
    };
    if changed {
        let _ = sync_main_capture_bypass(app, state);
        persist_current_settings(app, state);
        let _ = app.emit("openscreen://state-changed", ());
    }
    rules_snapshot
}

pub(crate) fn merged_detected_apps(_state: &AppState) -> Vec<DetectedApp> {
    win32_apps::enumerate_detected_apps(std::process::id())
        .into_iter()
        .filter(|app| !win32_apps::is_windows_notification_toast(app))
        .collect()
}

pub(crate) fn build_snapshot(state: &AppState) -> EngineSnapshot {
    let detected = merged_detected_apps(state);
    build_snapshot_with_detected(state, detected)
}

pub(crate) fn build_snapshot_with_detected(
    state: &AppState,
    detected: Vec<DetectedApp>,
) -> EngineSnapshot {
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let freeze_enabled = *lock_safe(&state.freeze_enabled);
    let screen_frozen = *lock_safe(&state.screen_frozen);
    let freeze_shortcut = lock_safe(&state.freeze_shortcut).clone();
    let capture_bypass_enabled = *lock_safe(&state.capture_bypass_enabled);
    let always_on_top = *lock_safe(&state.always_on_top);
    let strategy = *lock_safe(&state.strategy);
    let cover_style = *lock_safe(&state.cover_style);
    let hide_notifications = *lock_safe(&state.hide_notifications);
    let rules = lock_safe(&state.rules).clone();
    let latency_ms = *lock_safe(&state.last_latency_ms);
    let safe_screen_open = state.safe_screen.is_open();
    let safe_screen_minimized = state.safe_screen.is_minimized();
    let safe_screen_renderer = state.safe_screen.renderer_name();
    let fps = if live {
        let tracked = lock_safe(&state.fps_tracker).smoothed_fps;
        if tracked > 0.5 {
            tracked
        } else {
            30.0
        }
    } else {
        0.0
    };

    EngineSnapshot {
        live,
        panic_blackout,
        freeze_enabled,
        screen_frozen,
        freeze_shortcut,
        capture_bypass_enabled,
        always_on_top,
        strategy,
        cover_style,
        hide_notifications,
        safe_screen_open,
        safe_screen_minimized,
        safe_screen_renderer,
        fps,
        latency_ms,
        rules,
        detected_apps: detected,
    }
}

/// Renders one fresh audience frame (or live-clock-patched frozen frame) directly for the
/// native Win32 `OpenScreen Safe Screen` window, skipping JPEG encoding on the hot path and
/// sharing the zero-copy BGRA `Arc` with the Broadcast Studio preview monitor.
pub(crate) fn render_native_safe_screen_frame(app: &AppHandle) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    let state = app.state::<AppState>();
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen {
        let mut guard = lock_safe(&state.frozen_state);
        if let Some(ref mut frozen) = *guard {
            let force_present = state.frozen_needs_present.swap(false, Ordering::AcqRel);
            let (preview, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
            if !changed && !force_present {
                return None;
            }
            if changed {
                state.frozen_frame_seq.fetch_add(1, Ordering::AcqRel);
            }
            let bgra = Arc::new(frozen.bgra.clone());
            let w = frozen.width;
            let h = frozen.height;
            drop(guard);
            *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                captured_at: Instant::now(),
                max_width: preview.width,
                source_seq: 0,
                frame: preview,
            });
            return Some((bgra, w, h));
        }
    }

    let scene_gen = state.scene_gen.load(Ordering::Acquire);
    // Event-driven WGC/DXGI capture + GPU VideoProcessor downscale FIRST:
    // If desktop pixels, cursor, and scene state did not change, skips all window enumeration,
    // redaction, and D3D11 presentation for near-0% idle CPU & zero 144Hz desktop jitter!
    let raw_desktop = capture::capture_primary_desktop_bgra(1280, None, scene_gen, true)?;
    let started = raw_desktop.work_started;

    let detected = if let Some((_, ref post)) = raw_desktop.paired_apps {
        post.clone()
    } else {
        win32_apps::enumerate_detected_apps(std::process::id())
    };
    // Auto-enable any newly opened multitasking app BEFORE redacting (Frame-0 zero-leak safety!)
    let rules = auto_protect_detected_apps(app, &state, &detected);

    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
    let taskbar_rect = win32_apps::get_taskbar_rect();
    let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
    let strategy = *lock_safe(&state.strategy);
    let cover_style = *lock_safe(&state.cover_style);
    let hide_notifications = *lock_safe(&state.hide_notifications);
    let want_local_preview = lock_safe(&state.last_local_preview_request)
        .is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
    let hide_openscreen_taskbar = (live && strategy == ProtectionStrategy::Allowlist)
        || should_hide_openscreen_from_audience(
            *lock_safe(&state.capture_bypass_enabled),
            live,
            &rules,
        );
    let any_taskbar_hide = hide_openscreen_taskbar
        || strategy == ProtectionStrategy::Allowlist
        || rules
            .iter()
            .any(|r| r.enabled && r.mode == RedactionMode::Hide);
    let taskbar_buttons = lock_safe(&state.taskbar_cache).get_or_refresh(any_taskbar_hide);

    let mut bg = lock_safe(&state.clean_bg);
    let req = capture::CaptureRequest {
        rules: &rules,
        detected_apps: &detected,
        safe_screen_visible_rects: &safe_screen_visible,
        taskbar_rect,
        taskbar_clock_rect,
        taskbar_buttons: &taskbar_buttons,
        hide_openscreen_taskbar,
        strategy,
        cover_style,
        hide_notifications,
        drop_if_mid_capture_appearance: true,
        capture_unredacted_local_max_width: if want_local_preview { 1280 } else { 0 },
        live,
        panic_blackout,
        audience_view: true,
        max_width: 1280,
    };

    let mut raw = capture::redact_raw_bgra_frame(raw_desktop, &req, &mut bg, started)?;
    let w = raw.width;
    let h = raw.height;
    let latency_ms = raw.latency_ms;
    let masked_regions = raw.masked_regions;
    let local_unredacted = raw.local_unredacted_bgra.take();

    // Native BGRA end-to-end: zero channel swizzle & zero extra 3.7MB copy!
    let bgra = Arc::new(raw.bgra);

    *lock_safe(&state.last_latency_ms) = latency_ms;
    let now = Instant::now();
    {
        let mut tracker = lock_safe(&state.fps_tracker);
        if let Some(prev) = tracker.last_tick {
            let dt = now.duration_since(prev).as_secs_f32();
            if dt > 0.002 && dt < 0.25 {
                let inst_fps = (1.0 / dt).min(144.0);
                tracker.smoothed_fps = if tracker.smoothed_fps <= 0.1 {
                    inst_fps
                } else {
                    tracker.smoothed_fps * 0.75 + inst_fps * 0.25
                };
            }
        }
        tracker.last_tick = Some(now);
    }

    let seq = state.audience_frame_seq.fetch_add(1, Ordering::Relaxed);
    *lock_safe(&state.latest_audience_raw) = Some(LatestRawAudienceFrame {
        seq,
        captured_at: now,
        bgra: Arc::clone(&bgra),
        width: w,
        height: h,
        masked_regions,
        latency_ms,
    });

    if let Some((l_bgra, lw, lh)) = local_unredacted {
        let l_seq = state.local_frame_seq.fetch_add(1, Ordering::Relaxed);
        *lock_safe(&state.latest_local_raw) = Some(LatestRawAudienceFrame {
            seq: l_seq,
            captured_at: now,
            bgra: Arc::new(l_bgra),
            width: lw,
            height: lh,
            masked_regions: 0,
            latency_ms,
        });
    }

    // Re-check freeze & blackout state before returning this in-flight live frame so a
    // concurrent Freeze or Panic Blackout activation is never clobbered on Safe Screen!
    if *lock_safe(&state.screen_frozen) {
        state.frozen_needs_present.store(true, Ordering::Release);
        return None;
    }
    if !panic_blackout && *lock_safe(&state.panic_blackout) {
        return None;
    }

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
        let _ = set_screen_freeze_inner(app, state, false);
    }

    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(enabled)
}

/// Serialized toggle for Screen Freeze (global shortcut & tray menu) so concurrent presses
/// cannot race on stale `screen_frozen` reads or overwrite an unfreeze with an in-flight capture.
pub(crate) fn toggle_screen_freeze_inner(
    app: &AppHandle,
    state: &AppState,
    require_armed: bool,
) -> bool {
    let _guard = lock_safe(&state.freeze_transition_lock);
    let next = !*lock_safe(&state.screen_frozen);
    if next && require_armed && !*lock_safe(&state.freeze_enabled) {
        return false;
    }
    set_screen_freeze_locked(app, state, next)
}

/// Locks or releases the active frozen frame (triggered by pressing the custom keybind while
/// `freeze_enabled == true`, or directly via MCP). Does NOT turn off `freeze_enabled`.
pub(crate) fn set_screen_freeze_inner(app: &AppHandle, state: &AppState, frozen: bool) -> bool {
    let _guard = lock_safe(&state.freeze_transition_lock);
    set_screen_freeze_locked(app, state, frozen)
}

fn set_screen_freeze_locked(app: &AppHandle, state: &AppState, frozen: bool) -> bool {
    let prev = *lock_safe(&state.screen_frozen);
    let next = if frozen {
        let live = *lock_safe(&state.live);
        if !live {
            false
        } else {
            let rules = lock_safe(&state.rules).clone();
            let strategy = *lock_safe(&state.strategy);
            let cover_style = *lock_safe(&state.cover_style);
            let hide_notifications = *lock_safe(&state.hide_notifications);
            let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
            let hide_openscreen_taskbar = (live && strategy == ProtectionStrategy::Allowlist)
                || should_hide_openscreen_from_audience(
                    *lock_safe(&state.capture_bypass_enabled),
                    live,
                    &rules,
                );
            let taskbar_rect = win32_apps::get_taskbar_rect();
            let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
            let any_taskbar_hide = hide_openscreen_taskbar
                || strategy == ProtectionStrategy::Allowlist
                || rules
                    .iter()
                    .any(|r| r.enabled && r.mode == RedactionMode::Hide);
            let taskbar_buttons = lock_safe(&state.taskbar_cache).get_or_refresh(any_taskbar_hide);
            let detected = win32_apps::enumerate_detected_apps(std::process::id());
            let mut bg = lock_safe(&state.clean_bg);
            let req = capture::CaptureRequest {
                rules: &rules,
                detected_apps: &detected,
                safe_screen_visible_rects: &safe_screen_visible,
                taskbar_rect,
                taskbar_clock_rect,
                taskbar_buttons: &taskbar_buttons,
                hide_openscreen_taskbar,
                strategy,
                cover_style,
                hide_notifications,
                drop_if_mid_capture_appearance: false,
                capture_unredacted_local_max_width: 0,
                live,
                // Always capture non-blackout scene so uncovering Panic Blackout won't reveal a stuck black freeze!
                panic_blackout: false,
                audience_view: true,
                max_width: 1280,
            };
            let captured = capture::capture_and_redact_with_frozen_state(&req, &mut bg);

            if let Some((preview, fs)) = captured {
                let bgra = fs.bgra.clone();
                let w = fs.width;
                let h = fs.height;
                *lock_safe(&state.frozen_state) = Some(fs);
                *lock_safe(&state.latest_local_raw) = None;
                state.frozen_frame_seq.fetch_add(1, Ordering::AcqRel);
                *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                    captured_at: Instant::now(),
                    max_width: 1280,
                    source_seq: 0,
                    frame: preview,
                });
                if !*lock_safe(&state.panic_blackout) {
                    state.safe_screen.push_frame(bgra, w, h);
                    state.frozen_needs_present.store(false, Ordering::Release);
                } else {
                    state.frozen_needs_present.store(true, Ordering::Release);
                }
                *lock_safe(&state.screen_frozen) = true;
                true
            } else {
                // Capture failed: do not report Frozen while live stream continues
                *lock_safe(&state.screen_frozen) = false;
                *lock_safe(&state.frozen_state) = None;
                false
            }
        }
    } else {
        *lock_safe(&state.screen_frozen) = false;
        *lock_safe(&state.frozen_state) = None;
        state.invalidate_frame_caches();
        false
    };

    if next != prev || !next {
        let _ = app.emit("openscreen://freeze-changed", next);
        let _ = app.emit("openscreen://state-changed", ());
    }
    next
}

pub(crate) fn update_freeze_shortcut_inner(
    app: &AppHandle,
    state: &AppState,
    shortcut_spec: &str,
) -> Result<String, String> {
    let (new_sc, canonical) = parse_shortcut_string(shortcut_spec)?;

    if let Some(reason) = is_reserved_shortcut(new_sc) {
        return Err(reason.into());
    }

    let is_armed = *lock_safe(&state.freeze_enabled);
    let is_recording = *lock_safe(&state.freeze_recording);
    let old_sc = *lock_safe(&state.freeze_shortcut_parsed);

    if is_armed {
        if !is_recording {
            let _ = app.global_shortcut().unregister(old_sc);
            if let Err(err) = app.global_shortcut().register(new_sc) {
                let _ = app.global_shortcut().register(old_sc);
                return Err(format!("Could not register shortcut {canonical}: {err}"));
            }
        } else {
            // Test-register immediately even during recording so claimed shortcuts fail fast
            // and never overwrite the user's existing working keybind.
            let _ = app.global_shortcut().unregister(new_sc);
            if let Err(err) = app.global_shortcut().register(new_sc) {
                return Err(format!("Could not register shortcut {canonical}: {err}"));
            }
            // Keep unregistered until `set_freeze_recording(false)` completes
            let _ = app.global_shortcut().unregister(new_sc);
        }
    }

    *lock_safe(&state.freeze_shortcut_parsed) = new_sc;
    *lock_safe(&state.freeze_shortcut) = canonical.clone();
    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(canonical)
}

pub(crate) fn set_live_inner(app: &AppHandle, state: &AppState, live: bool) -> bool {
    *lock_safe(&state.live) = live;
    if live && !state.safe_screen.is_open() {
        let _ = state.safe_screen.open_background(app.clone());
    }
    if !live {
        lock_safe(&state.fps_tracker).smoothed_fps = 0.0;
        // Release active freeze cleanly when pausing engine to Standby
        let _freeze_guard = lock_safe(&state.freeze_transition_lock);
        if *lock_safe(&state.screen_frozen) {
            *lock_safe(&state.screen_frozen) = false;
            *lock_safe(&state.frozen_state) = None;
            let _ = app.emit("openscreen://freeze-changed", false);
        }
    }
    let _ = sync_main_capture_bypass(app, state);
    state.invalidate_frame_caches();
    let _ = app.emit("openscreen://state-changed", ());
    live
}

pub(crate) fn set_capture_bypass_inner(
    app: &AppHandle,
    state: &AppState,
    enabled: bool,
) -> Result<bool, String> {
    let prev = {
        let mut guard = lock_safe(&state.capture_bypass_enabled);
        let p = *guard;
        *guard = enabled;
        p
    };
    if let Err(err) = sync_main_capture_bypass(app, state) {
        *lock_safe(&state.capture_bypass_enabled) = prev;
        return Err(err);
    }
    state.invalidate_frame_caches();
    persist_current_settings(app, state);
    let _ = app.emit("openscreen://bypass-changed", enabled);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(enabled)
}

pub(crate) fn open_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    state.frozen_needs_present.store(true, Ordering::Release);
    state.safe_screen.open(app.clone())
}

pub(crate) fn close_safe_screen_inner(app: &AppHandle) -> Result<bool, String> {
    let state = app.state::<AppState>();
    state.safe_screen.close(app)
}

#[tauri::command]
fn get_snapshot(app: AppHandle, state: State<'_, AppState>) -> EngineSnapshot {
    let detected = merged_detected_apps(&state);
    let _ = auto_protect_detected_apps(&app, &state, &detected);
    build_snapshot_with_detected(&state, detected)
}

#[tauri::command]
fn list_detected_apps(state: State<'_, AppState>) -> Vec<DetectedApp> {
    merged_detected_apps(&state)
}

#[tauri::command]
fn set_capture_bypass(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    set_capture_bypass_inner(&app, &state, enabled)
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
            let _ = set_screen_freeze_inner(&app, &state, false);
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
fn toggle_maximize_main_window(app: AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("main") {
        let currently_max = win.is_maximized().unwrap_or(false);
        if currently_max {
            win.unmaximize().map_err(|e| e.to_string())?;
            return Ok(false);
        } else {
            win.maximize().map_err(|e| e.to_string())?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[tauri::command]
fn is_main_window_maximized(app: AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|win| win.is_maximized().ok())
        .unwrap_or(false)
}

#[tauri::command]
fn set_live(app: AppHandle, state: State<'_, AppState>, live: bool) -> bool {
    set_live_inner(&app, &state, live)
}

#[tauri::command]
fn set_panic_blackout(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> bool {
    *lock_safe(&state.panic_blackout) = enabled;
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
            if !next_enabled && rules[idx].category == RuleCategory::Tab {
                rules.remove(idx);
            } else {
                rules[idx].enabled = next_enabled;
            }
        }
        rules.clone()
    };
    let _ = sync_main_capture_bypass(&app, &state);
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
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
fn upsert_rule(
    app: AppHandle,
    state: State<'_, AppState>,
    mut rule: ProtectionRule,
) -> Vec<ProtectionRule> {
    rule.normalize();
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(existing) = rules.iter_mut().find(|r| {
            r.id == rule.id
                || (r.match_process.is_some()
                    && r.match_process == rule.match_process
                    && r.category == rule.category
                    && r.match_title_contains == rule.match_title_contains)
        }) {
            *existing = rule;
        } else {
            rules.push(rule);
        }
        rules.clone()
    };
    let _ = sync_main_capture_bypass(&app, &state);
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
    let target_w = max_width.unwrap_or(640).clamp(480, 1280);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen && audience_view {
        let frozen_arc = Arc::clone(&state.frozen_state);
        let frozen_seq_arc = Arc::clone(&state.frozen_frame_seq);
        let frozen_present_arc = Arc::clone(&state.frozen_needs_present);
        let updated = tauri::async_runtime::spawn_blocking(move || {
            let snapshot = {
                let mut guard = lock_safe(&frozen_arc);
                guard.as_mut().map(|frozen| {
                    let (_, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
                    if changed {
                        frozen_seq_arc.fetch_add(1, Ordering::AcqRel);
                        frozen_present_arc.store(true, Ordering::Release);
                    }
                    (
                        frozen.bgra.clone(),
                        frozen.width,
                        frozen.height,
                        frozen.masked_regions,
                    )
                })
            };
            snapshot.and_then(|(bgra, w, h, masked)| {
                capture::encode_bgra_to_preview_scaled(&bgra, w, h, target_w, masked, 0.5)
            })
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some(frame) = updated {
            return Ok(Some(frame));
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
            if c.max_width >= target_w && c.captured_at.elapsed() < Duration::from_millis(25) {
                return Ok(Some(c.frame.clone()));
            }
        }
    }

    if !audience_view {
        *lock_safe(&state.last_local_preview_request) = Some(Instant::now());
    }

    // Fast zero-extra-capture path for BOTH `Audience` AND `My screen` previews:
    // Encodes directly from the high-FPS 50-60 FPS DXGI Safe Screen thread's shared BGRA buffer
    // (skipping re-encode completely when `source_seq == seq`!).
    let raw_source_arc = if audience_view {
        Arc::clone(&state.latest_audience_raw)
    } else {
        Arc::clone(&state.latest_local_raw)
    };
    {
        let shared = {
            let guard = lock_safe(&raw_source_arc);
            guard.as_ref().and_then(|raw| {
                (raw.captured_at.elapsed() < Duration::from_millis(500)).then(|| {
                    (
                        raw.seq,
                        Arc::clone(&raw.bgra),
                        raw.width,
                        raw.height,
                        raw.masked_regions,
                        raw.latency_ms,
                    )
                })
            })
        };
        if let Some((seq, bgra, w, h, masked_regions, latency_ms)) = shared {
            {
                let cache = lock_safe(&cache_arc);
                if let Some(ref c) = *cache {
                    if c.source_seq == seq && c.max_width >= target_w {
                        return Ok(Some(c.frame.clone()));
                    }
                }
            }
            let cache_clone = Arc::clone(&cache_arc);
            let encoded = tauri::async_runtime::spawn_blocking(move || {
                let frame = capture::encode_bgra_to_preview_scaled(
                    &bgra,
                    w,
                    h,
                    target_w,
                    masked_regions,
                    latency_ms,
                )?;
                *lock_safe(&cache_clone) = Some(CachedFrame {
                    captured_at: Instant::now(),
                    max_width: target_w,
                    source_seq: seq,
                    frame: frame.clone(),
                });
                Some(frame)
            })
            .await
            .map_err(|e| e.to_string())?;
            return Ok(encoded);
        }
    }

    let rules = lock_safe(&state.rules).clone();
    let strategy = *lock_safe(&state.strategy);
    let cover_style = *lock_safe(&state.cover_style);
    let hide_notifications = *lock_safe(&state.hide_notifications);
    let hide_openscreen_taskbar = (live && strategy == ProtectionStrategy::Allowlist)
        || should_hide_openscreen_from_audience(
            *lock_safe(&state.capture_bypass_enabled),
            live,
            &rules,
        );
    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();

    let clean_bg_arc = Arc::clone(&state.clean_bg);
    let taskbar_cache_arc = Arc::clone(&state.taskbar_cache);
    let fps_arc = Arc::clone(&state.fps_tracker);
    let latency_arc = Arc::clone(&state.last_latency_ms);

    let frame = tauri::async_runtime::spawn_blocking(move || {
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let any_taskbar_hide = hide_openscreen_taskbar
            || strategy == ProtectionStrategy::Allowlist
            || rules
                .iter()
                .any(|r| r.enabled && r.mode == RedactionMode::Hide);
        let taskbar_buttons = lock_safe(&taskbar_cache_arc).get_or_refresh(any_taskbar_hide);
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let mut bg = lock_safe(&clean_bg_arc);
        let req = capture::CaptureRequest {
            rules: &rules,
            detected_apps: &detected,
            safe_screen_visible_rects: &safe_screen_visible,
            taskbar_rect,
            taskbar_clock_rect,
            taskbar_buttons: &taskbar_buttons,
            hide_openscreen_taskbar,
            strategy,
            cover_style,
            hide_notifications,
            drop_if_mid_capture_appearance: false,
            capture_unredacted_local_max_width: 0,
            live,
            panic_blackout,
            audience_view,
            // Preserve 1280px clean_bg resolution on audience fallback so Stealth Hide stays sharp
            max_width: if audience_view { 1280 } else { target_w },
        };

        let out = capture::capture_and_redact_with_frozen_state(&req, &mut bg);

        if let Some((f, _fs)) = out {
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

            *lock_safe(&cache_arc) = Some(CachedFrame {
                captured_at: now,
                max_width: target_w,
                source_seq: 0,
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

/// Zero-Base64 binary preview command returning raw `tauri::ipc::Response` bytes:
/// `[masked_regions: u32 LE, latency_ms_x10: u32 LE, seq: u32 LE, jpeg_bytes...]`.
/// Returns an empty `0`-byte buffer when `last_seq` already matches the latest frame seq,
/// enabling buttery 60 FPS live preview with ~0% idle CPU and flat WebView2 RAM.
#[tauri::command]
async fn capture_safe_frame_binary(
    state: State<'_, AppState>,
    audience_view: bool,
    max_width: Option<u32>,
    last_seq: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let target_w = max_width.unwrap_or(640).clamp(480, 1280);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen && audience_view {
        let frozen_arc = Arc::clone(&state.frozen_state);
        let frozen_seq_arc = Arc::clone(&state.frozen_frame_seq);
        let frozen_present_arc = Arc::clone(&state.frozen_needs_present);
        let encoded_opt = tauri::async_runtime::spawn_blocking(move || {
            let snapshot = {
                let mut guard = lock_safe(&frozen_arc);
                guard.as_mut().map(|frozen| {
                    let (_, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
                    let seq = if changed {
                        frozen_present_arc.store(true, Ordering::Release);
                        frozen_seq_arc.fetch_add(1, Ordering::AcqRel) + 1
                    } else {
                        frozen_seq_arc.load(Ordering::Acquire)
                    };
                    // High bit distinguishes frozen sequence numbers from live stream sequences
                    let seq_u32 = ((seq as u32) & 0x7FFF_FFFF).max(1) | 0x8000_0000;
                    if last_seq == Some(seq_u32) {
                        return (seq_u32, None);
                    }
                    (
                        seq_u32,
                        Some((
                            frozen.bgra.clone(),
                            frozen.width,
                            frozen.height,
                            frozen.masked_regions,
                        )),
                    )
                })
            };
            match snapshot {
                Some((_, None)) => Some(Vec::new()),
                Some((seq_u32, Some((bgra, w, h, masked)))) => {
                    capture::encode_bgra_to_binary_preview(
                        &bgra, w, h, target_w, masked, 0.5, seq_u32,
                    )
                }
                None => None,
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some(bytes) = encoded_opt {
            return Ok(tauri::ipc::Response::new(bytes));
        }
    }

    if !audience_view {
        let needs_wake = {
            let mut req_guard = lock_safe(&state.last_local_preview_request);
            let was_inactive = req_guard.is_none_or(|t| t.elapsed() >= Duration::from_millis(800));
            *req_guard = Some(Instant::now());
            was_inactive || lock_safe(&state.latest_local_raw).is_none()
        };
        if needs_wake {
            // Wake idle-skipping WGC/DXGI loop immediately when user clicks `My screen`!
            state.scene_gen.fetch_add(1, Ordering::AcqRel);
        }
    }

    let raw_source_arc = if audience_view {
        Arc::clone(&state.latest_audience_raw)
    } else {
        Arc::clone(&state.latest_local_raw)
    };
    let bin_cache_arc = if audience_view {
        Arc::clone(&state.cached_audience_bin)
    } else {
        Arc::clone(&state.cached_local_bin)
    };

    let safe_screen_open = state.safe_screen.is_open();
    let producer_active_live = safe_screen_open
        && !state.safe_screen.is_minimized()
        && !(live && !panic_blackout && screen_frozen);
    let shared = {
        let guard = lock_safe(&raw_source_arc);
        guard.as_ref().and_then(|raw| {
            // When Safe Screen is actively streaming live frames, WGC is event-driven and skips
            // identical static desktop frames — so any non-invalidated buffer is still current.
            let is_fresh =
                producer_active_live || raw.captured_at.elapsed() < Duration::from_millis(2000);
            is_fresh.then(|| {
                (
                    raw.seq,
                    Arc::clone(&raw.bgra),
                    raw.width,
                    raw.height,
                    raw.masked_regions,
                    raw.latency_ms,
                )
            })
        })
    };

    if let Some((seq, bgra, w, h, masked_regions, latency_ms)) = shared {
        let seq_u32 = (seq as u32).max(1);
        if last_seq == Some(seq_u32) {
            // Frame unchanged since last paint: 0-byte no-op keeps 60 FPS loop at ~0% idle CPU!
            return Ok(tauri::ipc::Response::new(Vec::new()));
        }
        {
            let cache = lock_safe(&bin_cache_arc);
            if let Some((c_seq, c_w, ref bytes)) = *cache {
                if c_seq == seq && c_w == target_w {
                    return Ok(tauri::ipc::Response::new(bytes.clone()));
                }
            }
        }
        let cache_clone = Arc::clone(&bin_cache_arc);
        let bytes = tauri::async_runtime::spawn_blocking(move || {
            let encoded = capture::encode_bgra_to_binary_preview(
                &bgra,
                w,
                h,
                target_w,
                masked_regions,
                latency_ms,
                seq_u32,
            )?;
            *lock_safe(&cache_clone) = Some((seq, target_w, encoded.clone()));
            Some(encoded)
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some(b) = bytes {
            return Ok(tauri::ipc::Response::new(b));
        }
    }

    // Fallback on-demand capture when Safe Screen is closed or cache was just invalidated
    let rules = lock_safe(&state.rules).clone();
    let strategy = *lock_safe(&state.strategy);
    let cover_style = *lock_safe(&state.cover_style);
    let hide_notifications = *lock_safe(&state.hide_notifications);
    let hide_openscreen_taskbar = (live && strategy == ProtectionStrategy::Allowlist)
        || should_hide_openscreen_from_audience(
            *lock_safe(&state.capture_bypass_enabled),
            live,
            &rules,
        );
    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
    let clean_bg_arc = Arc::clone(&state.clean_bg);
    let taskbar_cache_arc = Arc::clone(&state.taskbar_cache);

    let fallback = tauri::async_runtime::spawn_blocking(move || {
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let any_taskbar_hide = hide_openscreen_taskbar
            || strategy == ProtectionStrategy::Allowlist
            || rules
                .iter()
                .any(|r| r.enabled && r.mode == RedactionMode::Hide);
        let taskbar_buttons = lock_safe(&taskbar_cache_arc).get_or_refresh(any_taskbar_hide);
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let mut bg = lock_safe(&clean_bg_arc);
        let req = capture::CaptureRequest {
            rules: &rules,
            detected_apps: &detected,
            safe_screen_visible_rects: &safe_screen_visible,
            taskbar_rect,
            taskbar_clock_rect,
            taskbar_buttons: &taskbar_buttons,
            hide_openscreen_taskbar,
            strategy,
            cover_style,
            hide_notifications,
            drop_if_mid_capture_appearance: false,
            capture_unredacted_local_max_width: 0,
            live,
            panic_blackout,
            audience_view,
            // Preserve 1280px clean_bg resolution on audience fallback so Stealth Hide stays sharp
            max_width: if audience_view { 1280 } else { target_w },
        };
        let raw = capture::capture_and_redact_raw(&req, &mut bg)?;
        capture::encode_bgra_to_binary_preview(
            &raw.bgra,
            raw.width,
            raw.height,
            target_w,
            raw.masked_regions,
            raw.latency_ms,
            0,
        )
    })
    .await
    .map_err(|e| e.to_string())?;

    Ok(tauri::ipc::Response::new(fallback.unwrap_or_default()))
}

#[tauri::command]
fn set_strategy(
    app: AppHandle,
    state: State<'_, AppState>,
    strategy: ProtectionStrategy,
) -> ProtectionStrategy {
    *lock_safe(&state.strategy) = strategy;
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    strategy
}

#[tauri::command]
fn set_cover_style(app: AppHandle, state: State<'_, AppState>, style: CoverStyle) -> CoverStyle {
    *lock_safe(&state.cover_style) = style;
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    style
}

#[tauri::command]
fn set_hide_notifications(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> bool {
    *lock_safe(&state.hide_notifications) = enabled;
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    enabled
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
                        state.invalidate_frame_caches();
                        let _ = app.emit("openscreen://panic-changed", next);
                        let _ = app.emit("openscreen://state-changed", ());
                    } else if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyB) {
                        let next = !*lock_safe(&state.capture_bypass_enabled);
                        let _ = set_capture_bypass_inner(app, &state, next);
                    } else if *shortcut == freeze_sc
                        && *lock_safe(&state.freeze_enabled)
                        && !*lock_safe(&state.freeze_recording)
                    {
                        let app_handle = app.clone();
                        std::thread::spawn(move || {
                            let st = app_handle.state::<AppState>();
                            let _ = toggle_screen_freeze_inner(&app_handle, &st, true);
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
                            // Hide to System Tray + Pass-Through Screen 1 so Discord stream never drops!
                            api.prevent_close();
                            enter_pass_through_mode(&st);
                            let _ = sync_main_capture_bypass(&handle, &st);
                            let _ = main_win_clone.hide();
                            let _ = handle.emit("openscreen://panic-changed", false);
                            let _ = handle.emit("openscreen://freeze-changed", false);
                            let _ = handle.emit("openscreen://state-changed", ());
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

            // Build Windows System Tray icon with quick live controls (Freeze, Blackout, Focus, Toasts)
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
                        if next_live {
                            resume_from_tray(&st);
                            if !st.safe_screen.is_open() {
                                let _ = st.safe_screen.open_background(app_handle.clone());
                            }
                        } else {
                            enter_pass_through_mode(&st);
                            let _ = app_handle.emit("openscreen://panic-changed", false);
                            let _ = app_handle.emit("openscreen://freeze-changed", false);
                        }
                        let _ = sync_main_capture_bypass(app_handle, &st);
                        let _ = app_handle.emit("openscreen://state-changed", ());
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
                        let next = {
                            let mut panic = lock_safe(&st.panic_blackout);
                            *panic = !*panic;
                            *panic
                        };
                        st.invalidate_frame_caches();
                        let _ = app_handle.emit("openscreen://panic-changed", next);
                        let _ = app_handle.emit("openscreen://state-changed", ());
                    }
                    "toggle_strategy" => {
                        let st = app_handle.state::<AppState>();
                        let next = match *lock_safe(&st.strategy) {
                            ProtectionStrategy::Blacklist => ProtectionStrategy::Allowlist,
                            ProtectionStrategy::Allowlist => ProtectionStrategy::Blacklist,
                        };
                        *lock_safe(&st.strategy) = next;
                        let _ = sync_main_capture_bypass(app_handle, &st);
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
            let _tray = tray_builder.build(app)?;

            let panic_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyP);
            let bypass_shortcut =
                Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyB);
            let _ = app.global_shortcut().register(panic_shortcut);
            let _ = app.global_shortcut().register(bypass_shortcut);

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
            set_capture_bypass,
            set_freeze_enabled,
            set_freeze_recording,
            set_screen_freeze,
            set_freeze_shortcut,
            set_always_on_top,
            minimize_main_window,
            toggle_maximize_main_window,
            is_main_window_maximized,
            set_live,
            set_panic_blackout,
            set_strategy,
            set_cover_style,
            set_hide_notifications,
            toggle_rule,
            set_rule_mode,
            upsert_rule,
            capture_safe_frame,
            capture_safe_frame_binary,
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
    fn test_enter_pass_through_clears_redaction_blackout_and_freeze() {
        let state = AppState::default();
        *lock_safe(&state.live) = true;
        *lock_safe(&state.panic_blackout) = true;
        *lock_safe(&state.screen_frozen) = true;

        enter_pass_through_mode(&state);

        assert!(!*lock_safe(&state.live));
        assert!(!*lock_safe(&state.panic_blackout));
        assert!(!*lock_safe(&state.screen_frozen));

        resume_from_tray(&state);
        assert!(*lock_safe(&state.live));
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
