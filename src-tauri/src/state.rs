use crate::capture::{self, FrozenState, TaskbarButtonCache};
use crate::models::{
    auto_register_new_apps, default_rules, CoverStyle, DetectedApp, EngineSnapshot, PreviewFrame,
    ProtectionRule, ProtectionStrategy, RedactionMode,
};
use crate::persistence::{default_freeze_shortcut, PersistedSettings};
use crate::redactor::CleanBackground;
use crate::safe_screen_window::SafeScreenHandle;
use crate::win32_apps;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};

pub(crate) fn lock_safe<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct CachedFrame {
    pub scene_gen: u64,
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

pub type BinaryPreviewCache = Arc<Mutex<Option<(u64, u64, u32, Vec<u8>)>>>;

pub struct AppState {
    pub live: Mutex<bool>,
    pub panic_blackout: Mutex<bool>,
    pub panic_shortcut_registered: AtomicBool,
    pub bypass_shortcut_registered: AtomicBool,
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
    pub clean_bg_dirty: Arc<AtomicBool>,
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
    pub scene_gen: Arc<std::sync::atomic::AtomicU64>,
    /// Separate wakeup counter for idle-skipping WGC/DXGI when local preview requests frames;
    /// NEVER invalidates `effective_scene_gen` or `last_blackout_gen`.
    pub capture_wake_gen: std::sync::atomic::AtomicU64,
    pub last_blackout_gen: std::sync::atomic::AtomicU64,
    pub last_local_preview_request: Mutex<Option<Instant>>,
    pub frozen_state: Arc<Mutex<Option<FrozenState>>>,
    pub frozen_frame_seq: Arc<std::sync::atomic::AtomicU64>,
    pub frozen_needs_present: Arc<AtomicBool>,
    pub freeze_transition_lock: Mutex<()>,
    /// Serializes global-shortcut registration/unregistration across recording, arming, and rebinding.
    pub shortcut_config_lock: Mutex<()>,
    /// Serializes final frame publication (`latest_audience_raw` + `SafeScreenHandle::push_frame_shared`)
    /// so in-flight live/frozen frames can NEVER overwrite an active Panic Blackout (or vice versa).
    pub publish_lock: Mutex<()>,
    pub fps_tracker: Arc<Mutex<FpsTracker>>,
    pub last_latency_ms: Arc<Mutex<f32>>,
    pub last_persist_error: Mutex<Option<String>>,
    pub quitting: AtomicBool,
}

/// Resumes live privacy protection when the user reopens OpenScreen from the System Tray.
pub(crate) fn resume_from_tray(state: &AppState) {
    let _pub_guard = lock_safe(&state.publish_lock);
    *lock_safe(&state.live) = true;
    state.invalidate_clean_background();
    state.invalidate_frame_caches();
}

/// Centralized Panic Blackout toggle used by UI commands, global shortcut, tray, and MCP.
/// Serialized via `publish_lock` so concurrent `true`/`false` calls or in-flight producer/freeze
/// frames can NEVER overwrite an active solid-black blackout frame!
pub(crate) fn set_panic_blackout_inner(app: &AppHandle, state: &AppState, enabled: bool) -> bool {
    {
        let _pub_guard = lock_safe(&state.publish_lock);
        *lock_safe(&state.panic_blackout) = enabled;
        state.invalidate_frame_caches();
        if enabled {
            let (w, h) = (1280u32, 720u32);
            let mut black = vec![0u8; (w as usize) * (h as usize) * 4];
            for px in black.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            let bgra = Arc::new(black);
            let seq = state.audience_frame_seq.fetch_add(1, Ordering::Relaxed);
            let gen = state.scene_gen.load(Ordering::Acquire);
            *lock_safe(&state.latest_audience_raw) = Some(LatestRawAudienceFrame {
                seq,
                captured_at: Instant::now(),
                bgra: Arc::clone(&bgra),
                width: w,
                height: h,
                masked_regions: 1,
                latency_ms: 0.1,
            });
            state.last_blackout_gen.store(gen, Ordering::Release);
            state.safe_screen.push_frame_shared(bgra, w, h);
        }
    }
    let _ = app.emit("openscreen://panic-changed", enabled);
    let _ = app.emit("openscreen://state-changed", ());
    enabled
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

    pub(crate) fn invalidate_clean_background(&self) {
        self.clean_bg_dirty.store(true, Ordering::Release);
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
            panic_shortcut_registered: AtomicBool::new(false),
            bypass_shortcut_registered: AtomicBool::new(false),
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
            clean_bg_dirty: Arc::new(AtomicBool::new(false)),
            taskbar_cache: Arc::new(Mutex::new(TaskbarButtonCache::default())),
            cached_audience_frame: Arc::new(Mutex::new(None)),
            cached_local_frame: Arc::new(Mutex::new(None)),
            cached_audience_bin: Arc::new(Mutex::new(None)),
            cached_local_bin: Arc::new(Mutex::new(None)),
            latest_audience_raw: Arc::new(Mutex::new(None)),
            latest_local_raw: Arc::new(Mutex::new(None)),
            audience_frame_seq: std::sync::atomic::AtomicU64::new(1),
            local_frame_seq: std::sync::atomic::AtomicU64::new(1),
            scene_gen: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            capture_wake_gen: std::sync::atomic::AtomicU64::new(1),
            last_blackout_gen: std::sync::atomic::AtomicU64::new(0),
            last_local_preview_request: Mutex::new(None),
            frozen_state: Arc::new(Mutex::new(None)),
            frozen_frame_seq: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            frozen_needs_present: Arc::new(AtomicBool::new(false)),
            freeze_transition_lock: Mutex::new(()),
            shortcut_config_lock: Mutex::new(()),
            publish_lock: Mutex::new(()),
            fps_tracker: Arc::new(Mutex::new(FpsTracker::default())),
            last_latency_ms: Arc::new(Mutex::new(0.0)),
            last_persist_error: Mutex::new(None),
            quitting: AtomicBool::new(false),
        }
    }
}

