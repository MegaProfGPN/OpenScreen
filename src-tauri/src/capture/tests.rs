use super::*;
use crate::models::{ProtectionRule, ProtectionStrategy, RedactionMode, RuleCategory};

#[test]
fn test_compact_taskbar_icons_closes_gap_and_recenters_centered_cluster() {
    // 60x10 frame, taskbar at y=6..10, background RGB=(24,24,24)
    let mut rgba = vec![24u8; 60 * 10 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }

    // Centered cluster of 3 buttons (each 6px wide, 2px gap):
    // x=20..26 (Start, white), x=28..34 (Discord, purple - HIDDEN), x=36..42 (Chrome, red)
    // Cluster span: 20..42 (width 22). After hiding middle 6px button:
    // Kept width = 6 + 2 + 6 = 14 -> recentered start = 20 + (22 - 14) / 2 = 24!
    // Expected positions: Start at 24..30 (white), gap 30..32 (bg), Chrome at 32..38 (red).
    for y in 7..10 {
        for x in 20..26 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
        }
        for x in 28..34 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[88, 101, 242, 255]);
        }
        for x in 36..42 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[234, 67, 53, 255]);
        }
    }

    let taskbar = WindowRect {
        x: 0,
        y: 6,
        width: 60,
        height: 4,
    };
    let buttons = [
        (
            WindowRect {
                x: 20,
                y: 6,
                width: 6,
                height: 4,
            },
            false,
        ),
        (
            WindowRect {
                x: 28,
                y: 6,
                width: 6,
                height: 4,
            },
            true,
        ),
        (
            WindowRect {
                x: 36,
                y: 6,
                width: 6,
                height: 4,
            },
            false,
        ),
    ];

    compact_taskbar_icons(&mut rgba, 60, 10, &buttons, Some(taskbar));

    // Outer margins of old cluster (x=21 and x=40) should now be clean taskbar background
    assert_eq!(
        &rgba[(8 * 60 + 21) * 4..(8 * 60 + 21) * 4 + 4],
        &[24, 24, 24, 255]
    );
    assert_eq!(
        &rgba[(8 * 60 + 40) * 4..(8 * 60 + 40) * 4 + 4],
        &[24, 24, 24, 255]
    );

    // Start shifted right to 24..30
    assert_eq!(
        &rgba[(8 * 60 + 26) * 4..(8 * 60 + 26) * 4 + 4],
        &[240, 240, 240, 255]
    );

    // 2px native gap at 30..32 (clean background, NO purple Discord pixels left!)
    assert_eq!(
        &rgba[(8 * 60 + 31) * 4..(8 * 60 + 31) * 4 + 4],
        &[24, 24, 24, 255]
    );

    // Chrome shifted left to 32..38 right next to Start — zero empty icon gap!
    assert_eq!(
        &rgba[(8 * 60 + 34) * 4..(8 * 60 + 34) * 4 + 4],
        &[234, 67, 53, 255]
    );
}

#[test]
fn test_compact_taskbar_icons_slides_left_on_left_aligned_taskbar() {
    let mut rgba = vec![20u8; 60 * 10 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }

    // Left-aligned cluster starting at x=2 (< 60/8 = 7):
    // x=2..8 (Start, white), x=10..16 (Discord, purple - HIDDEN), x=18..24 (Chrome, red)
    for y in 7..10 {
        for x in 2..8 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
        }
        for x in 10..16 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[88, 101, 242, 255]);
        }
        for x in 18..24 {
            let idx = (y * 60 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[234, 67, 53, 255]);
        }
    }

    let taskbar = WindowRect {
        x: 0,
        y: 6,
        width: 60,
        height: 4,
    };
    let buttons = [
        (
            WindowRect {
                x: 2,
                y: 6,
                width: 6,
                height: 4,
            },
            false,
        ),
        (
            WindowRect {
                x: 10,
                y: 6,
                width: 6,
                height: 4,
            },
            true,
        ),
        (
            WindowRect {
                x: 18,
                y: 6,
                width: 6,
                height: 4,
            },
            false,
        ),
    ];

    compact_taskbar_icons(&mut rgba, 60, 10, &buttons, Some(taskbar));

    // Start stays anchored at x=2..8
    assert_eq!(
        &rgba[(8 * 60 + 4) * 4..(8 * 60 + 4) * 4 + 4],
        &[240, 240, 240, 255]
    );
    // Chrome slides directly left into Discord's old slot at x=10..16!
    assert_eq!(
        &rgba[(8 * 60 + 12) * 4..(8 * 60 + 12) * 4 + 4],
        &[234, 67, 53, 255]
    );
    // Old Chrome slot (x=18..24) is clean background
    assert_eq!(
        &rgba[(8 * 60 + 20) * 4..(8 * 60 + 20) * 4 + 4],
        &[20, 20, 20, 255]
    );
}

