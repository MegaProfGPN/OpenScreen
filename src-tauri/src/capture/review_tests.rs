//! Synthetic windows and pixels only. No desktop acquisition.
use super::*;
use crate::models::{
    auto_register_new_apps, CoverStyle, ProtectionRule, ProtectionStrategy, RedactionMode,
    RuleCategory,
};
use crate::redactor::CleanBackground;
use crate::win32_apps::classify_process;

fn app(id: isize, exe: &str, title: &str) -> DetectedApp {
    let (display_name, icon_key) = classify_process(exe, title);
    DetectedApp {
        hwnd: id,
        pid: id as u32,
        process_name: exe.into(),
        display_name,
        window_title: title.into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 320,
            height: 180,
        },
        is_minimized: false,
        is_semi_transparent: false,
        icon_key,
    }
}

fn render(
    pre: &[DetectedApp],
    post: &[DetectedApp],
    rules: &[ProtectionRule],
    drop_on_appearance: bool,
) -> Option<RedactedRawFrame> {
    let frame = RawDesktopFrame {
        bgra: [251, 3, 249, 255].repeat(320 * 180),
        width: 320,
        height: 180,
        phys_width: 320,
        phys_height: 180,
        work_started: Instant::now(),
        paired_apps: Some((pre.to_vec(), post.to_vec())),
    };
    let req = CaptureRequest {
        rules,
        detected_apps: pre,
        safe_screen_visible_rects: &[],
        taskbar_rect: None,
        taskbar_clock_rect: None,
        taskbar_buttons: &[],
        hide_openscreen_taskbar: false,
        strategy: ProtectionStrategy::Blacklist,
        cover_style: CoverStyle::Solid,
        hide_notifications: true,
        drop_if_mid_capture_appearance: drop_on_appearance,
        capture_unredacted_local_max_width: 0,
        live: true,
        panic_blackout: false,
        audience_view: true,
        max_width: 320,
    };
    redact_raw_bgra_frame(
        frame,
        &req,
        &mut CleanBackground::new_bgra(),
        Instant::now(),
    )
}

fn check_private_pixels(frame: Option<RedactedRawFrame>) {
    if let Some(out) = frame {
        let exposed = out
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| **px == [251, 3, 249, 255])
            .count();
        assert_eq!(
            exposed, 0,
            "source pixels remain, masks = {}",
            out.masked_regions
        );
    }
}

#[test]
fn control_stable_window_is_covered() {
    let secret = app(1, "private.exe", "Private");
    let rules = [ProtectionRule::from_detected_app(
        &secret,
        RedactionMode::Cover,
    )];
    let apps = [secret];
    let out = render(&apps, &apps, &rules, true).expect("stable frame");
    assert_eq!(out.masked_regions, 1);
    check_private_pixels(Some(out));
}

#[test]
fn z_order_change_must_cover_pre_switch_pixels_or_drop() {
    let secret = app(1, "private.exe", "Private");
    let public = app(2, "public.exe", "Public");
    let mut opt_out = ProtectionRule::from_detected_app(&public, RedactionMode::Hide);
    opt_out.enabled = false;
    let rules = [
        ProtectionRule::from_detected_app(&secret, RedactionMode::Cover),
        opt_out,
    ];
    let pre = [secret.clone(), public.clone()];
    let post = [public, secret];
    check_private_pixels(render(&pre, &post, &rules, true));
}

#[test]
fn freeze_inputs_with_new_app_in_post_must_mask_or_drop() {
    // Reproduce the inputs at shortcuts.rs, including its pre-capture rule snapshot.
    // A fix upstream of the renderer should move this test to that decision point.
    let pre = [];
    let post = [app(1, "notepad.exe", "Notes")];
    let mut rules = vec![];
    auto_register_new_apps(&mut rules, &pre, ProtectionStrategy::Blacklist);
    check_private_pixels(render(&pre, &post, &rules, false));
}

#[test]
fn control_live_path_registers_the_new_app_from_post() {
    let post = [app(1, "notepad.exe", "Notes")];
    let mut rules = vec![];
    assert!(auto_register_new_apps(
        &mut rules,
        &post,
        ProtectionStrategy::Blacklist
    ));
    check_private_pixels(render(&[], &post, &rules, true));
}

