use super::cursor::overlay_live_cursor_bgra;
use super::encode::encode_pixels_to_preview_scaled;
use super::gdi::{composite_window_into_clip_bgra, OccludedWindowRef};
use super::taskbar::compact_taskbar_icons;
use super::{
    capture_primary_desktop_bgra, downsample_bgra_to_bgra, scale_rect, FrozenState, RawDesktopFrame,
};
use crate::models::{
    CoverStyle, DetectedApp, PreviewFrame, ProtectionRule, ProtectionStrategy, RedactionMode,
    RuleCategory, WindowRect,
};
use crate::redactor::{
    apply_blackout, apply_blur, apply_cover_with_style_bgra, compute_visible_rects, CleanBackground,
};
use crate::win32_apps::{
    is_openscreen_taskbar_button, is_windows_notification_toast,
    taskbar_button_matches_rule_strict, taskbar_button_matches_rule_with_apps, TaskbarAppButton,
};
use std::time::Instant;

pub struct RedactedRawFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    pub masked_regions: usize,
    pub latency_ms: f32,
    /// Optional unredacted compact BGRA copy (with live cursor) produced ONLY while the user is
    /// actively viewing the `My screen` preview tab — zero extra desktop capture!
    pub local_unredacted_bgra: Option<(Vec<u8>, u32, u32)>,
}

pub struct CaptureRequest<'a> {
    pub rules: &'a [ProtectionRule],
    pub detected_apps: &'a [DetectedApp],
    pub safe_screen_visible_rects: &'a [WindowRect],
    pub taskbar_rect: Option<WindowRect>,
    pub taskbar_clock_rect: Option<WindowRect>,
    pub taskbar_buttons: &'a [TaskbarAppButton],
    pub hide_openscreen_taskbar: bool,
    pub strategy: ProtectionStrategy,
    pub cover_style: CoverStyle,
    pub hide_notifications: bool,
    pub drop_if_mid_capture_appearance: bool,
    /// When > 0, also extracts a compact unredacted BGRA copy at this max width BEFORE applying
    /// Blur/Cover/Hide so the `My screen` preview tab runs at high FPS without extra captures.
    pub capture_unredacted_local_max_width: u32,
    pub live: bool,
    pub panic_blackout: bool,
    pub audience_view: bool,
    pub max_width: u32,
}

#[derive(Debug, Clone)]
pub struct BracketedApps {
    pub apps: Vec<DetectedApp>,
    pub protected_transitioned: bool,
    pub protected_appeared_mid_capture: bool,
}

/// Resolves the effective redaction mode for `app` under the active `strategy` (`Blacklist` vs
/// `Allowlist` / Focus mode), prioritizing Windows Toast Notification Auto-Shield and explicit
/// browser-tab rules (`RuleCategory::Tab`).
pub fn resolve_effective_redaction_mode(
    app: &DetectedApp,
    rules: &[ProtectionRule],
    strategy: ProtectionStrategy,
    hide_notifications: bool,
) -> Option<RedactionMode> {
    if app.is_minimized || !app.rect.is_valid() {
        return None;
    }

    // 1. Notification Toast Auto-Shield: hide Windows toast popups automatically
    if is_windows_notification_toast(app) {
        return hide_notifications.then_some(RedactionMode::Hide);
    }

    if crate::models::unresolved_host(app) {
        // Do not persist arbitrary window titles as identities.
        return Some(RedactionMode::Hide);
    }

    // Show only must deny the whole window before any weaker tab effect.
    if strategy == ProtectionStrategy::Allowlist
        && !rules.iter().any(|r| r.matches_allowlisted_app(app))
    {
        return Some(RedactionMode::Hide);
    }

    // Tab rules still protect explicitly allowed browsers.
    if let Some(tab_rule) = rules
        .iter()
        .find(|r| r.enabled && r.category == RuleCategory::Tab && r.matches_app(app))
    {
        return Some(tab_rule.mode);
    }

    // 3. App-level strategy: Blacklist ("Hide selected") vs Allowlist ("Show only selected")
    match strategy {
        ProtectionStrategy::Blacklist => rules
            .iter()
            .find(|r| r.enabled && r.category == RuleCategory::App && r.matches_app(app))
            .map(|r| r.mode),
        ProtectionStrategy::Allowlist => None,
    }
}

