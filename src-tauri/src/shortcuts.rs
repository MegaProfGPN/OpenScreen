use crate::capture;
use crate::models::{ProtectionStrategy, RedactionMode};
use crate::state::{
    auto_protect_detected_apps, lock_safe, persist_current_settings, set_capture_bypass_inner,
    set_panic_blackout_inner, should_hide_openscreen_from_audience, AppState, CachedFrame,
};
use crate::win32_apps;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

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

pub(crate) fn set_freeze_enabled_inner(
    app: &AppHandle,
    state: &AppState,
    enabled: bool,
) -> Result<bool, String> {
    {
        let _cfg_guard = lock_safe(&state.shortcut_config_lock);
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
        }
    }
    if !enabled {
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
    // Idempotent guard: repeated `frozen=true` keeps the existing frozen frame instead of
    // recapturing (or unfreezing on a transient capture error), and repeated `frozen=false`
    // when already live is a clean no-op.
    if frozen && prev && lock_safe(&state.frozen_state).is_some() {
        return true;
    }
    if !frozen && !prev && lock_safe(&state.frozen_state).is_none() {
        return false;
    }
    let next = if frozen {
        let live = *lock_safe(&state.live);
        if !live {
            false
        } else {
            let detected = win32_apps::enumerate_detected_apps(std::process::id());
            // Auto-protect any newly opened multitasking app before capturing the frozen frame
            auto_protect_detected_apps(app, state, &detected);
            // Snapshot scene_gen after auto-protect so any concurrent rule/strategy/mode mutation
            // invalidates this in-flight frozen capture before it can leak stale pixels.
            let effective_scene_gen = state.scene_gen.load(Ordering::Acquire);
            let rules = lock_safe(&state.rules).clone();
            let strategy = *lock_safe(&state.strategy);
            let cover_style = *lock_safe(&state.cover_style);
            let hide_notifications = *lock_safe(&state.hide_notifications);
            let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
            let taskbar_rect = win32_apps::get_taskbar_rect();
            let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
            let hide_openscreen_taskbar = (live && strategy == ProtectionStrategy::Allowlist)
                || should_hide_openscreen_from_audience(
                    *lock_safe(&state.capture_bypass_enabled),
                    live,
                    &rules,
                );
            let any_taskbar_hide = live
                && (hide_openscreen_taskbar
                    || strategy == ProtectionStrategy::Allowlist
                    || rules
                        .iter()
                        .any(|r| r.enabled && r.mode == RedactionMode::Hide));
            let taskbar_buttons = lock_safe(&state.taskbar_cache).get_or_refresh(any_taskbar_hide);
            let captured = {
                let mut bg = lock_safe(&state.clean_bg);
                if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen {
                    None
                } else {
                    if state.clean_bg_dirty.swap(false, Ordering::AcqRel) {
                        bg.reset();
                    }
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
                        max_width: capture::MAX_CAPTURE_WIDTH,
                    };
                    let out = capture::capture_and_redact_with_frozen_state(&req, &mut bg);
                    if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen {
                        bg.reset();
                        None
                    } else {
                        out
                    }
                }
            };

            if let Some((preview, fs)) = captured {
                let bgra = fs.bgra.clone();
                let w = fs.width;
                let h = fs.height;
                let _pub_guard = lock_safe(&state.publish_lock);
                // Abort if rules, strategy, cover style, or live state changed mid-capture so
                // a frame captured under stale protection settings is never frozen or shown.
                if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen
                    || !*lock_safe(&state.live)
                {
                    *lock_safe(&state.screen_frozen) = false;
                    *lock_safe(&state.frozen_state) = None;
                    false
                } else {
                    *lock_safe(&state.frozen_state) = Some(fs);
                    *lock_safe(&state.latest_local_raw) = None;
                    state.frozen_frame_seq.fetch_add(1, Ordering::AcqRel);
                    // Set `screen_frozen = true` BEFORE pushing so no live producer frame can race past!
                    *lock_safe(&state.screen_frozen) = true;
                    if !*lock_safe(&state.panic_blackout) {
                        *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                            scene_gen: state.scene_gen.load(Ordering::Acquire),
                            captured_at: Instant::now(),
                            max_width: capture::MAX_CAPTURE_WIDTH,
                            source_seq: 0,
                            frame: preview,
                        });
                        state.safe_screen.push_frame(bgra, w, h);
                        state.frozen_needs_present.store(false, Ordering::Release);
                    } else {
                        state.frozen_needs_present.store(true, Ordering::Release);
                    }
                    true
                }
            } else {
                // Capture failed: do not report Frozen while live stream continues
                let _pub_guard = lock_safe(&state.publish_lock);
                *lock_safe(&state.screen_frozen) = false;
                *lock_safe(&state.frozen_state) = None;
                false
            }
        }
    } else {
        let _pub_guard = lock_safe(&state.publish_lock);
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

    {
        let _cfg_guard = lock_safe(&state.shortcut_config_lock);
        let is_armed = *lock_safe(&state.freeze_enabled);
        let is_recording = *lock_safe(&state.freeze_recording);
        let old_sc = *lock_safe(&state.freeze_shortcut_parsed);

        if is_armed && new_sc != old_sc {
            // Test-register `new_sc` BEFORE unregistering `old_sc` so a claimed shortcut fails
            // cleanly without disturbing the active binding or disarming Freeze (idempotent).
            if let Err(err) = app.global_shortcut().register(new_sc) {
                return Err(format!("Could not register shortcut {canonical}: {err}"));
            }
            if is_recording {
                // Keep unregistered until `set_freeze_recording(false)` completes
                let _ = app.global_shortcut().unregister(new_sc);
            } else {
                let _ = app.global_shortcut().unregister(old_sc);
            }
        }

        *lock_safe(&state.freeze_shortcut_parsed) = new_sc;
        *lock_safe(&state.freeze_shortcut) = canonical.clone();
    }
    persist_current_settings(app, state);
    let _ = app.emit("openscreen://state-changed", ());
    Ok(canonical)
}

pub(crate) fn build_global_shortcut_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state() != ShortcutState::Pressed {
                return;
            }
            let state = app.state::<AppState>();
            let freeze_sc = *lock_safe(&state.freeze_shortcut_parsed);

            if shortcut.matches(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyP) {
                let next = !*lock_safe(&state.panic_blackout);
                let _ = set_panic_blackout_inner(app, &state, next);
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
        .build()
}