#[test]
fn distinct_processes_with_same_slug_both_need_protection() {
    let apps = [app(1, "My.App.exe", "A"), app(2, "My-App.exe", "B")];
    let mut rules = vec![];
    auto_register_new_apps(&mut rules, &apps, ProtectionStrategy::Blacklist);
    for window in &apps {
        assert_eq!(
            resolve_effective_redaction_mode(window, &rules, ProtectionStrategy::Blacklist, true),
            Some(RedactionMode::Hide),
            "{} must be hidden",
            window.process_name
        );
    }
}

#[test]
fn unresolved_uwp_calculator_needs_protection() {
    let calc = app(1, "ApplicationFrameHost.exe", "Calculator");
    let mut rules = vec![];
    auto_register_new_apps(
        &mut rules,
        std::slice::from_ref(&calc),
        ProtectionStrategy::Blacklist,
    );
    assert_eq!(
        resolve_effective_redaction_mode(&calc, &rules, ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn allowing_one_uwp_must_not_allow_other_hosted_windows() {
    let chat = app(1, "ApplicationFrameHost.exe", "Telegram");
    let photos = app(2, "ApplicationFrameHost.exe", "Photos");
    let mut rule = ProtectionRule::from_detected_app(&chat, RedactionMode::Hide);
    rule.enabled = false;
    rule.allowlisted = true;
    assert!(rule.matches_allowlisted_app(&chat));
    assert_eq!(
        resolve_effective_redaction_mode(&photos, &[rule], ProtectionStrategy::Allowlist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn allowing_discord_must_not_show_an_unrelated_browser_document() {
    let discord = app(1, "Discord.exe", "Discord");
    let docs = app(
        2,
        "chrome.exe",
        "Discord budget - Google Docs - Google Chrome",
    );
    let mut rule = ProtectionRule::from_detected_app(&discord, RedactionMode::Hide);
    rule.allowlisted = true;
    assert!(rule.matches_allowlisted_app(&discord));
    assert_eq!(
        resolve_effective_redaction_mode(&docs, &[rule], ProtectionStrategy::Allowlist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn tab_keyword_must_match_source_title_after_whitespace_normalization() {
    // extractTabKeyword("Project\u{a0}Alpha - Google Chrome") returns "Project Alpha".
    let browser = app(1, "chrome.exe", "Project\u{a0}Alpha - Google Chrome");
    let mut rule = ProtectionRule::from_detected_app(&browser, RedactionMode::Blur);
    rule.category = RuleCategory::Tab;
    rule.match_process = None;
    rule.match_title_contains = Some("project alpha".into());
    rule.normalize();
    assert_eq!(
        resolve_effective_redaction_mode(&browser, &[rule], ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Blur)
    );
}

#[cfg(windows)]
#[test]
fn only_primary_coordinates_can_supply_screen_one() {
    assert!(dxgi::primary_origin(0, 0));
    for (x, y) in [(1920, 0), (-1280, 0), (0, -1080), (0, 720)] {
        assert!(!dxgi::primary_origin(x, y));
    }
}

#[cfg(windows)]
#[test]
fn staging_queue_streams_then_flushes_and_keeps_sync_reads_immediate() {
    let mut pending = None;
    assert_eq!(queue_readback(&mut pending, 0, true), None);
    assert_eq!(queue_readback(&mut pending, 1, true), Some(0));
    assert_eq!(pending.take(), Some(1)); // idle tick
    assert_eq!(queue_readback(&mut pending, 0, true), None);
    assert_eq!(queue_readback(&mut pending, 1, false), Some(1));
    assert_eq!(pending, None);
}

#[test]
fn position_change_of_public_occluder_must_not_unmask_pre_pixels() {
    let private = app(1, "private.exe", "Private");
    let public = app(2, "public.exe", "Public");
    let mut before = public.clone();
    before.rect.x = 500;
    let rules = [ProtectionRule::from_detected_app(
        &private,
        RedactionMode::Cover,
    )];
    check_private_pixels(render(
        &[before, private.clone()],
        &[public, private],
        &rules,
        true,
    ));
}

#[test]
fn freeze_protects_post_only_app_even_if_an_opaque_window_is_above_it() {
    let public = app(1, "public.exe", "Public");
    let secret = app(2, "notepad.exe", "Notes");
    let mut opt_out = ProtectionRule::from_detected_app(&public, RedactionMode::Hide);
    opt_out.enabled = false;
    let post = [public.clone(), secret];
    let out = render(&[public], &post, &[opt_out], false).expect("conservatively masked freeze");
    assert_eq!(out.masked_regions, 1);
    check_private_pixels(Some(out));
}

#[test]
fn explicit_opt_out_still_wins_when_window_appears_during_freeze() {
    let notes = app(1, "notepad.exe", "Notes");
    let mut opt_out = ProtectionRule::from_detected_app(&notes, RedactionMode::Hide);
    opt_out.enabled = false;
    let output = render(&[], &[notes], &[opt_out], false).expect("known opt-out");
    assert_eq!(output.masked_regions, 0);
}

#[test]
fn unresolved_host_does_not_persist_document_title_or_inherit_telegram() {
    let notes = app(1, "ApplicationFrameHost.exe", "Telegram budget.xlsx");
    let mut rules = vec![];
    assert!(!auto_register_new_apps(
        &mut rules,
        std::slice::from_ref(&notes),
        ProtectionStrategy::Blacklist
    ));
    assert!(rules.is_empty());
    let telegram = app(2, "Telegram.exe", "Telegram");
    let mut allowed = ProtectionRule::from_detected_app(&telegram, RedactionMode::Hide);
    allowed.allowlisted = true;
    for strategy in [ProtectionStrategy::Blacklist, ProtectionStrategy::Allowlist] {
        assert_eq!(
            resolve_effective_redaction_mode(
                &notes,
                std::slice::from_ref(&allowed),
                strategy,
                true
            ),
            Some(RedactionMode::Hide)
        );
    }
}

#[test]
fn allowlist_creation_and_revocation_use_safe_blacklist_default() {
    let notes = app(1, "Notepad.exe", "Notes");
    let mut rule = ProtectionRule::from_detected_app(&notes, RedactionMode::Blur);
    rule.enabled = false;
    rule.allowlisted = true;
    rule.initialize_inactive_mode(ProtectionStrategy::Allowlist);
    assert!(rule.matches_allowlisted_app(&notes));
    rule.allowlisted = false;
    assert_eq!(
        resolve_effective_redaction_mode(&notes, &[rule], ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn legacy_shared_ids_migrate_without_merging_different_choices() {
    use crate::persistence::{load_settings_from_path, save_settings_to_path, PersistedSettings};
    let path = std::env::temp_dir().join(format!(
        "openscreen-review-collision-{}.json",
        std::process::id()
    ));
    let mut a = ProtectionRule::from_detected_app(&app(1, "My.App.exe", "A"), RedactionMode::Hide);
    let mut b = ProtectionRule::from_detected_app(&app(2, "My-App.exe", "B"), RedactionMode::Cover);
    a.id = "app-my-app".into();
    b.id = a.id.clone();
    a.enabled = false;
    a.allowlisted = true;
    let before = PersistedSettings {
        rules: vec![a, b],
        ..Default::default()
    };
    save_settings_to_path(&path, &before).unwrap();
    let first = load_settings_from_path(&path);
    save_settings_to_path(&path, &first).unwrap();
    let second = load_settings_from_path(&path);
    let _ = std::fs::remove_file(path);
    assert_eq!(first.rules.len(), 2);
    assert_eq!(first.rules, second.rules);
    assert_eq!(first.rules[0].id, "app-~6d792e617070");
    assert_eq!(first.rules[1].id, "app-~6d792d617070");
    assert!(!first.rules[0].enabled && first.rules[0].allowlisted);
    assert!(first.rules[1].enabled && !first.rules[1].allowlisted);
    assert_eq!(first.rules[1].mode, RedactionMode::Cover);
}

#[test]
fn shortcut_state_is_independent_and_serializes_to_frontend_names() {
    use std::sync::atomic::Ordering;
    let state = crate::AppState::default();
    state
        .bypass_shortcut_registered
        .store(true, Ordering::Release);
    let snap = crate::state::build_snapshot_with_detected(&state, vec![]);
    let json = serde_json::to_value(snap).unwrap();
    assert_eq!(json["panicShortcutRegistered"], false);
    assert_eq!(json["bypassShortcutRegistered"], true);
}