/// Merges window snapshots taken immediately BEFORE (`pre`) and immediately AFTER (`post`) capture
/// so a protected window that unminimizes, launches, moves, or closes mid-capture can NEVER flash
/// unredacted on the audience stream or poison `CleanBackground`.
pub fn merge_bracketed_apps(
    pre: &[DetectedApp],
    post: &[DetectedApp],
    rules: &[ProtectionRule],
) -> BracketedApps {
    merge_bracketed_apps_with_strategy(pre, post, rules, ProtectionStrategy::Blacklist, true)
}

pub fn merge_bracketed_apps_with_strategy(
    pre: &[DetectedApp],
    post: &[DetectedApp],
    rules: &[ProtectionRule],
    strategy: ProtectionStrategy,
    hide_notifications: bool,
) -> BracketedApps {
    if pre == post {
        return BracketedApps {
            apps: post.to_vec(),
            protected_transitioned: false,
            protected_appeared_mid_capture: false,
        };
    }
    let mode = |app: &DetectedApp| {
        resolve_effective_redaction_mode(app, rules, strategy, hide_notifications)
    };
    let is_visible_protected = |app: &DetectedApp| mode(app).is_some();

    let pre_prot: Vec<(isize, u32, WindowRect, RedactionMode)> = pre
        .iter()
        .filter_map(|a| mode(a).map(|m| (a.hwnd, a.pid, a.rect, m)))
        .collect();
    let post_prot: Vec<(isize, u32, WindowRect, RedactionMode)> = post
        .iter()
        .filter_map(|a| mode(a).map(|m| (a.hwnd, a.pid, a.rect, m)))
        .collect();

    let protected_appeared_mid_capture = post_prot.iter().any(|(hwnd, pid, _, _)| {
        !pre_prot
            .iter()
            .any(|(ph, pp, _, _)| ph == hwnd && pp == pid)
    });
    let mut protected_transitioned = pre_prot != post_prot;
    // A post-capture occluder only proves coverage if it was already above
    // the protected target, at the same position, before the copy.
    let mut merged = Vec::with_capacity(pre.len() + post.len());
    for (i, target) in pre
        .iter()
        .enumerate()
        .filter(|(_, a)| is_visible_protected(a))
    {
        let same = post.iter().position(|a| {
            a.hwnd == target.hwnd
                && a.pid == target.pid
                && a.rect == target.rect
                && is_visible_protected(a)
        });
        let needs_mask = same.is_none_or(|j| {
            // The copy may contain the previous tab. Keep its solid mask in
            // front when the new tab only requests Blur on the same rectangle.
            if mode(&post[j]) == Some(RedactionMode::Blur)
                && matches!(
                    mode(target),
                    Some(RedactionMode::Cover | RedactionMode::Hide)
                )
            {
                return true;
            }
            post[..j].iter().any(|above| {
                let a = above.rect;
                let b = target.rect;
                !above.is_minimized
                    && !above.is_semi_transparent
                    && a.is_valid()
                    && a.x < b.x + b.width
                    && b.x < a.x + a.width
                    && a.y < b.y + b.height
                    && b.y < a.y + a.height
                    && !pre[..i].iter().any(|old| {
                        old.hwnd == above.hwnd
                            && old.pid == above.pid
                            && old.rect == a
                            && !old.is_minimized
                            && !old.is_semi_transparent
                    })
            })
        });
        if needs_mask {
            protected_transitioned = true;
            merged.push(target.clone());
        }
    }
    merged.extend(post.iter().cloned());

    BracketedApps {
        apps: merged,
        protected_transitioned,
        protected_appeared_mid_capture,
    }
}

/// Conservatively merges `latest` desktop windows onto `last_paired` when re-emitting `last_bgra`
/// on heartbeat or `scene_gen` bump WITHOUT a new GPU frame:
/// - `post` stays strictly equal to `last_paired.1` so Z-order, `is_minimized`, `rect`, and
///   `window_title` owned by `last_bgra` can NEVER invert or be overwritten.
/// - `pre` keeps `last_paired.0` and adds any window from `latest` that is new or changed in
///   rect / visibility / title so newly opened apps are still seen by auto-protect & redaction.
pub(super) fn merge_heartbeat_paired_apps(
    last_paired: &(Vec<DetectedApp>, Vec<DetectedApp>),
    latest: Vec<DetectedApp>,
) -> (Vec<DetectedApp>, Vec<DetectedApp>) {
    let mut union_pre = last_paired.0.clone();
    for app in latest {
        // HWND, bounds and title can survive a PID or identity change.
        // Include changes to transparency and resolved UWP identity too.
        if !last_paired.1.contains(&app) && !union_pre.contains(&app) {
            union_pre.push(app);
        }
    }
    (union_pre, last_paired.1.clone())
}