#[test]
fn test_merge_bracketed_apps_catches_mid_capture_discord_unminimize() {
    use crate::models::{RedactionMode, RuleCategory};

    let discord_rule = ProtectionRule {
        id: "app-discord".into(),
        name: "Discord".into(),
        short_name: "Discord".into(),
        source_label: "Discord.exe".into(),
        match_process: Some("discord".into()),
        match_title_contains: Some("discord".into()),
        match_any: true,
        category: RuleCategory::App,
        icon_key: "discord".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };

    let pre = vec![DetectedApp {
        hwnd: 1001,
        pid: 55,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: -32000,
            y: -32000,
            width: 200,
            height: 30,
        },
        is_minimized: true,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    }];
    let post = vec![DetectedApp {
        hwnd: 1001,
        pid: 55,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    }];

    let merged = merge_bracketed_apps(&pre, &post, std::slice::from_ref(&discord_rule));
    assert!(merged.protected_transitioned);
    assert!(merged.protected_appeared_mid_capture);
    assert!(merged
        .apps
        .iter()
        .any(|a| !a.is_minimized && discord_rule.matches_app(a)));

    // Stable frame (same rect pre & post) must NOT flag transition
    let stable = merge_bracketed_apps(&post, &post, std::slice::from_ref(&discord_rule));
    assert!(!stable.protected_transitioned);
    assert!(!stable.protected_appeared_mid_capture);

    // Disappearing mid-capture (visible in pre, minimized in post) must still include pre rect!
    let disappearing = merge_bracketed_apps(&post, &pre, std::slice::from_ref(&discord_rule));
    assert!(disappearing.protected_transitioned);
    assert!(!disappearing.protected_appeared_mid_capture);
    assert!(disappearing
        .apps
        .iter()
        .any(|a| !a.is_minimized && discord_rule.matches_app(a)));
}

