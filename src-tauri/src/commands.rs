use crate::capture;
use crate::models::{
    CoverStyle, DetectedApp, EngineSnapshot, PreviewFrame, ProtectionRule, ProtectionStrategy,
    RedactionMode, RuleCategory,
};
use crate::shortcuts::{
    set_freeze_enabled_inner, set_screen_freeze_inner, update_freeze_shortcut_inner,
};
use crate::state::{
    auto_protect_detected_apps, build_snapshot_with_detected, close_safe_screen_inner, lock_safe,
    merged_detected_apps, open_safe_screen_inner, persist_current_settings,
    set_capture_bypass_inner, set_live_inner, set_panic_blackout_inner,
    should_hide_openscreen_from_audience, sync_main_capture_bypass, AppState, CachedFrame,
};
use crate::win32_apps;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::GlobalShortcutExt;

#[tauri::command]
pub(crate) fn get_snapshot(app: AppHandle, state: State<'_, AppState>) -> EngineSnapshot {
    let detected = merged_detected_apps(&state);
    let _ = auto_protect_detected_apps(&app, &state, &detected);
    build_snapshot_with_detected(&state, detected)
}

#[tauri::command]
pub(crate) fn list_detected_apps(state: State<'_, AppState>) -> Vec<DetectedApp> {
    merged_detected_apps(&state)
}

#[tauri::command]
pub(crate) fn set_capture_bypass(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    set_capture_bypass_inner(&app, &state, enabled)
}

#[tauri::command]
pub(crate) fn set_freeze_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    set_freeze_enabled_inner(&app, &state, enabled)
}

#[tauri::command]
pub(crate) fn set_freeze_recording(app: AppHandle, state: State<'_, AppState>, recording: bool) {
    let _cfg_guard = lock_safe(&state.shortcut_config_lock);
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
            drop(_cfg_guard);
            let _ = set_screen_freeze_inner(&app, &state, false);
            persist_current_settings(&app, &state);
            let _ = app.emit("openscreen://state-changed", ());
        }
    }
}

#[tauri::command]
pub(crate) fn set_screen_freeze(app: AppHandle, state: State<'_, AppState>, frozen: bool) -> bool {
    set_screen_freeze_inner(&app, &state, frozen)
}

#[tauri::command]
pub(crate) fn set_freeze_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    shortcut: String,
) -> Result<String, String> {
    update_freeze_shortcut_inner(&app, &state, &shortcut)
}