/// High-FPS native-BGRA redaction pipeline operating on an already-captured `RawDesktopFrame`.
/// Skips BGRA<->RGBA conversions, JPEG encoding, and synchronous `PrintWindow`/GDI stalls so
/// the Safe Screen mirror sustains up to 120 FPS with minimal CPU & zero 144Hz desktop lag!
pub fn redact_raw_bgra_frame(
    mut frame: RawDesktopFrame,
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
    started: Instant,
) -> Option<RedactedRawFrame> {
    // Build optional unredacted `My screen` copy BEFORE redaction (only when user views `My screen`!)
    let local_unredacted_bgra = if req.capture_unredacted_local_max_width > 0 {
        let (mut l_bgra, lw, lh) = downsample_bgra_to_bgra(
            &frame.bgra,
            frame.width,
            frame.height,
            req.capture_unredacted_local_max_width,
        );
        overlay_live_cursor_bgra(&mut l_bgra, lw, lh, frame.phys_width, frame.phys_height);
        Some((l_bgra, lw, lh))
    } else {
        None
    };

    // Panic Blackout always takes top priority on the audience output — short-circuit BEFORE
    // `drop_if_mid_capture_appearance` and BEFORE `CleanBackground` updates!
    if req.audience_view && req.panic_blackout {
        apply_blackout(&mut frame.bgra);
        return Some(RedactedRawFrame {
            bgra: frame.bgra,
            width: frame.width,
            height: frame.height,
            phys_width: frame.phys_width,
            phys_height: frame.phys_height,
            masked_regions: 1,
            latency_ms: started.elapsed().as_secs_f32() * 1000.0,
            local_unredacted_bgra,
        });
    }

    // Freeze and one-shot previews take their rule snapshot before the copy.
    // Add private, frame-local defaults for any new arrivals. Never persist
    // during redaction and keep previously disabled rules disabled.
    let mut one_shot_rules;
    let local;
    let req = if req.live
        && req.audience_view
        && !req.drop_if_mid_capture_appearance
        && req.strategy == ProtectionStrategy::Blacklist
    {
        one_shot_rules = req.rules.to_vec();
        if let Some((pre, post)) = &frame.paired_apps {
            for window in pre.iter().chain(post) {
                if !req.detected_apps.iter().any(|p| {
                    p.hwnd == window.hwnd
                        && p.pid == window.pid
                        && p.process_name == window.process_name
                        && p.display_name == window.display_name
                        && p.window_title == window.window_title
                        && p.is_minimized == window.is_minimized
                }) {
                    crate::models::auto_register_new_apps(
                        &mut one_shot_rules,
                        std::slice::from_ref(window),
                        req.strategy,
                    );
                }
            }
        }
        local = CaptureRequest {
            rules: &one_shot_rules,
            ..*req
        };
        &local
    } else {
        req
    };

    // All Windows backends attach paired snapshots. A caller supplying
    // an unpaired frame must provide the pre-capture window list.
    let (effective_apps, protected_transitioned) = if req.live && req.audience_view {
        let mut bracketed = if let Some((ref pre_slot, ref post_slot)) = frame.paired_apps {
            merge_bracketed_apps_with_strategy(
                pre_slot,
                post_slot,
                req.rules,
                req.strategy,
                req.hide_notifications,
            )
        } else {
            let post_apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
            merge_bracketed_apps_with_strategy(
                req.detected_apps,
                &post_apps,
                req.rules,
                req.strategy,
                req.hide_notifications,
            )
        };
        if bracketed.protected_appeared_mid_capture {
            if req.drop_if_mid_capture_appearance {
                return None;
            }
            // A one-shot request cannot rely on the post-only stacking order.
            // Keep all private pixels covered, even if that hides extra content.
            bracketed.apps.sort_by_key(|a| {
                resolve_effective_redaction_mode(a, req.rules, req.strategy, req.hide_notifications)
                    .is_none()
            });
        }
        (bracketed.apps, bracketed.protected_transitioned)
    } else {
        (req.detected_apps.to_vec(), false)
    };

    let sx = frame.width as f32 / frame.phys_width.max(1) as f32;
    let sy = frame.height as f32 / frame.phys_height.max(1) as f32;

    let safe_screen_scaled: Vec<WindowRect> = req
        .safe_screen_visible_rects
        .iter()
        .copied()
        .filter(WindowRect::is_valid)
        .map(|r| scale_rect(r, sx, sy))
        .filter(WindowRect::is_valid)
        .collect();

    struct ProtectedEntry {
        z_index: usize,
        mode: RedactionMode,
        visible_rects: Vec<WindowRect>,
    }

    struct UnprotectedEntry {
        z_index: usize,
        hwnd: isize,
        rect: WindowRect,
    }

    let mut upper_occluders: Vec<WindowRect> = Vec::new();
    let mut protected_entries: Vec<ProtectedEntry> = Vec::new();
    let mut unprotected_entries: Vec<UnprotectedEntry> = Vec::new();

    for (z_index, app) in effective_apps.iter().enumerate() {
        if app.is_minimized || !app.rect.is_valid() {
            continue;
        }
        let scaled = scale_rect(app.rect, sx, sy);
        if !scaled.is_valid() {
            continue;
        }

        let matched_mode =
            resolve_effective_redaction_mode(app, req.rules, req.strategy, req.hide_notifications);

        if let Some(mode) = matched_mode {
            let visible_rects = compute_visible_rects(scaled, &upper_occluders);
            if !visible_rects.is_empty() {
                protected_entries.push(ProtectedEntry {
                    z_index,
                    mode,
                    visible_rects,
                });
            }
            if !app.is_semi_transparent {
                upper_occluders.push(scaled);
            }
        } else {
            unprotected_entries.push(UnprotectedEntry {
                z_index,
                hwnd: app.hwnd,
                rect: scaled,
            });
            // Only truly opaque unprotected windows may occlude protected windows beneath them;
            // semi-transparent overlays must NOT punch unredacted holes!
            if !app.is_semi_transparent {
                upper_occluders.push(scaled);
            }
        }
    }

    let mut excluded_rects: Vec<WindowRect> = Vec::new();
    for entry in &protected_entries {
        excluded_rects.extend_from_slice(&entry.visible_rects);
    }
    // Exclude unprotected app windows too so `CleanBackground` only ever learns true desktop
    // wallpaper/icons and can NEVER leak stale pixels of a window when Hide is turned on later!
    for entry in &unprotected_entries {
        excluded_rects.push(entry.rect);
    }
    excluded_rects.extend_from_slice(&safe_screen_scaled);
    // Throttled 4 Hz background refresh avoids copying 3.7 MB every 8.3ms frame!
    // Never update `CleanBackground` during Pass-Through (`!req.live`) where apps are unbracketed.
    if req.live && req.audience_view && !protected_transitioned {
        clean_bg.update_outside_rects_throttled(
            &frame.bgra,
            frame.width,
            frame.height,
            &excluded_rects,
        );
    }

    for &ss_rect in &safe_screen_scaled {
        clean_bg.restore_rect(&mut frame.bgra, frame.width, frame.height, ss_rect);
    }

    let mut masked_regions = 0usize;

    if req.live && req.audience_view {
        for entry in &protected_entries {
            for &vrect in &entry.visible_rects {
                match entry.mode {
                    RedactionMode::Hide => {
                        clean_bg.restore_rect(&mut frame.bgra, frame.width, frame.height, vrect);

                        // During a transition the cached lower window may still
                        // hold the previous tab or be in a different z-order.
                        if protected_transitioned {
                            continue;
                        }
                        for lower in unprotected_entries.iter().rev().filter(|u| {
                            u.z_index > entry.z_index
                                && effective_apps[entry.z_index].hwnd != u.hwnd
                        }) {
                            composite_window_into_clip_bgra(
                                OccludedWindowRef {
                                    hwnd: lower.hwnd,
                                    pid: effective_apps[lower.z_index].pid,
                                    title: &effective_apps[lower.z_index].window_title,
                                },
                                lower.rect,
                                vrect,
                                &mut frame.bgra,
                                frame.width,
                                frame.height,
                            );
                        }
                    }
                    RedactionMode::Blur => {
                        apply_blur(&mut frame.bgra, frame.width, frame.height, vrect, 18);
                    }
                    RedactionMode::Cover => {
                        apply_cover_with_style_bgra(
                            &mut frame.bgra,
                            frame.width,
                            frame.height,
                            vrect,
                            req.cover_style,
                        );
                    }
                }
            }
            masked_regions += 1;
        }

        if !req.taskbar_buttons.is_empty() {
            let tb_scaled = req
                .taskbar_rect
                .filter(WindowRect::is_valid)
                .map(|t| scale_rect(t, sx, sy));
            let scaled_buttons: Vec<(WindowRect, bool)> = req
                .taskbar_buttons
                .iter()
                .map(|btn| {
                    let hidden_by_rule = match req.strategy {
                        ProtectionStrategy::Blacklist => req.rules.iter().any(|r| {
                            r.category == RuleCategory::App
                                && taskbar_button_matches_rule_with_apps(btn, r, &effective_apps)
                        }),
                        ProtectionStrategy::Allowlist => {
                            btn.is_app
                                && !req.rules.iter().any(|r| {
                                    if !r.allowlisted || r.category != RuleCategory::App {
                                        return false;
                                    }
                                    let mut probe = r.clone();
                                    probe.enabled = true;
                                    probe.mode = RedactionMode::Hide;
                                    taskbar_button_matches_rule_strict(btn, &probe)
                                })
                        }
                    };
                    let hidden = hidden_by_rule
                        || (req.hide_openscreen_taskbar && is_openscreen_taskbar_button(btn));
                    (scale_rect(btn.rect, sx, sy), hidden)
                })
                .collect();
            compact_taskbar_icons(
                &mut frame.bgra,
                frame.width,
                frame.height,
                &scaled_buttons,
                tb_scaled,
            );
        }

        overlay_live_cursor_bgra(
            &mut frame.bgra,
            frame.width,
            frame.height,
            frame.phys_width,
            frame.phys_height,
        );
    } else {
        overlay_live_cursor_bgra(
            &mut frame.bgra,
            frame.width,
            frame.height,
            frame.phys_width,
            frame.phys_height,
        );
    }

    let latency_ms = started.elapsed().as_secs_f32() * 1000.0;
    Some(RedactedRawFrame {
        bgra: frame.bgra,
        width: frame.width,
        height: frame.height,
        phys_width: frame.phys_width,
        phys_height: frame.phys_height,
        masked_regions,
        latency_ms,
        local_unredacted_bgra,
    })
}

