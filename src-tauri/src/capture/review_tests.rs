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

#[test]
fn denied_browser_stays_hidden_even_with_a_matching_tab() {
    let browser = app(1, "chrome.exe", "Notes - Google Chrome");
    let mut grant = ProtectionRule::from_detected_app(&browser, RedactionMode::Hide);
    grant.allowlisted = true;
    let tab = ProtectionRule {
        category: RuleCategory::Tab,
        match_process: None,
        match_title_contains: Some("notes".into()),
        mode: RedactionMode::Blur,
        enabled: true,
        allowlisted: false,
        ..grant.clone()
    };
    let resolve = |rules: &[ProtectionRule], strategy| {
        resolve_effective_redaction_mode(&browser, rules, strategy, true)
    };
    assert_eq!(
        resolve(std::slice::from_ref(&tab), ProtectionStrategy::Allowlist),
        Some(RedactionMode::Hide)
    );
    assert_eq!(
        resolve(std::slice::from_ref(&tab), ProtectionStrategy::Blacklist),
        Some(RedactionMode::Blur)
    );
    assert_eq!(
        resolve(&[tab, grant], ProtectionStrategy::Allowlist),
        Some(RedactionMode::Blur)
    );
}

#[test]
fn unknown_process_is_hidden_without_persisting_a_shared_rule() {
    let unknown = app(1, "UNKNOWN.EXE", "Private");
    let stale = ProtectionRule {
        allowlisted: true,
        ..ProtectionRule::from_detected_app(&unknown, RedactionMode::Blur)
    };
    let apps = [unknown];
    let mut rules = vec![];
    auto_register_new_apps(&mut rules, &apps, ProtectionStrategy::Blacklist);
    assert!(rules.is_empty());
    assert_eq!(
        resolve_effective_redaction_mode(&apps[0], &rules, ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
    assert_eq!(
        resolve_effective_redaction_mode(&apps[0], &[stale], ProtectionStrategy::Allowlist, true),
        Some(RedactionMode::Hide)
    );
    let frame = render(&apps, &apps, &rules, true).expect("stable frame");
    check_private_pixels(Some(frame));
}

#[test]
fn nearly_opaque_overlay_must_not_cancel_a_cover() {
    use crate::win32_apps::{layered_alpha, LayerOpacity};
    let mut public = app(1, "public.exe", "Public");
    public.is_semi_transparent = layered_alpha(254) == LayerOpacity::Partial;
    let private = app(2, "private.exe", "Private");
    let mut visible = ProtectionRule::from_detected_app(&public, RedactionMode::Hide);
    visible.enabled = false;
    let rules = [
        visible,
        ProtectionRule::from_detected_app(&private, RedactionMode::Cover),
    ];
    let apps = [public, private];
    let frame = render(&apps, &apps, &rules, true).expect("stable frame");
    assert_eq!(frame.masked_regions, 1);
    check_private_pixels(Some(frame));
}

#[test]
fn heartbeat_retains_a_changed_identity_at_the_same_coordinates() {
    let old = app(1, "public.exe", "Notes");
    let mut current = app(1, "private.exe", "Notes");
    current.pid = 42;
    let (pre, post) = super::pipeline::merge_heartbeat_paired_apps(
        &(vec![old.clone()], vec![old.clone()]),
        vec![current.clone(), current.clone()],
    );
    assert_eq!(post, vec![old]);
    assert_eq!(pre.iter().filter(|p| **p == current).count(), 1);
    let detected = crate::state::capture_identities(&pre, &post);
    let mut rules = vec![];
    auto_register_new_apps(&mut rules, &detected, ProtectionStrategy::Blacklist);
    assert_eq!(
        resolve_effective_redaction_mode(&current, &rules, ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn show_only_does_not_grant_an_executable_prefix() {
    let editor = app(1, "Code.exe", "Editor");
    let mut grant = ProtectionRule::from_detected_app(&editor, RedactionMode::Hide);
    grant.allowlisted = true;
    assert!(grant.matches_allowlisted_app(&editor));
    for name in [
        "Code-private.exe",
        "Code.alpha.exe",
        "Code_test.exe",
        "Code demo.exe",
    ] {
        assert!(
            !grant.matches_allowlisted_app(&app(2, name, "Other")),
            "{name}"
        );
    }
}

#[test]
fn explicit_aliases_still_work_for_show_only() {
    for (name, alias) in [
        ("Zoom.exe", "CptHost.exe"),
        ("WhatsApp.exe", "WhatsApp.Root.exe"),
    ] {
        let mut grant =
            ProtectionRule::from_detected_app(&app(1, name, "Chat"), RedactionMode::Hide);
        grant.allowlisted = true;
        assert!(grant.matches_allowlisted_app(&app(2, alias, "Chat")));
    }
}

#[test]
fn tab_switch_must_not_downgrade_cover_to_blur_during_copy() {
    let before = app(1, "chrome.exe", "Private - Google Chrome");
    let after = app(1, "chrome.exe", "Public - Google Chrome");
    let cover = ProtectionRule {
        category: RuleCategory::Tab,
        match_process: None,
        match_title_contains: Some("private".into()),
        ..ProtectionRule::from_detected_app(&before, RedactionMode::Cover)
    };
    let blur = ProtectionRule::from_detected_app(&after, RedactionMode::Blur);
    let rules = [cover, blur];
    let pre = [before];
    let post = [after];
    for (a, b) in [(&pre, &post), (&post, &pre)] {
        for live in [false, true] {
            let frame = render(a, b, &rules, live).expect("a masked frame");
            // Solid Cover must remove even a uniform source that Blur leaves unchanged.
            assert_eq!(&frame.bgra[..4], &[0, 0, 0, 255]);
            check_private_pixels(Some(frame));
        }
    }
}

#[test]
fn opted_out_prefix_does_not_exempt_a_new_application() {
    let editor = app(1, "Code.exe", "Editor");
    let private = app(2, "Code-private.exe", "Other");
    let mut opt_out = ProtectionRule::from_detected_app(&editor, RedactionMode::Hide);
    opt_out.enabled = false;
    let mut rules = vec![opt_out];
    let apps = [editor, private];
    assert!(auto_register_new_apps(
        &mut rules,
        &apps,
        ProtectionStrategy::Blacklist
    ));
    assert!(!auto_register_new_apps(
        &mut rules,
        &apps,
        ProtectionStrategy::Blacklist
    ));
    assert_eq!(rules.len(), 2);
    assert_eq!(
        resolve_effective_redaction_mode(&apps[0], &rules, ProtectionStrategy::Blacklist, true),
        None
    );
    assert_eq!(
        resolve_effective_redaction_mode(&apps[1], &rules, ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn freeze_uwp_identity_resolution_at_same_hwnd_must_still_protect() {
    // Reproduces N1: ApplicationFrameHost window was minimized & unresolved in `pre`
    // (display_name = "ApplicationFrameHost"), then restores & resolves to "Calculator" in `post`
    // with the exact same (hwnd, pid, process_name, window_title).
    let mut unresolved = app(1, "ApplicationFrameHost.exe", "Calculator");
    unresolved.display_name = "ApplicationFrameHost".into();
    unresolved.is_minimized = true;
    let resolved = app(1, "ApplicationFrameHost.exe", "Calculator");
    assert_eq!(resolved.display_name, "Calculator");

    let mut rules = vec![];
    auto_register_new_apps(
        &mut rules,
        std::slice::from_ref(&unresolved),
        ProtectionStrategy::Blacklist,
    );
    assert!(rules.is_empty());
    let out = render(&[unresolved], &[resolved], &rules, false).expect("freeze frame");
    assert!(out.masked_regions >= 1);
    check_private_pixels(Some(out));
}

#[test]
fn mid_capture_mode_transition_and_pid_reuse_mark_transition() {
    // Reproduces N2: same HWND + rect switching from Blur to Hide mid-capture must flag
    // `protected_transitioned = true`, and a new PID reusing the same HWND must flag appearance.
    let before = app(1, "chrome.exe", "BlurTab - Google Chrome");
    let after = app(1, "chrome.exe", "HideTab - Google Chrome");
    let blur_tab = ProtectionRule {
        category: RuleCategory::Tab,
        match_process: None,
        match_title_contains: Some("blurtab".into()),
        ..ProtectionRule::from_detected_app(&before, RedactionMode::Blur)
    };
    let hide_tab = ProtectionRule {
        category: RuleCategory::Tab,
        match_process: None,
        match_title_contains: Some("hidetab".into()),
        ..ProtectionRule::from_detected_app(&after, RedactionMode::Hide)
    };
    let rules = [blur_tab, hide_tab];
    let bracketed = merge_bracketed_apps_with_strategy(
        std::slice::from_ref(&before),
        std::slice::from_ref(&after),
        &rules,
        ProtectionStrategy::Blacklist,
        true,
    );
    assert!(
        bracketed.protected_transitioned,
        "Blur -> Hide transition must mark protected_transitioned"
    );

    let mut reused = after.clone();
    reused.pid = 999;
    let bracketed_pid = merge_bracketed_apps_with_strategy(
        std::slice::from_ref(&before),
        std::slice::from_ref(&reused),
        &rules,
        ProtectionStrategy::Blacklist,
        true,
    );
    assert!(
        bracketed_pid.protected_appeared_mid_capture,
        "PID reuse at same HWND must flag protected_appeared_mid_capture"
    );
}