#[test]
fn test_merge_bracketed_apps_preserves_z_order_when_protected_minimizes_over_fullscreen_app() {
    let discord_rule = ProtectionRule {
        id: "app-discord".into(),
        name: "Discord".into(),
        short_name: "Discord".into(),
        source_label: "Discord.exe".into(),
        match_process: Some("discord".into()),
        match_title_contains: Some("discord".into()),
        match_any: true,
        category: RuleCategory::App,
        icon_key: "discord".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let discord_pre = DetectedApp {
        hwnd: 500,
        pid: 50,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "#general - Discord".into(),
        rect: WindowRect {
            x: 200,
            y: 120,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    let vscode_fullscreen = DetectedApp {
        hwnd: 501,
        pid: 51,
        process_name: "Code.exe".into(),
        display_name: "VS Code".into(),
        window_title: "main.rs - Visual Studio Code".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        is_minimized: false,
        icon_key: "code".into(),
        is_semi_transparent: false,
    };

    let pre = vec![discord_pre.clone(), vscode_fullscreen.clone()];
    let post = vec![vscode_fullscreen.clone()];
    let bracketed = merge_bracketed_apps_with_strategy(
        &pre,
        &post,
        &[discord_rule],
        ProtectionStrategy::Blacklist,
        true,
    );

    assert!(bracketed.protected_transitioned);
    let discord_idx = bracketed
        .apps
        .iter()
        .position(|a| a.hwnd == discord_pre.hwnd)
        .expect("Discord must stay in merged list");
    let vscode_idx = bracketed
        .apps
        .iter()
        .position(|a| a.hwnd == vscode_fullscreen.hwnd)
        .expect("VS Code must stay in merged list");
    assert!(
        discord_idx < vscode_idx,
        "Changed pre-capture protected window must precede post-capture lower window so it is not occluded"
    );
}

#[test]
fn test_encode_bgra_to_preview_scaled_downsamples_and_encodes_jpeg() {
    let w = 1280u32;
    let h = 720u32;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for px in bgra.as_chunks_mut::<4>().0 {
        px[0] = 30;
        px[1] = 120;
        px[2] = 200;
        px[3] = 255;
    }
    let preview = encode_bgra_to_preview_scaled(&bgra, w, h, 640, 2, 9.5)
        .expect("should encode 640px JPEG preview");
    assert_eq!(preview.width, 640);
    assert_eq!(preview.height, 360);
    assert_eq!(preview.masked_regions, 2);
    assert!(preview.data_url.starts_with("data:image/jpeg;base64,"));
}

#[test]
fn test_full_hd_capture_width_and_bilinear_preview_encoding() {
    assert_eq!(MAX_CAPTURE_WIDTH, 1920);
    assert_eq!(clamp_capture_width(1920), 1920);
    assert_eq!(clamp_capture_width(3840), 1920);
    assert_eq!(clamp_capture_width(240), 480);

    // 2x2 high-contrast BGRA checkerboard downscaled to 1x1 must blend smoothly (~128),
    // proving bilinear filtering rather than jagged nearest-neighbor point sampling.
    let checker: Vec<u8> = vec![
        0, 0, 0, 255, 255, 255, 255, 255, // row 0: black, white
        255, 255, 255, 255, 0, 0, 0, 255, // row 1: white, black
    ];
    let mut rgb = Vec::new();
    encode::downsample_to_rgb_bilinear(&checker, 2, 2, 1, 1, true, &mut rgb);
    assert_eq!(rgb.len(), 3);
    for ch in rgb {
        assert!(
            (110..=145).contains(&ch),
            "expected smooth bilinear midpoint ~128, got {ch}"
        );
    }

    // Full HD 1920x1080 binary preview encodes cleanly with 12B header + valid JPEG SOI.
    let full_hd = vec![64u8; 1920 * 1080 * 4];
    let packet = encode_bgra_to_binary_preview(&full_hd, 1920, 1080, 1920, 1, 4.2, 7)
        .expect("should encode 1920x1080 binary preview");
    assert!(packet.len() > 14);
    assert_eq!(u32::from_le_bytes(packet[0..4].try_into().unwrap()), 1);
    assert_eq!(u32::from_le_bytes(packet[8..12].try_into().unwrap()), 7);
    assert_eq!(&packet[12..14], &[0xFF, 0xD8]);
}

#[test]
fn test_downsample_bgra_strided_to_rgba_respects_row_pitch() {
    // 4x2 BGRA image with padded RowPitch = 24 bytes (16 bytes pixels + 8 bytes padding)
    let mut src = vec![0u8; 24 * 2];
    // Row 0: pure blue-channel=10, green=20, red=30 -> RGBA (30, 20, 10, 255)
    for x in 0..4 {
        let o = x * 4;
        src[o] = 10;
        src[o + 1] = 20;
        src[o + 2] = 30;
        src[o + 3] = 255;
    }
    // Row 1 (at offset 24): BGRA (100, 150, 200, 255) -> RGBA (200, 150, 100, 255)
    for x in 0..4 {
        let o = 24 + x * 4;
        src[o] = 100;
        src[o + 1] = 150;
        src[o + 2] = 200;
        src[o + 3] = 255;
    }

    let rgba = downsample_bgra_strided_to_rgba(&src, 4, 2, 24, 2, 2);
    assert_eq!(rgba.len(), 2 * 2 * 4);
    assert_eq!(&rgba[0..4], &[30, 20, 10, 255]);
    assert_eq!(&rgba[8..12], &[200, 150, 100, 255]);
}

#[test]
fn test_downsample_rgba_to_bgra_scales_and_swaps_channels() {
    let mut rgba = vec![0u8; 8 * 4 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[0] = 210; // R
        px[1] = 100; // G
        px[2] = 40; // B
        px[3] = 255;
    }
    let (bgra, ow, oh) = downsample_rgba_to_bgra(&rgba, 8, 4, 4);
    assert_eq!((ow, oh), (4, 2));
    assert_eq!(bgra.len(), 4 * 2 * 4);
    assert_eq!(&bgra[0..4], &[40, 100, 210, 255]);
}

#[test]
fn test_copy_and_downsample_bgra_strided_preserve_channel_order() {
    // 4x2 BGRA with padded RowPitch = 24
    let mut src = vec![0u8; 24 * 2];
    for x in 0..4 {
        let o = x * 4;
        src[o..o + 4].copy_from_slice(&[10, 20, 30, 255]);
        let o2 = 24 + x * 4;
        src[o2..o2 + 4].copy_from_slice(&[100, 150, 200, 255]);
    }
    let copied = copy_bgra_strided_to_bgra(&src, 4, 2, 24);
    assert_eq!(copied.len(), 4 * 2 * 4);
    assert_eq!(&copied[0..4], &[10, 20, 30, 255]);
    assert_eq!(&copied[16..20], &[100, 150, 200, 255]);

    let down = downsample_bgra_strided_to_bgra(&src, 4, 2, 24, 2, 2);
    assert_eq!(down.len(), 2 * 2 * 4);
    assert_eq!(&down[0..4], &[10, 20, 30, 255]);
    assert_eq!(&down[8..12], &[100, 150, 200, 255]);

    let (compact, ow, oh) = downsample_bgra_to_bgra(&copied, 4, 2, 2);
    assert_eq!((ow, oh), (2, 1));
    assert_eq!(&compact[0..4], &[10, 20, 30, 255]);
}

#[test]
fn test_resolve_effective_mode_handles_allowlist_tab_priority_and_toast_shield() {
    let chrome_allowed = ProtectionRule {
        id: "app-chrome".into(),
        name: "Chrome".into(),
        short_name: "Chrome".into(),
        source_label: "chrome.exe".into(),
        match_process: Some("chrome".into()),
        match_title_contains: None,
        match_any: false,
        category: RuleCategory::App,
        icon_key: "chrome".into(),
        enabled: true,
        allowlisted: true,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let discord_hide_only = ProtectionRule {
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
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let yt_tab_blur = ProtectionRule {
        id: "tab-youtube".into(),
        name: "YouTube".into(),
        short_name: "YouTube".into(),
        source_label: "Browser tab".into(),
        match_process: None,
        match_title_contains: Some("youtube".into()),
        match_any: false,
        category: RuleCategory::Tab,
        icon_key: "youtube".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Blur,
        pinned: false,
    };
    let rules = [chrome_allowed, discord_hide_only, yt_tab_blur];

    let chrome_docs = DetectedApp {
        hwnd: 1,
        pid: 10,
        process_name: "chrome.exe".into(),
        display_name: "Chrome".into(),
        window_title: "Project Plan - Google Docs - Google Chrome".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
        },
        is_minimized: false,
        icon_key: "chrome".into(),
        is_semi_transparent: false,
    };
    let chrome_yt = DetectedApp {
        window_title: "Music - YouTube - Google Chrome".into(),
        ..chrome_docs.clone()
    };
    let random_whatsapp = DetectedApp {
        hwnd: 2,
        pid: 20,
        process_name: "WhatsApp.Root.exe".into(),
        display_name: "WhatsApp".into(),
        window_title: "WhatsApp".into(),
        rect: WindowRect {
            x: 100,
            y: 100,
            width: 900,
            height: 700,
        },
        is_minimized: false,
        icon_key: "whatsapp".into(),
        is_semi_transparent: false,
    };
    let toast = DetectedApp {
        hwnd: 3,
        pid: 30,
        process_name: "ShellExperienceHost.exe".into(),
        display_name: "ShellExperienceHost".into(),
        window_title: "New notification".into(),
        rect: WindowRect {
            x: 1500,
            y: 900,
            width: 380,
            height: 140,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };

    assert_eq!(
        resolve_effective_redaction_mode(&chrome_docs, &rules, ProtectionStrategy::Allowlist, true),
        None
    );
    assert_eq!(
        resolve_effective_redaction_mode(&chrome_yt, &rules, ProtectionStrategy::Allowlist, true),
        Some(RedactionMode::Blur)
    );
    assert_eq!(
        resolve_effective_redaction_mode(
            &random_whatsapp,
            &rules,
            ProtectionStrategy::Allowlist,
            true
        ),
        Some(RedactionMode::Hide)
    );
    assert_eq!(
        resolve_effective_redaction_mode(&toast, &rules, ProtectionStrategy::Blacklist, true),
        Some(RedactionMode::Hide)
    );
    assert_eq!(
        resolve_effective_redaction_mode(&toast, &rules, ProtectionStrategy::Blacklist, false),
        None
    );

    // A rule auto-enabled in Hide mode (`enabled: true, allowlisted: false`) MUST stay hidden
    // when switching to Allowlist (`Show only`) until explicitly allowlisted!
    let discord = DetectedApp {
        hwnd: 4,
        pid: 40,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 50,
            y: 50,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    assert_eq!(
        resolve_effective_redaction_mode(&discord, &rules, ProtectionStrategy::Allowlist, true),
        Some(RedactionMode::Hide)
    );
}

#[test]
fn test_panic_blackout_overrides_pass_through() {
    let mut bg = crate::redactor::CleanBackground::new_bgra();
    let req = CaptureRequest {
        rules: &[],
        detected_apps: &[],
        safe_screen_visible_rects: &[],
        taskbar_rect: None,
        taskbar_clock_rect: None,
        taskbar_buttons: &[],
        hide_openscreen_taskbar: false,
        strategy: ProtectionStrategy::Blacklist,
        cover_style: crate::models::CoverStyle::Solid,
        hide_notifications: true,
        drop_if_mid_capture_appearance: false,
        capture_unredacted_local_max_width: 0,
        live: false, // Pass-Through active!
        panic_blackout: true,
        audience_view: true,
        max_width: 320,
    };
    let raw = RawDesktopFrame {
        bgra: vec![200u8; 4 * 4 * 4],
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: None,
    };
    let out = super::pipeline::redact_raw_bgra_frame(raw, &req, &mut bg, Instant::now())
        .expect("panic blackout must still produce a black frame in Pass-Through");
    assert_eq!(out.masked_regions, 1);
    assert!(out
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .all(|px| px == &[0, 0, 0, 255]));
}

#[test]
fn test_hide_mode_does_not_leak_unprotected_pixels_from_clean_bg() {
    let mut bg = crate::redactor::CleanBackground::new_bgra();
    let app = DetectedApp {
        hwnd: 77,
        pid: 77,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    let mut rule = ProtectionRule::from_detected_app(&app, RedactionMode::Hide);
    rule.enabled = false;

    // Frame 1: Discord is UNPROTECTED and drawn in bright red (BGRA 0, 0, 255, 255).
    // CleanBackground must NOT absorb unprotected window pixels!
    let req_unprotected = CaptureRequest {
        rules: std::slice::from_ref(&rule),
        detected_apps: std::slice::from_ref(&app),
        safe_screen_visible_rects: &[],
        taskbar_rect: None,
        taskbar_clock_rect: None,
        taskbar_buttons: &[],
        hide_openscreen_taskbar: false,
        strategy: ProtectionStrategy::Blacklist,
        cover_style: crate::models::CoverStyle::Solid,
        hide_notifications: false,
        drop_if_mid_capture_appearance: false,
        capture_unredacted_local_max_width: 0,
        live: true,
        panic_blackout: false,
        audience_view: true,
        max_width: 320,
    };
    let mut red_bgra = vec![0u8; 4 * 4 * 4];
    for px in red_bgra.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[0, 0, 255, 255]);
    }
    let raw1 = RawDesktopFrame {
        bgra: red_bgra.clone(),
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: Some((vec![app.clone()], vec![app.clone()])),
    };
    let _ = super::pipeline::redact_raw_bgra_frame(raw1, &req_unprotected, &mut bg, Instant::now());

    // Frame 2: User turns Hide ON for Discord. Even without reset(), CleanBackground must NOT
    // replay the bright-red Discord pixels from Frame 1!
    let mut rule_hidden = rule.clone();
    rule_hidden.enabled = true;
    let req_hidden = CaptureRequest {
        rules: std::slice::from_ref(&rule_hidden),
        ..req_unprotected
    };
    let raw2 = RawDesktopFrame {
        bgra: red_bgra,
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: Some((vec![app.clone()], vec![app.clone()])),
    };
    let out2 = super::pipeline::redact_raw_bgra_frame(raw2, &req_hidden, &mut bg, Instant::now())
        .expect("hidden frame should render");
    assert!(
        out2.bgra
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px != &[0, 0, 255, 255]),
        "Hide mode must never replay stale unprotected window pixels from CleanBackground"
    );
}

#[test]
fn test_dxgi_rotate_bgra_strided_all_orientations() {
    use super::dxgi::{rotate_bgra_strided, DisplayRotation};

    // 2x1 scanout image with RowPitch = 12 (8px + 4 bytes padding):
    // (0,0) = A (10,0,0,255), (1,0) = B (20,0,0,255)
    let mut src = vec![0u8; 12];
    src[0..4].copy_from_slice(&[10, 0, 0, 255]);
    src[4..8].copy_from_slice(&[20, 0, 0, 255]);

    let (r90, w90, h90) = rotate_bgra_strided(&src, 2, 1, 12, DisplayRotation::Rotate90);
    assert_eq!((w90, h90), (1, 2));
    assert_eq!(&r90[0..4], &[10, 0, 0, 255]);
    assert_eq!(&r90[4..8], &[20, 0, 0, 255]);

    let (r180, w180, h180) = rotate_bgra_strided(&src, 2, 1, 12, DisplayRotation::Rotate180);
    assert_eq!((w180, h180), (2, 1));
    assert_eq!(&r180[0..4], &[20, 0, 0, 255]);
    assert_eq!(&r180[4..8], &[10, 0, 0, 255]);

    let (r270, w270, h270) = rotate_bgra_strided(&src, 2, 1, 12, DisplayRotation::Rotate270);
    assert_eq!((w270, h270), (1, 2));
    assert_eq!(&r270[0..4], &[20, 0, 0, 255]);
    assert_eq!(&r270[4..8], &[10, 0, 0, 255]);
}

#[test]
fn test_compact_taskbar_icons_vertical_compacts_along_y() {
    let mut rgba = vec![20u8; 10 * 60 * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    for x in 0..4 {
        for y in 10..16 {
            let idx = (y * 10 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
        }
        for y in 18..24 {
            let idx = (y * 10 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[88, 101, 242, 255]);
        }
        for y in 26..32 {
            let idx = (y * 10 + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&[234, 67, 53, 255]);
        }
    }
    let taskbar = WindowRect {
        x: 0,
        y: 0,
        width: 4,
        height: 60,
    };
    let buttons = [
        (
            WindowRect {
                x: 0,
                y: 10,
                width: 4,
                height: 6,
            },
            false,
        ),
        (
            WindowRect {
                x: 0,
                y: 18,
                width: 4,
                height: 6,
            },
            true,
        ),
        (
            WindowRect {
                x: 0,
                y: 26,
                width: 4,
                height: 6,
            },
            false,
        ),
    ];
    compact_taskbar_icons(&mut rgba, 10, 60, &buttons, Some(taskbar));

    assert_eq!(
        &rgba[(12 * 10 + 2) * 4..(12 * 10 + 2) * 4 + 4],
        &[240, 240, 240, 255]
    );
    assert_eq!(
        &rgba[(20 * 10 + 2) * 4..(20 * 10 + 2) * 4 + 4],
        &[234, 67, 53, 255]
    );
    assert_eq!(
        &rgba[(28 * 10 + 2) * 4..(28 * 10 + 2) * 4 + 4],
        &[20, 20, 20, 255]
    );
}

#[test]
fn test_panic_blackout_short_circuits_before_mid_capture_drop() {
    let mut bg = crate::redactor::CleanBackground::new_bgra();
    let discord = DetectedApp {
        hwnd: 999,
        pid: 99,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    let rule = ProtectionRule::from_detected_app(&discord, RedactionMode::Hide);
    let req = CaptureRequest {
        rules: std::slice::from_ref(&rule),
        detected_apps: std::slice::from_ref(&discord),
        safe_screen_visible_rects: &[],
        taskbar_rect: None,
        taskbar_clock_rect: None,
        taskbar_buttons: &[],
        hide_openscreen_taskbar: false,
        strategy: ProtectionStrategy::Blacklist,
        cover_style: crate::models::CoverStyle::Solid,
        hide_notifications: true,
        drop_if_mid_capture_appearance: true, // Would normally drop mid-capture appearance!
        capture_unredacted_local_max_width: 0,
        live: true,
        panic_blackout: true,
        audience_view: true,
        max_width: 320,
    };
    // Discord appears mid-capture (`pre = []`, `post = [discord]`): Panic Blackout MUST NOT drop!
    let raw = RawDesktopFrame {
        bgra: vec![180u8; 4 * 4 * 4],
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: Some((Vec::new(), vec![discord.clone()])),
    };
    let out = super::pipeline::redact_raw_bgra_frame(raw, &req, &mut bg, Instant::now())
        .expect("Panic Blackout must never be dropped on mid-capture window appearance");
    assert_eq!(out.masked_regions, 1);
    assert!(out
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .all(|px| px == &[0, 0, 0, 255]));
}

#[test]
fn test_semi_transparent_unprotected_overlay_does_not_punch_hole_in_redaction() {
    let mut bg = crate::redactor::CleanBackground::new_bgra();
    let overlay = DetectedApp {
        hwnd: 1,
        pid: 1,
        process_name: "overlay.exe".into(),
        display_name: "Overlay".into(),
        window_title: "Overlay".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: true,
    };
    let secret = DetectedApp {
        hwnd: 2,
        pid: 2,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    let secret_rule = ProtectionRule::from_detected_app(&secret, RedactionMode::Cover);
    let apps = vec![overlay, secret];
    let req = CaptureRequest {
        rules: std::slice::from_ref(&secret_rule),
        detected_apps: &apps,
        safe_screen_visible_rects: &[],
        taskbar_rect: None,
        taskbar_clock_rect: None,
        taskbar_buttons: &[],
        hide_openscreen_taskbar: false,
        strategy: ProtectionStrategy::Blacklist,
        cover_style: crate::models::CoverStyle::Solid,
        hide_notifications: false,
        drop_if_mid_capture_appearance: false,
        capture_unredacted_local_max_width: 0,
        live: true,
        panic_blackout: false,
        audience_view: true,
        max_width: 320,
    };
    let mut magenta = vec![0u8; 4 * 4 * 4];
    for px in magenta.as_chunks_mut::<4>().0 {
        px.copy_from_slice(&[255, 0, 255, 255]);
    }
    let raw = RawDesktopFrame {
        bgra: magenta.clone(),
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: Some((apps.clone(), apps.clone())),
    };
    let out = super::pipeline::redact_raw_bgra_frame(raw, &req, &mut bg, Instant::now())
        .expect("frame should render");
    assert_eq!(out.masked_regions, 1);
    // Check no unredacted magenta remains (mouse cursor overlay may paint over a tiny corner)
    assert!(
        out.bgra
            .as_chunks::<4>()
            .0
            .iter()
            .all(|px| px != &[255, 0, 255, 255]),
        "Semi-transparent overlay must NOT leave underlying protected app pixels unredacted"
    );

    // Sanity check: an OPAQUE unprotected overlay DOES occlude the protected app underneath.
    let mut opaque_apps = apps.clone();
    opaque_apps[0].is_semi_transparent = false;
    let req_opaque = CaptureRequest {
        detected_apps: &opaque_apps,
        ..req
    };
    let raw_opaque = RawDesktopFrame {
        bgra: magenta,
        width: 4,
        height: 4,
        phys_width: 4,
        phys_height: 4,
        work_started: Instant::now(),
        paired_apps: Some((opaque_apps.clone(), opaque_apps.clone())),
    };
    let out_opaque =
        super::pipeline::redact_raw_bgra_frame(raw_opaque, &req_opaque, &mut bg, Instant::now())
            .expect("opaque frame should render");
    assert_eq!(out_opaque.masked_regions, 0);
}

#[test]
fn test_merge_heartbeat_paired_apps_preserves_post_z_order_rect_and_tab_title() {
    let rect_old = WindowRect {
        x: 0,
        y: 0,
        width: 400,
        height: 300,
    };
    let rect_new = WindowRect {
        x: 500,
        y: 500,
        width: 400,
        height: 300,
    };
    let protected = DetectedApp {
        hwnd: 10,
        pid: 100,
        process_name: "chrome.exe".into(),
        display_name: "WhatsApp".into(),
        window_title: "WhatsApp - Google Chrome".into(),
        rect: rect_old,
        is_minimized: false,
        icon_key: "whatsapp".into(),
        is_semi_transparent: false,
    };
    let opaque_below = DetectedApp {
        hwnd: 20,
        pid: 200,
        process_name: "explorer.exe".into(),
        display_name: "Explorer".into(),
        window_title: "Files".into(),
        rect: rect_old,
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    // `last_paired.1` owns `last_bgra`: protected window `10` is ON TOP of `20` showing WhatsApp.
    let last_paired = (Vec::new(), vec![protected.clone(), opaque_below.clone()]);

    // Before the next GPU frame, tab switched to "Google", moved to `rect_new`, and `opaque_below`
    // stayed at `rect_old` (plus a brand-new window `30` opened).
    let mut switched = protected.clone();
    switched.window_title = "Google - Google Chrome".into();
    switched.rect = rect_new;
    let brand_new = DetectedApp {
        hwnd: 30,
        pid: 300,
        process_name: "notepad.exe".into(),
        display_name: "Notepad".into(),
        window_title: "notes.txt".into(),
        rect: rect_new,
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };

    let (pre, post) = super::pipeline::merge_heartbeat_paired_apps(
        &last_paired,
        vec![opaque_below, switched.clone(), brand_new.clone()],
    );

    // `post` must stay strictly untouched: `protected` (hwnd 10, WhatsApp, rect_old) remains z=0!
    assert_eq!(post.len(), 2);
    assert_eq!(post[0].hwnd, 10);
    assert_eq!(post[0].window_title, "WhatsApp - Google Chrome");
    assert_eq!(post[0].rect, rect_old);
    assert_eq!(post[1].hwnd, 20);

    // `pre` contains the changed & newly opened windows (not the unchanged `opaque_below`).
    assert!(pre.iter().any(|a| a.hwnd == 30));
    assert!(pre.iter().any(|a| a.hwnd == 10 && a.rect == rect_new));
    assert!(!pre.iter().any(|a| a.hwnd == 20));
}

#[cfg(windows)]
#[test]
#[ignore]
fn bench_pipeline_stages() {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
        for ai in 0..8u32 {
            let Ok(adapter) = factory.EnumAdapters1(ai) else {
                break;
            };
            let desc = adapter.GetDesc1().unwrap();
            let name = String::from_utf16_lossy(
                &desc
                    .Description
                    .iter()
                    .copied()
                    .take_while(|&c| c != 0)
                    .collect::<Vec<u16>>(),
            );
            println!(
                "ADAPTER {ai}: {name} | vendor=0x{:04x} | luid=0x{:08x}_{:08x}",
                desc.VendorId, desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart
            );
            for oi in 0..8u32 {
                let Ok(out) = adapter.EnumOutputs(oi) else {
                    break;
                };
                let od = out.GetDesc().unwrap();
                let c = od.DesktopCoordinates;
                println!(
                    "  OUTPUT {oi}: attached={} coords=({},{} -> {},{})",
                    od.AttachedToDesktop.as_bool(),
                    c.left,
                    c.top,
                    c.right,
                    c.bottom
                );
            }
        }
    }

    let t0 = Instant::now();
    let apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
    let dt_enum = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "enumerate_detected_apps: {:.3} ms ({} apps)",
        dt_enum,
        apps.len()
    );

    let t0 = Instant::now();
    let mut wgc = unsafe { super::wgc::WgcDesktopCapturer::try_new() };
    println!(
        "super::wgc::WgcDesktopCapturer::try_new: ok={} ({:.3} ms)",
        wgc.is_some(),
        t0.elapsed().as_secs_f64() * 1000.0
    );
    if let Some(ref mut c) = wgc {
        for i in 0..8 {
            let t = Instant::now();
            let res = unsafe { c.capture_bgra(1280, None, i as u64 + 1, false) };
            let dt = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "WGC frame {i}: {:.3} ms | ok={} | downscaler={} | disabled={} | staging={}x{}",
                dt,
                matches!(res, Ok(Some(_))),
                c.downscaler.is_some(),
                c.downscaler_disabled,
                c.staging_w,
                c.staging_h
            );
        }
    }
}

#[test]
fn test_stale_capture_gap_detects_pause_after_blackout_or_freeze() {
    use std::time::Duration;

    let now = Instant::now();
    // Initial capture has no prior poll timestamp
    assert!(!is_stale_capture_gap(None, now));

    // Active streaming cadence (8ms / 16ms / 60ms) must NOT trigger a stale pool reset
    assert!(!is_stale_capture_gap(
        now.checked_sub(Duration::from_millis(8)),
        now
    ));
    assert!(!is_stale_capture_gap(
        now.checked_sub(Duration::from_millis(60)),
        now
    ));

    // Resuming after Panic Blackout, Screen Freeze, or Safe Screen minimize (>= 150ms gap)
    // MUST trigger a stale pool reset so pre-queued WGC/DXGI frames can never leak private apps.
    assert!(is_stale_capture_gap(
        now.checked_sub(STALE_CAPTURE_GAP),
        now
    ));
    assert!(is_stale_capture_gap(
        now.checked_sub(Duration::from_secs(3)),
        now
    ));
}