/// Captures & redacts a raw native-BGRA frame (used by Freeze Screen & on-demand preview fallback).
pub fn capture_and_redact_raw(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<RedactedRawFrame> {
    let started = Instant::now();
    let work_max_w = super::clamp_capture_width(req.max_width);
    let frame = capture_primary_desktop_bgra(work_max_w, Some(req.detected_apps), 0, false)?;
    if req.live && req.audience_view && req.strategy == ProtectionStrategy::Blacklist {
        let mut rules = req.rules.to_vec();
        crate::models::auto_register_new_apps(&mut rules, req.detected_apps, req.strategy);
        let local = CaptureRequest {
            rules: &rules,
            ..*req
        };
        return redact_raw_bgra_frame(frame, &local, clean_bg, started);
    }
    redact_raw_bgra_frame(frame, req, clean_bg, started)
}

/// Captures, redacts, and encodes a JPEG `PreviewFrame` + `FrozenState` (used for Freeze Screen
/// snapshot and on-demand local/audience preview fallback when Safe Screen is closed).
pub fn capture_and_redact_with_frozen_state(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<(PreviewFrame, FrozenState)> {
    let raw = capture_and_redact_raw(req, clean_bg)?;
    let preview = encode_pixels_to_preview_scaled(
        &raw.bgra,
        raw.width,
        raw.height,
        super::clamp_capture_width(req.max_width),
        true,
        raw.masked_regions,
        raw.latency_ms,
    )?;

    let frozen_state = FrozenState {
        bgra: raw.bgra,
        width: raw.width,
        height: raw.height,
        phys_width: raw.phys_width,
        phys_height: raw.phys_height,
        clock_phys_rect: req.taskbar_clock_rect,
        masked_regions: raw.masked_regions,
        last_clock_patch: Instant::now(),
        frame: preview.clone(),
    };

    Some((preview, frozen_state))
}