pub(crate) fn settings_file_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("settings.json"))
}

pub(crate) fn persist_settings_to_path(state: &AppState, path: &Path) -> Result<(), String> {
    // Acquire the persistence save lock BEFORE snapshotting AppState so concurrent writers
    // can never flush an older snapshot over a newer one.
    let res = crate::persistence::save_settings_with_lock(path, || PersistedSettings {
        capture_bypass_enabled: *lock_safe(&state.capture_bypass_enabled),
        always_on_top: *lock_safe(&state.always_on_top),
        freeze_enabled: *lock_safe(&state.freeze_enabled),
        freeze_shortcut: lock_safe(&state.freeze_shortcut).clone(),
        strategy: *lock_safe(&state.strategy),
        cover_style: *lock_safe(&state.cover_style),
        hide_notifications: *lock_safe(&state.hide_notifications),
        rules: lock_safe(&state.rules).clone(),
    });
    match &res {
        Ok(()) => {
            *lock_safe(&state.last_persist_error) = None;
        }
        Err(err) => {
            eprintln!(
                "[OpenScreen] Failed to save settings at {}: {err}",
                path.display()
            );
            *lock_safe(&state.last_persist_error) = Some(err.clone());
        }
    }
    res
}

pub(crate) fn persist_current_settings(app: &AppHandle, state: &AppState) {
    let Some(path) = settings_file_path(app) else {
        *lock_safe(&state.last_persist_error) =
            Some("Could not resolve OpenScreen settings directory".into());
        let _ = app.emit("openscreen://state-changed", ());
        return;
    };
    let had_err = lock_safe(&state.last_persist_error).is_some();
    let res = persist_settings_to_path(state, &path);
    if res.is_err() || had_err {
        let _ = app.emit("openscreen://state-changed", ());
    }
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

pub(crate) fn capture_identities(pre: &[DetectedApp], post: &[DetectedApp]) -> Vec<DetectedApp> {
    // Deduplicating by HWND alone discards new process and hosted-app identities.
    let mut union = post.to_vec();
    for p in pre {
        if !union.contains(p) {
            union.push(p.clone());
        }
    }
    union
}

/// Auto-enables protection for any newly opened app during multitasking (when in `Blacklist`
/// mode) so its toggle is ON immediately without waiting for the user to click it manually.
/// Fast zero-write path when all detected apps already have a rule (enabled or opted-out).
pub(crate) fn auto_protect_detected_apps(
    app: &AppHandle,
    state: &AppState,
    detected: &[DetectedApp],
) -> Vec<ProtectionRule> {
    let (changed, rules_snapshot) = {
        let strategy = *lock_safe(&state.strategy);
        let mut rules = lock_safe(&state.rules);
        let did_change = auto_register_new_apps(&mut rules, detected, strategy);
        (did_change, rules.clone())
    };
    if changed {
        state.invalidate_clean_background();
        state.invalidate_frame_caches();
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
    let persist_error = lock_safe(&state.last_persist_error).clone();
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
        panic_shortcut_registered: state.panic_shortcut_registered.load(Ordering::Acquire),
        bypass_shortcut_registered: state.bypass_shortcut_registered.load(Ordering::Acquire),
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
        persist_error,
        rules,
        detected_apps: detected,
    }
}

/// Renders one fresh audience frame (or live-clock-patched frozen frame) directly for the
/// native Win32 `OpenScreen Safe Screen` window, skipping JPEG encoding on the hot path and
/// sharing the zero-copy BGRA `Arc` with the Broadcast Studio preview monitor.
pub(crate) fn render_native_safe_screen_frame(
    app: &AppHandle,
    expected_gen: u64,
) -> Option<(Arc<Vec<u8>>, u32, u32)> {
    let state = app.state::<AppState>();
    let live = *lock_safe(&state.live);
    let panic_blackout = *lock_safe(&state.panic_blackout);
    let screen_frozen = *lock_safe(&state.screen_frozen);

    // Panic Blackout short-circuit: NEVER depend on desktop capture, never drop on mid-capture
    // window appearance, and never let Freeze or Pass-Through supersede solid black output.
    if panic_blackout {
        let _pub_guard = lock_safe(&state.publish_lock);
        if !*lock_safe(&state.panic_blackout) {
            return None;
        }
        let gen = state.scene_gen.load(Ordering::Acquire);
        if state.last_blackout_gen.load(Ordering::Acquire) == gen
            && lock_safe(&state.latest_audience_raw).is_some()
        {
            return None;
        }
        let (w, h) = (1280u32, 720u32);
        let mut black = vec![0u8; (w as usize) * (h as usize) * 4];
        for px in black.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        let bgra = Arc::new(black);
        let seq = state.audience_frame_seq.fetch_add(1, Ordering::Relaxed);
        *lock_safe(&state.latest_audience_raw) = Some(LatestRawAudienceFrame {
            seq,
            captured_at: Instant::now(),
            bgra: Arc::clone(&bgra),
            width: w,
            height: h,
            masked_regions: 1,
            latency_ms: 0.1,
        });
        state.last_blackout_gen.store(gen, Ordering::Release);
        if state.safe_screen.generation.load(Ordering::SeqCst) == expected_gen {
            state.safe_screen.push_frame_shared(Arc::clone(&bgra), w, h);
        }
        return Some((bgra, w, h));
    }

    if live && screen_frozen {
        let mut guard = lock_safe(&state.frozen_state);
        if let Some(ref mut frozen) = *guard {
            let force_present = state.frozen_needs_present.swap(false, Ordering::AcqRel);
            let (preview, changed) = capture::refresh_frozen_frame_with_dirty(frozen);
            if !changed && !force_present {
                return None;
            }
            let captured_frozen_seq = if changed {
                state
                    .frozen_frame_seq
                    .fetch_add(1, Ordering::AcqRel)
                    .wrapping_add(1)
            } else {
                state.frozen_frame_seq.load(Ordering::Acquire)
            };
            let bgra = Arc::new(frozen.bgra.clone());
            let w = frozen.width;
            let h = frozen.height;
            drop(guard);
            let _pub_guard = lock_safe(&state.publish_lock);
            // Re-check blackout, live, frozen state, AND frozen_frame_seq atomically so an
            // older freeze or clock-patch tick can never overwrite a newer freeze (ABA race).
            let still_frozen = *lock_safe(&state.screen_frozen);
            let seq_matches = state.frozen_frame_seq.load(Ordering::Acquire) == captured_frozen_seq;
            if *lock_safe(&state.panic_blackout)
                || !*lock_safe(&state.live)
                || !still_frozen
                || !seq_matches
            {
                if still_frozen && seq_matches {
                    state.frozen_needs_present.store(true, Ordering::Release);
                }
                return None;
            }
            if state.safe_screen.generation.load(Ordering::SeqCst) != expected_gen {
                return None;
            }
            *lock_safe(&state.cached_audience_frame) = Some(CachedFrame {
                scene_gen: state.scene_gen.load(Ordering::Acquire),
                captured_at: Instant::now(),
                max_width: preview.width,
                source_seq: 0,
                frame: preview,
            });
            state.safe_screen.push_frame_shared(Arc::clone(&bgra), w, h);
            return Some((bgra, w, h));
        }
    }

    let capture_gen = state
        .scene_gen
        .load(Ordering::Acquire)
        .wrapping_add(state.capture_wake_gen.load(Ordering::Acquire));
    // Event-driven WGC/DXGI capture + GPU VideoProcessor downscale FIRST:
    // If desktop pixels, cursor, and scene state did not change, skips all window enumeration,
    // redaction, and D3D11 presentation for near-0% idle CPU & zero 144Hz desktop jitter!
    let raw_desktop =
        capture::capture_primary_desktop_bgra(capture::MAX_CAPTURE_WIDTH, None, capture_gen, true)?;
    let started = raw_desktop.work_started;

    let detected = if let Some((ref pre, ref post)) = raw_desktop.paired_apps {
        capture_identities(pre, post)
    } else {
        win32_apps::enumerate_detected_apps(std::process::id())
    };
    // Auto-enable any newly opened multitasking app BEFORE reading effective_scene_gen / state!
    let _ = auto_protect_detected_apps(app, &state, &detected);

    // Load effective_scene_gen BEFORE snapshotting `live`, `strategy`, and `rules` so any
    // concurrent mutation between reading state and publishing is guaranteed to abort publish.
    let effective_scene_gen = state.scene_gen.load(Ordering::Acquire);
    let live = *lock_safe(&state.live);
    let strategy = *lock_safe(&state.strategy);
    let cover_style = *lock_safe(&state.cover_style);
    let hide_notifications = *lock_safe(&state.hide_notifications);
    let rules = lock_safe(&state.rules).clone();

    let safe_screen_visible = state.safe_screen.visible_rects_for_capture();
    let taskbar_rect = win32_apps::get_taskbar_rect();
    let taskbar_clock_rect = win32_apps::get_taskbar_clock_rect();
    let want_local_preview = lock_safe(&state.last_local_preview_request)
        .is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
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

    let mut raw = {
        let mut bg = lock_safe(&state.clean_bg);
        if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen {
            return None;
        }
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
            drop_if_mid_capture_appearance: true,
            capture_unredacted_local_max_width: if want_local_preview {
                capture::MAX_CAPTURE_WIDTH
            } else {
                0
            },
            live,
            panic_blackout: false,
            audience_view: true,
            max_width: capture::MAX_CAPTURE_WIDTH,
        };
        let out = capture::redact_raw_bgra_frame(raw_desktop, &req, &mut bg, started);
        if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen {
            bg.reset();
            return None;
        }
        out?
    };
    let w = raw.width;
    let h = raw.height;
    let latency_ms = raw.latency_ms;
    let masked_regions = raw.masked_regions;
    let local_unredacted = raw.local_unredacted_bgra.take();

    // Native BGRA end-to-end: zero channel swizzle & zero extra 3.7MB copy!
    let bgra = Arc::new(raw.bgra);

    let now = Instant::now();
    {
        let _pub_guard = lock_safe(&state.publish_lock);
        // Re-check freeze, blackout, and scene_gen atomically under `publish_lock` BEFORE
        // writing shared preview caches or pushing to Safe Screen!
        if *lock_safe(&state.screen_frozen) {
            state.frozen_needs_present.store(true, Ordering::Release);
            return None;
        }
        if *lock_safe(&state.panic_blackout) {
            return None;
        }
        if state.scene_gen.load(Ordering::Acquire) != effective_scene_gen
            || *lock_safe(&state.live) != live
        {
            return None;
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

        if state.safe_screen.generation.load(Ordering::SeqCst) == expected_gen {
            state.safe_screen.push_frame_shared(Arc::clone(&bgra), w, h);
        }
    }

    *lock_safe(&state.last_latency_ms) = latency_ms;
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

    Some((bgra, w, h))
}

/// Toggles live privacy redaction (`live = true`) vs Pass-Through (`live = false`).
pub(crate) fn set_live_inner(app: &AppHandle, state: &AppState, live: bool) -> bool {
    let mut emitted_unfreeze = false;
    {
        // Hold `freeze_transition_lock -> publish_lock` (consistent with `shortcuts.rs`) so
        // flipping `live`, tearing down freeze, and bumping `scene_gen` are atomic with respect
        // to `render_native_safe_screen_frame`.
        let _freeze_guard = lock_safe(&state.freeze_transition_lock);
        let _pub_guard = lock_safe(&state.publish_lock);
        *lock_safe(&state.live) = live;
        if live {
            state.invalidate_clean_background();
        } else {
            lock_safe(&state.fps_tracker).smoothed_fps = 0.0;
            if *lock_safe(&state.screen_frozen) {
                *lock_safe(&state.screen_frozen) = false;
                *lock_safe(&state.frozen_state) = None;
                emitted_unfreeze = true;
            }
        }
        state.invalidate_frame_caches();
    }
    if emitted_unfreeze {
        let _ = app.emit("openscreen://freeze-changed", false);
    }
    if live && !state.safe_screen.is_open() {
        let _ = state.safe_screen.open_background(app.clone());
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