#[tauri::command]
pub(crate) fn set_always_on_top(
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
pub(crate) fn minimize_main_window(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        win.minimize().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn toggle_maximize_main_window(app: AppHandle) -> Result<bool, String> {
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
pub(crate) fn is_main_window_maximized(app: AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|win| win.is_maximized().ok())
        .unwrap_or(false)
}

#[tauri::command]
pub(crate) fn set_live(app: AppHandle, state: State<'_, AppState>, live: bool) -> bool {
    set_live_inner(&app, &state, live)
}

#[tauri::command]
pub(crate) fn set_panic_blackout(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> bool {
    set_panic_blackout_inner(&app, &state, enabled)
}

#[tauri::command]
pub(crate) fn toggle_rule(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Vec<ProtectionRule> {
    let strategy = *lock_safe(&state.strategy);
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(idx) = rules.iter().position(|r| r.id == id) {
            if strategy == ProtectionStrategy::Allowlist && rules[idx].category == RuleCategory::App
            {
                rules[idx].allowlisted = !rules[idx].allowlisted;
            } else {
                let next_enabled = !rules[idx].enabled;
                if !next_enabled && rules[idx].category == RuleCategory::Tab {
                    rules.remove(idx);
                } else {
                    rules[idx].enabled = next_enabled;
                }
            }
        }
        rules.clone()
    };
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
pub(crate) fn set_rule_mode(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    mode: RedactionMode,
) -> Vec<ProtectionRule> {
    let strategy = *lock_safe(&state.strategy);
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(rule) = rules.iter_mut().find(|r| r.id == id) {
            if strategy == ProtectionStrategy::Allowlist && rule.category == RuleCategory::App {
                rule.allowlisted = true;
            } else {
                rule.mode = mode;
                rule.enabled = true;
            }
        }
        rules.clone()
    };
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
pub(crate) fn upsert_rule(
    app: AppHandle,
    state: State<'_, AppState>,
    mut rule: ProtectionRule,
) -> Vec<ProtectionRule> {
    rule.normalize();
    if matches!(rule.category, RuleCategory::Ocr | RuleCategory::System)
        || (rule.match_process.is_none() && rule.match_title_contains.is_none())
    {
        return lock_safe(&state.rules).clone();
    }
    let strategy = *lock_safe(&state.strategy);
    let updated = {
        let mut rules = lock_safe(&state.rules);
        if let Some(existing) = rules.iter_mut().find(|r| {
            r.id == rule.id
                || (r.category == RuleCategory::Tab
                    && rule.category == RuleCategory::Tab
                    && r.match_title_contains == rule.match_title_contains
                    && r.match_process == rule.match_process)
                || (r.match_process.is_some()
                    && r.match_process == rule.match_process
                    && r.category == rule.category
                    && r.match_title_contains == rule.match_title_contains)
        }) {
            // Preserve the inactive strategy's flag so upserts from one strategy never
            // silently clobber the user's selections in the other strategy.
            let prev_enabled = existing.enabled;
            let prev_allowlisted = existing.allowlisted;
            *existing = rule;
            if existing.category == RuleCategory::App {
                if strategy == ProtectionStrategy::Blacklist {
                    existing.allowlisted = prev_allowlisted;
                } else {
                    existing.enabled = prev_enabled;
                }
            }
        } else {
            if rule.category == RuleCategory::App {
                if strategy == ProtectionStrategy::Blacklist {
                    rule.allowlisted = false;
                } else {
                    rule.enabled = false;
                }
            }
            rules.push(rule);
        }
        rules.clone()
    };
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    updated
}

#[tauri::command]
pub(crate) async fn capture_safe_frame(
    state: State<'_, AppState>,
    audience_view: bool,
    max_width: Option<u32>,
) -> Result<Option<PreviewFrame>, String> {
    let target_w = max_width.unwrap_or(640).clamp(480, 1280);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    if live && !panic_blackout && screen_frozen && audience_view {
        let frozen_scene_gen = state.scene_gen.load(Ordering::Acquire);
        let frozen_arc = Arc::clone(&state.frozen_state);
        let frozen_seq_arc = Arc::clone(&state.frozen_frame_seq);
        let frozen_present_arc = Arc::clone(&state.frozen_needs_present);
        let updated = tauri::async_runtime::spawn_blocking(move || {
            let snapshot = {
                let mut guard = lock_safe(&frozen_arc);
                guard.as_mut().map(|frozen| {
                    let (_, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
                    let seq = if changed {
                        frozen_present_arc.store(true, Ordering::Release);
                        frozen_seq_arc
                            .fetch_add(1, Ordering::AcqRel)
                            .wrapping_add(1)
                    } else {
                        frozen_seq_arc.load(Ordering::Acquire)
                    };
                    (
                        seq,
                        frozen.bgra.clone(),
                        frozen.width,
                        frozen.height,
                        frozen.masked_regions,
                    )
                })
            };
            snapshot.and_then(|(seq, bgra, w, h, masked)| {
                capture::encode_bgra_to_preview_scaled(&bgra, w, h, target_w, masked, 0.5)
                    .map(|frame| (seq, frame))
            })
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some((captured_frozen_seq, frame)) = updated {
            if state.scene_gen.load(Ordering::Acquire) == frozen_scene_gen
                && state.frozen_frame_seq.load(Ordering::Acquire) == captured_frozen_seq
                && !*lock_safe(&state.panic_blackout)
                && *lock_safe(&state.live)
                && *lock_safe(&state.screen_frozen)
            {
                return Ok(Some(frame));
            }
            return Ok(None);
        }
    }

    let cache_arc = if audience_view {
        Arc::clone(&state.cached_audience_frame)
    } else {
        Arc::clone(&state.cached_local_frame)
    };

    {
        let current_gen = state.scene_gen.load(Ordering::Acquire);
        let cache = lock_safe(&cache_arc);
        if let Some(ref c) = *cache {
            if c.scene_gen == current_gen
                && c.max_width >= target_w
                && c.captured_at.elapsed() < Duration::from_millis(25)
            {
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
        let captured_gen = state.scene_gen.load(Ordering::Acquire);
        let live = *lock_safe(&state.live);
        let panic_blackout = *lock_safe(&state.panic_blackout);
        let screen_frozen = *lock_safe(&state.screen_frozen);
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
                    if c.scene_gen == captured_gen && c.source_seq == seq && c.max_width >= target_w
                    {
                        return Ok(Some(c.frame.clone()));
                    }
                }
            }
            let cache_clone = Arc::clone(&cache_arc);
            let scene_gen_arc = Arc::clone(&state.scene_gen);
            let encoded = tauri::async_runtime::spawn_blocking(move || {
                let frame = capture::encode_bgra_to_preview_scaled(
                    &bgra,
                    w,
                    h,
                    target_w,
                    masked_regions,
                    latency_ms,
                )?;
                if scene_gen_arc.load(Ordering::Acquire) == captured_gen {
                    *lock_safe(&cache_clone) = Some(CachedFrame {
                        scene_gen: captured_gen,
                        captured_at: Instant::now(),
                        max_width: target_w,
                        source_seq: seq,
                        frame: frame.clone(),
                    });
                }
                Some(frame)
            })
            .await
            .map_err(|e| e.to_string())?;
            return Ok(encoded.filter(|_| {
                !audience_view
                    || (state.scene_gen.load(Ordering::Acquire) == captured_gen
                        && *lock_safe(&state.panic_blackout) == panic_blackout
                        && *lock_safe(&state.live) == live
                        && *lock_safe(&state.screen_frozen) == screen_frozen)
            }));
        }
    }

    // Short-circuit solid black preview when Panic Blackout is active so preview never stalls
    // or falls back to desktop capture while Safe Screen is closed or during UAC/lock screen.
    if panic_blackout && audience_view {
        let th = ((target_w as f32) * (9.0 / 16.0)).round().max(1.0) as u32;
        let mut black = vec![0u8; (target_w as usize) * (th as usize) * 4];
        for px in black.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        return Ok(capture::encode_bgra_to_preview_scaled(
            &black, target_w, th, target_w, 1, 0.1,
        ));
    }

    // Re-read live/blackout/freeze alongside `captured_gen` right before fallback capture so
    // any transition during prior `.await`s never leaks a Pass-Through or post-freeze frame.
    let captured_gen = state.scene_gen.load(Ordering::Acquire);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);
    if audience_view && (panic_blackout || (live && screen_frozen)) {
        return Ok(None);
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
    let clean_bg_dirty_arc = Arc::clone(&state.clean_bg_dirty);
    let taskbar_cache_arc = Arc::clone(&state.taskbar_cache);
    let fps_arc = Arc::clone(&state.fps_tracker);
    let latency_arc = Arc::clone(&state.last_latency_ms);
    let scene_gen_arc = Arc::clone(&state.scene_gen);

    let frame = tauri::async_runtime::spawn_blocking(move || {
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let any_taskbar_hide = live
            && (hide_openscreen_taskbar
                || strategy == ProtectionStrategy::Allowlist
                || rules
                    .iter()
                    .any(|r| r.enabled && r.mode == RedactionMode::Hide));
        let taskbar_buttons = lock_safe(&taskbar_cache_arc).get_or_refresh(any_taskbar_hide);
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let out = {
            let mut bg = lock_safe(&clean_bg_arc);
            if scene_gen_arc.load(Ordering::Acquire) != captured_gen {
                None
            } else {
                if clean_bg_dirty_arc.swap(false, Ordering::AcqRel) {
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
                    panic_blackout,
                    audience_view,
                    // Preserve 1280px clean_bg resolution on audience fallback so Stealth Hide stays sharp
                    max_width: if audience_view { 1280 } else { target_w },
                };
                let res = capture::capture_and_redact_with_frozen_state(&req, &mut bg);
                if scene_gen_arc.load(Ordering::Acquire) != captured_gen {
                    bg.reset();
                    None
                } else {
                    res
                }
            }
        };

        if let Some((f, _fs)) = out {
            let now = Instant::now();
            if audience_view {
                *lock_safe(&latency_arc) = f.latency_ms;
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

            if scene_gen_arc.load(Ordering::Acquire) == captured_gen {
                *lock_safe(&cache_arc) = Some(CachedFrame {
                    scene_gen: captured_gen,
                    captured_at: now,
                    max_width: target_w,
                    source_seq: 0,
                    frame: f.clone(),
                });
            }

            Some(f)
        } else {
            None
        }
    })
    .await
    .map_err(|e| e.to_string())?;

    if audience_view
        && (state.scene_gen.load(Ordering::Acquire) != captured_gen
            || *lock_safe(&state.panic_blackout) != panic_blackout
            || *lock_safe(&state.live) != live
            || *lock_safe(&state.screen_frozen) != screen_frozen)
    {
        return Ok(None);
    }

    Ok(frame)
}

/// Zero-Base64 binary preview command returning raw `tauri::ipc::Response` bytes:
/// `[masked_regions: u32 LE, latency_ms_x10: u32 LE, seq: u32 LE, jpeg_bytes...]`.
/// Returns an empty `0`-byte buffer when `last_seq` already matches the latest frame seq,
/// enabling buttery 60 FPS live preview with ~0% idle CPU and flat WebView2 RAM.
#[tauri::command]
pub(crate) async fn capture_safe_frame_binary(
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
        let frozen_scene_gen = state.scene_gen.load(Ordering::Acquire);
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
                        frozen_seq_arc
                            .fetch_add(1, Ordering::AcqRel)
                            .wrapping_add(1)
                    } else {
                        frozen_seq_arc.load(Ordering::Acquire)
                    };
                    // High bit distinguishes frozen sequence numbers from live stream sequences
                    let seq_u32 = ((seq as u32) & 0x7FFF_FFFF).max(1) | 0x8000_0000;
                    if last_seq == Some(seq_u32) {
                        return (seq, seq_u32, None);
                    }
                    (
                        seq,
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
                Some((seq, _, None)) => Some((seq, Vec::new())),
                Some((seq, seq_u32, Some((bgra, w, h, masked)))) => {
                    capture::encode_bgra_to_binary_preview(
                        &bgra, w, h, target_w, masked, 0.5, seq_u32,
                    )
                    .map(|bytes| (seq, bytes))
                }
                None => None,
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some((captured_frozen_seq, bytes)) = encoded_opt {
            if state.scene_gen.load(Ordering::Acquire) == frozen_scene_gen
                && state.frozen_frame_seq.load(Ordering::Acquire) == captured_frozen_seq
                && !*lock_safe(&state.panic_blackout)
                && *lock_safe(&state.live)
                && *lock_safe(&state.screen_frozen)
            {
                return Ok(tauri::ipc::Response::new(bytes));
            }
            return Ok(tauri::ipc::Response::new(Vec::new()));
        }
    }

    if !audience_view && !panic_blackout && !(live && screen_frozen) {
        let needs_wake = {
            let mut req_guard = lock_safe(&state.last_local_preview_request);
            let was_inactive = req_guard.is_none_or(|t| t.elapsed() >= Duration::from_millis(800));
            *req_guard = Some(Instant::now());
            was_inactive || lock_safe(&state.latest_local_raw).is_none()
        };
        if needs_wake {
            // Wake idle-skipping WGC/DXGI loop via dedicated wake counter so it never
            // invalidates `effective_scene_gen` or causes blackout allocation churn!
            state.capture_wake_gen.fetch_add(1, Ordering::AcqRel);
        }
    } else if !audience_view {
        *lock_safe(&state.last_local_preview_request) = Some(Instant::now());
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

    let captured_gen = state.scene_gen.load(Ordering::Acquire);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);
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
            if let Some((c_gen, c_seq, c_w, ref bytes)) = *cache {
                if c_gen == captured_gen && c_seq == seq && c_w == target_w {
                    return Ok(tauri::ipc::Response::new(bytes.clone()));
                }
            }
        }
        let cache_clone = Arc::clone(&bin_cache_arc);
        let scene_gen_arc = Arc::clone(&state.scene_gen);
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
            if scene_gen_arc.load(Ordering::Acquire) == captured_gen {
                *lock_safe(&cache_clone) = Some((captured_gen, seq, target_w, encoded.clone()));
            }
            Some(encoded)
        })
        .await
        .map_err(|e| e.to_string())?;
        if let Some(b) = bytes {
            if audience_view
                && (state.scene_gen.load(Ordering::Acquire) != captured_gen
                    || *lock_safe(&state.panic_blackout) != panic_blackout
                    || *lock_safe(&state.live) != live
                    || *lock_safe(&state.screen_frozen) != screen_frozen)
            {
                return Ok(tauri::ipc::Response::new(Vec::new()));
            }
            return Ok(tauri::ipc::Response::new(b));
        }
    }

    // Short-circuit solid black binary preview when Panic Blackout is active
    if panic_blackout && audience_view {
        let th = ((target_w as f32) * (9.0 / 16.0)).round().max(1.0) as u32;
        let mut black = vec![0u8; (target_w as usize) * (th as usize) * 4];
        for px in black.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let seq_u32 = (state.audience_frame_seq.load(Ordering::Relaxed) as u32).max(1);
        if last_seq == Some(seq_u32) {
            return Ok(tauri::ipc::Response::new(Vec::new()));
        }
        let bytes =
            capture::encode_bgra_to_binary_preview(&black, target_w, th, target_w, 1, 0.1, seq_u32)
                .unwrap_or_default();
        return Ok(tauri::ipc::Response::new(bytes));
    }

    // Fallback on-demand capture when Safe Screen is closed or cache was just invalidated.
    // Re-read live/blackout/freeze right alongside `fallback_scene_gen` after prior `.await`s
    // so a concurrent mode flip can never feed stale `live = false` into desktop capture.
    let fallback_scene_gen = state.scene_gen.load(Ordering::Acquire);
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);
    if audience_view && (panic_blackout || (live && screen_frozen)) {
        return Ok(tauri::ipc::Response::new(Vec::new()));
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
    let clean_bg_dirty_arc = Arc::clone(&state.clean_bg_dirty);
    let scene_gen_arc = Arc::clone(&state.scene_gen);
    let taskbar_cache_arc = Arc::clone(&state.taskbar_cache);

    let fallback = tauri::async_runtime::spawn_blocking(move || {
        let taskbar_rect = win32_apps::get_taskbar_rect();
        let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
        let any_taskbar_hide = live
            && (hide_openscreen_taskbar
                || strategy == ProtectionStrategy::Allowlist
                || rules
                    .iter()
                    .any(|r| r.enabled && r.mode == RedactionMode::Hide));
        let taskbar_buttons = lock_safe(&taskbar_cache_arc).get_or_refresh(any_taskbar_hide);
        let detected = win32_apps::enumerate_detected_apps(std::process::id());
        let raw = {
            let mut bg = lock_safe(&clean_bg_arc);
            if scene_gen_arc.load(Ordering::Acquire) != fallback_scene_gen {
                return None;
            }
            if clean_bg_dirty_arc.swap(false, Ordering::AcqRel) {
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
                panic_blackout,
                audience_view,
                // Preserve 1280px clean_bg resolution on audience fallback so Stealth Hide stays sharp
                max_width: if audience_view { 1280 } else { target_w },
            };
            let out = capture::capture_and_redact_raw(&req, &mut bg);
            if scene_gen_arc.load(Ordering::Acquire) != fallback_scene_gen {
                bg.reset();
                return None;
            }
            out?
        };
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

    // Drop stale fallback preview if rules/strategy/blackout/live/freeze mutated mid-capture
    if audience_view
        && (state.scene_gen.load(Ordering::Acquire) != fallback_scene_gen
            || *lock_safe(&state.panic_blackout) != panic_blackout
            || *lock_safe(&state.live) != live
            || *lock_safe(&state.screen_frozen) != screen_frozen)
    {
        return Ok(tauri::ipc::Response::new(Vec::new()));
    }

    Ok(tauri::ipc::Response::new(fallback.unwrap_or_default()))
}

#[tauri::command]
pub(crate) fn set_strategy(
    app: AppHandle,
    state: State<'_, AppState>,
    strategy: ProtectionStrategy,
) -> ProtectionStrategy {
    *lock_safe(&state.strategy) = strategy;
    let _ = sync_main_capture_bypass(&app, &state);
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    strategy
}

#[tauri::command]
pub(crate) fn set_cover_style(
    app: AppHandle,
    state: State<'_, AppState>,
    style: CoverStyle,
) -> CoverStyle {
    let effective = match style {
        CoverStyle::Paused => CoverStyle::Solid,
        other => other,
    };
    *lock_safe(&state.cover_style) = effective;
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    effective
}

#[tauri::command]
pub(crate) fn set_hide_notifications(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> bool {
    *lock_safe(&state.hide_notifications) = enabled;
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
    persist_current_settings(&app, &state);
    let _ = app.emit("openscreen://state-changed", ());
    enabled
}

#[tauri::command]
pub(crate) fn open_safe_screen(app: AppHandle) -> Result<bool, String> {
    open_safe_screen_inner(&app)
}

#[tauri::command]
pub(crate) fn close_safe_screen(app: AppHandle) -> Result<bool, String> {
    close_safe_screen_inner(&app)
}

#[tauri::command]
pub(crate) fn get_mcp_config_json() -> String {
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
