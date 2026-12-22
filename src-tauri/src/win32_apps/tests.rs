use super::*;
use crate::models::{ProtectionRule, RedactionMode};

#[test]
fn test_classify_process_known_apps() {
    assert_eq!(
        classify_process("WhatsApp.exe", "WhatsApp"),
        ("WhatsApp".into(), "whatsapp".into())
    );
    assert_eq!(
        classify_process("chrome.exe", "Lofi Beats - YouTube - Google Chrome"),
        ("YouTube".into(), "youtube".into())
    );
    assert_eq!(
        classify_process("Discord.exe", "#dev - Discord"),
        ("Discord".into(), "discord".into())
    );
    assert_eq!(
        classify_process("Code.exe", ".env.local - Visual Studio Code"),
        ("VS Code".into(), "code".into())
    );
}

#[test]
fn test_classify_process_generic_fallback() {
    assert_eq!(
        classify_process("spotify.exe", "Spotify Free"),
        ("Spotify".into(), "appWindow".into())
    );
}

#[test]
fn test_display_affinity_value_toggle() {
    assert_eq!(display_affinity_value(true), 0x0000_0011);
    assert_eq!(display_affinity_value(false), 0x0000_0000);
}

#[test]
fn test_taskbar_button_matches_hide_rules_only_targets_hidden_app() {
    use crate::models::{ProtectionRule, RedactionMode, RuleCategory};

    let discord_hide = ProtectionRule {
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
    let chrome_blur = ProtectionRule {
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
        allowlisted: false,
        mode: RedactionMode::Blur,
        pinned: false,
    };

    let dc_btn = TaskbarAppButton {
        name: "Discord - 1 running window".into(),
        automation_id: "Appid: com.squirrel.Discord.Discord".into(),
        rect: WindowRect {
            x: 800,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let chrome_btn = TaskbarAppButton {
        name: "Google Chrome - 2 running windows".into(),
        automation_id: "Appid: Chrome".into(),
        rect: WindowRect {
            x: 848,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let explorer_btn = TaskbarAppButton {
        name: "File Explorer - 1 running window".into(),
        automation_id: "Appid: Microsoft.Windows.Explorer".into(),
        rect: WindowRect {
            x: 752,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let start_btn = TaskbarAppButton {
        name: "Start".into(),
        automation_id: "StartButton".into(),
        rect: WindowRect {
            x: 500,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: false,
    };

    // Active Discord Hide rule matches Discord button only
    assert!(taskbar_button_matches_rule(&dc_btn, &discord_hide));
    assert!(!taskbar_button_matches_rule(&chrome_btn, &discord_hide));
    assert!(!taskbar_button_matches_rule(&explorer_btn, &discord_hide));
    assert!(!taskbar_button_matches_rule(&start_btn, &discord_hide));

    // Blur and Cover rules MUST keep the app's taskbar icon visible — ONLY Hide removes it!
    assert!(!taskbar_button_matches_rule(&chrome_btn, &chrome_blur));
    let mut chrome_cover = chrome_blur.clone();
    chrome_cover.mode = RedactionMode::Cover;
    assert!(!taskbar_button_matches_rule(&chrome_btn, &chrome_cover));
    let mut chrome_hide = chrome_blur;
    chrome_hide.mode = RedactionMode::Hide;
    assert!(taskbar_button_matches_rule(&chrome_btn, &chrome_hide));
}

#[test]
fn test_should_include_untitled_startup_window_catches_discord_skips_shell() {
    let big = WindowRect {
        x: 100,
        y: 80,
        width: 1280,
        height: 720,
    };
    let tiny = WindowRect {
        x: 0,
        y: 0,
        width: 120,
        height: 80,
    };

    // Electron cold-start Discord / WhatsApp window before title loads -> MUST catch!
    assert!(should_include_untitled_startup_window(
        "Discord.exe",
        false,
        false,
        big
    ));
    assert!(should_include_untitled_startup_window(
        "WhatsApp.Root.exe",
        false,
        false,
        big
    ));

    // Shell/system hosts, minimized, toolwindows, or tiny helper windows -> MUST skip!
    assert!(!should_include_untitled_startup_window(
        "explorer.exe",
        false,
        false,
        big
    ));
    assert!(!should_include_untitled_startup_window(
        "ShellExperienceHost.exe",
        false,
        false,
        big
    ));
    assert!(!should_include_untitled_startup_window(
        "Discord.exe",
        true,
        false,
        big
    ));
    assert!(!should_include_untitled_startup_window(
        "Discord.exe",
        false,
        true,
        big
    ));
    assert!(!should_include_untitled_startup_window(
        "Discord.exe",
        false,
        false,
        tiny
    ));
}

#[test]
fn test_is_windows_notification_toast_catches_banners_and_skips_apps() {
    let toast = DetectedApp {
        hwnd: 500,
        pid: 99,
        process_name: "ShellExperienceHost.exe".into(),
        display_name: "ShellExperienceHost".into(),
        window_title: "New notification".into(),
        rect: WindowRect {
            x: 1500,
            y: 900,
            width: 396,
            height: 152,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    assert!(is_windows_notification_toast(&toast));

    // Fullscreen ShellExperienceHost overlay or regular Discord window must NOT match
    let big_shell = DetectedApp {
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        ..toast.clone()
    };
    assert!(!is_windows_notification_toast(&big_shell));

    let discord = DetectedApp {
        process_name: "Discord.exe".into(),
        window_title: "New notification - Discord".into(),
        ..toast
    };
    assert!(!is_windows_notification_toast(&discord));
}

#[test]
fn test_taskbar_button_matches_office_and_obs_aliases() {
    let ppt_rule = ProtectionRule {
        id: "app-powerpnt".into(),
        name: "Powerpnt".into(),
        short_name: "Powerpnt".into(),
        source_label: "POWERPNT.EXE".into(),
        match_process: Some("powerpnt".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let ppt_btn = TaskbarAppButton {
        name: "PowerPoint - 1 running window".into(),
        automation_id: "Appid: Microsoft.Office.POWERPNT.EXE.15".into(),
        rect: WindowRect {
            x: 700,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(taskbar_button_matches_rule(&ppt_btn, &ppt_rule));
}

#[test]
fn test_classify_process_zoom_and_cpthost() {
    assert!(is_zoom_process("Zoom.exe"));
    assert!(is_zoom_process("CptHost.exe"));
    assert!(!is_zoom_process("Discord.exe"));
    assert_eq!(
        classify_process("Zoom.exe", "Zoom Workplace"),
        ("Zoom".into(), "zoom".into())
    );
    assert_eq!(
        classify_process("CptHost.exe", ""),
        ("Zoom".into(), "zoom".into())
    );
}

#[test]
fn test_should_include_zoom_window_catches_floating_toolbar_skips_helpers() {
    let toolbar = WindowRect {
        x: 420,
        y: 0,
        width: 580,
        height: 40,
    };
    let float_notif = WindowRect {
        x: 100,
        y: 20,
        width: 240,
        height: 57,
    };
    let meeting = WindowRect {
        x: 0,
        y: 0,
        width: 1280,
        height: 720,
    };

    // Floating share toolbar (40px tall, empty title) & meeting windows MUST be included
    assert!(should_include_zoom_window(
        "ZPControlPanelClass",
        "",
        false,
        toolbar
    ));
    assert!(should_include_zoom_window(
        "zFloatWidgetNotifiWndClass",
        "",
        false,
        float_notif
    ));
    assert!(should_include_zoom_window(
        "ConfMultiTabContentWndClass",
        "Zoom Workplace",
        false,
        meeting
    ));
    assert!(should_include_zoom_window(
        "ZPPTMainFrmWndClassEx",
        "Zoom Workplace",
        true,
        meeting
    ));

    // Shadow, tooltip, notifier, and accessibility helpers MUST be skipped
    assert!(!should_include_zoom_window(
        "ZoomShadowFrameClass",
        "ZoomPTUIShadow",
        false,
        meeting
    ));
    assert!(!should_include_zoom_window(
        "tooltips_class32",
        "",
        false,
        meeting
    ));
    assert!(!should_include_zoom_window(
        "CVideoCapDevicesNotifier_0x123",
        "",
        false,
        meeting
    ));
    assert!(!should_include_zoom_window(
        "zoom_acc_notify_wnd",
        "",
        false,
        WindowRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0
        }
    ));
}

#[test]
fn test_taskbar_button_matches_zoom_workplace_only_in_hide_mode() {
    let zoom_btn = TaskbarAppButton {
        name: "Zoom Workplace - 1 running window".into(),
        automation_id: "Appid: Zoom.Zoom".into(),
        rect: WindowRect {
            x: 650,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let mut zoom_rule = ProtectionRule::from_detected_app(
        &DetectedApp {
            hwnd: 1,
            pid: 1,
            process_name: "Zoom.exe".into(),
            display_name: "Zoom".into(),
            window_title: "Zoom Workplace".into(),
            rect: WindowRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            },
            is_minimized: false,
            icon_key: "zoom".into(),
            is_semi_transparent: false,
        },
        RedactionMode::Hide,
    );
    assert!(taskbar_button_matches_rule(&zoom_btn, &zoom_rule));

    zoom_rule.mode = RedactionMode::Blur;
    assert!(!taskbar_button_matches_rule(&zoom_btn, &zoom_rule));
    zoom_rule.mode = RedactionMode::Cover;
    assert!(!taskbar_button_matches_rule(&zoom_btn, &zoom_rule));
}

#[test]
fn test_taskbar_button_matches_hyphenated_and_custom_title_apps() {
    use crate::models::{DetectedApp, ProtectionRule, RedactionMode, RuleCategory, WindowRect};

    let bitter_rule = ProtectionRule {
        id: "app-bitter-ai".into(),
        name: "Bitter-ai".into(),
        short_name: "Bitter-ai".into(),
        source_label: "bitter-ai.exe".into(),
        match_process: Some("bitter-ai".into()),
        match_title_contains: None,
        match_any: false,
        category: RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let bitter_btn = TaskbarAppButton {
        name: "Bitter AI - 1 running window".into(),
        automation_id: "Appid: com.bitter.desktop".into(),
        rect: WindowRect {
            x: 900,
            y: 1032,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    // Matches even without detected_apps (e.g. pinned taskbar icon) via hyphen->space normalization
    assert!(taskbar_button_matches_rule(&bitter_btn, &bitter_rule));

    // Custom-title exe (`KOS-PostInstall.exe` -> `"KernelOS Toolbox"`) matches via live detected_apps
    let kos_rule = ProtectionRule {
        id: "app-kos-postinstall".into(),
        name: "KOS-PostInstall".into(),
        short_name: "KOS-PostInstall".into(),
        source_label: "KOS-PostInstall.exe".into(),
        match_process: Some("kos-postinstall".into()),
        match_title_contains: None,
        match_any: false,
        category: RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let kos_btn = TaskbarAppButton {
        name: "KernelOS Toolbox - 1 running window".into(),
        automation_id: "Appid: KernelOS.Toolbox".into(),
        rect: WindowRect {
            x: 948,
            y: 1032,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let detected = vec![DetectedApp {
        hwnd: 1180876,
        pid: 176524,
        process_name: "KOS-PostInstall.exe".into(),
        window_title: "KernelOS Toolbox".into(),
        display_name: "KOS-PostInstall".into(),
        icon_key: "appWindow".into(),
        rect: WindowRect {
            x: 241,
            y: 48,
            width: 1438,
            height: 925,
        },
        is_minimized: false,
        is_semi_transparent: false,
    }];
    assert!(taskbar_button_matches_rule_with_apps(
        &kos_btn, &kos_rule, &detected
    ));
    // Does not falsely match unrelated buttons
    assert!(!taskbar_button_matches_rule_with_apps(
        &bitter_btn,
        &kos_rule,
        &detected
    ));
}

#[test]
fn test_deduplicate_taskbar_buttons_preserves_vertical_and_multirow_buttons() {
    let row0_a = TaskbarAppButton {
        name: "Chrome".into(),
        automation_id: "Appid: Chrome".into(),
        rect: WindowRect {
            x: 100,
            y: 980,
            width: 44,
            height: 44,
        },
        is_app: true,
    };
    let row1_a = TaskbarAppButton {
        name: "Discord".into(),
        automation_id: "Appid: Discord".into(),
        rect: WindowRect {
            x: 100,
            y: 1030,
            width: 44,
            height: 44,
        },
        is_app: true,
    };
    // Exact same X as row0_a, different Y (multi-row / vertical taskbar) — MUST keep BOTH!
    let nested_dup = TaskbarAppButton {
        name: "Chrome inner".into(),
        automation_id: "".into(),
        rect: WindowRect {
            x: 104,
            y: 984,
            width: 36,
            height: 36,
        },
        is_app: false,
    };

    let deduped = super::taskbar::deduplicate_taskbar_buttons(vec![row0_a, row1_a, nested_dup]);
    assert_eq!(deduped.len(), 2);
    assert_eq!(deduped[0].name, "Chrome");
    assert_eq!(deduped[1].name, "Discord");
}

#[test]
fn test_deduplicate_taskbar_buttons_prefers_appid_over_higher_inner_child() {
    let inner_badge = TaskbarAppButton {
        name: "Close".into(),
        automation_id: "".into(),
        rect: WindowRect {
            x: 102,
            y: 1030, // 2px higher than parent button!
            width: 24,
            height: 24,
        },
        is_app: true,
    };
    let discord_btn = TaskbarAppButton {
        name: "Discord - 1 running window".into(),
        automation_id: "Appid: com.squirrel.Discord.Discord".into(),
        rect: WindowRect {
            x: 100,
            y: 1032,
            width: 44,
            height: 48,
        },
        is_app: true,
    };

    let deduped = super::taskbar::deduplicate_taskbar_buttons(vec![inner_badge, discord_btn]);
    assert_eq!(deduped.len(), 1);
    assert_eq!(
        deduped[0].automation_id,
        "Appid: com.squirrel.Discord.Discord"
    );
    assert_eq!(deduped[0].rect.width, 44);
}

#[test]
fn test_classify_process_checks_exe_before_title_keywords() {
    assert_eq!(
        classify_process("Discord.exe", "YouTube Watch Together - Discord"),
        ("Discord".into(), "discord".into())
    );
    assert_eq!(
        classify_process("Code.exe", "whatsapp-bot.ts - Visual Studio Code"),
        ("VS Code".into(), "code".into())
    );
    // Browser still classifies YouTube tab cleanly
    assert_eq!(
        classify_process("chrome.exe", "Lofi Beats - YouTube - Google Chrome"),
        ("YouTube".into(), "youtube".into())
    );
    // All 16 browsers + no loose substring false-positives (codec.exe != VS Code)
    assert_eq!(
        classify_process("arc.exe", "Arc"),
        ("Arc".into(), "chrome".into())
    );
    assert_eq!(
        classify_process("librewolf.exe", ""),
        ("LibreWolf".into(), "chrome".into())
    );
    assert_eq!(
        classify_process("codec.exe", "Video Codec"),
        ("Codec".into(), "appWindow".into())
    );
    // Native non-browser non-UWP apps must ignore title hints like "discord" or "whatsapp"
    assert_eq!(
        classify_process("notepad.exe", "discord-notes.txt - Notepad"),
        ("Notepad".into(), "appWindow".into())
    );
    assert_eq!(
        classify_process("explorer.exe", "WhatsApp Backup"),
        ("Explorer".into(), "appWindow".into())
    );
    // UWP host still honors title hints (including Telegram)
    assert_eq!(
        classify_process("ApplicationFrameHost.exe", "WhatsApp"),
        ("WhatsApp".into(), "whatsapp".into())
    );
    assert_eq!(
        classify_process("ApplicationFrameHost.exe", "Telegram"),
        ("Telegram".into(), "telegram".into())
    );
    assert_eq!(
        classify_process("Telegram.exe", "Telegram"),
        ("Telegram".into(), "telegram".into())
    );
}

#[test]
fn test_browser_window_title_tail_does_not_match_other_app_taskbar_button() {
    let chrome_rule = ProtectionRule {
        id: "app-chrome".into(),
        name: "Chrome".into(),
        short_name: "Chrome".into(),
        source_label: "chrome.exe".into(),
        match_process: Some("chrome".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "chrome".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let chrome_with_discord_tab = DetectedApp {
        hwnd: 99,
        pid: 1234,
        process_name: "chrome.exe".into(),
        display_name: "Discord".into(),
        window_title: "Chat | Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    let discord_btn = TaskbarAppButton {
        name: "Discord - 1 running window".into(),
        automation_id: "Appid: com.squirrel.Discord.Discord".into(),
        rect: WindowRect {
            x: 800,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(!taskbar_button_matches_rule_with_apps(
        &discord_btn,
        &chrome_rule,
        &[chrome_with_discord_tab]
    ));

    // Non-browser app whose title ends in `" | Discord"` must NOT hide Discord's taskbar button
    let notepad_rule = ProtectionRule {
        id: "app-notepad".into(),
        name: "Notepad".into(),
        short_name: "Notepad".into(),
        source_label: "notepad.exe".into(),
        match_process: Some("notepad".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let notepad_with_discord_title = DetectedApp {
        hwnd: 100,
        pid: 2000,
        process_name: "notepad.exe".into(),
        display_name: "Notepad".into(),
        window_title: "notes | Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    let real_discord = DetectedApp {
        hwnd: 101,
        pid: 2001,
        process_name: "Discord.exe".into(),
        display_name: "Discord".into(),
        window_title: "Discord".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "discord".into(),
        is_semi_transparent: false,
    };
    assert!(!taskbar_button_matches_rule_with_apps(
        &discord_btn,
        &notepad_rule,
        &[notepad_with_discord_title, real_discord]
    ));

    // Alias collision (`POWERPNT.EXE` -> `"PowerPoint"`) & substring collision (`"notes - Open"` -> `"OpenScreen"`)
    let notepad_ppt = DetectedApp {
        hwnd: 102,
        pid: 2002,
        process_name: "notepad.exe".into(),
        display_name: "Notepad".into(),
        window_title: "Deck notes - PowerPoint".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    let real_ppt = DetectedApp {
        hwnd: 103,
        pid: 2003,
        process_name: "POWERPNT.EXE".into(),
        display_name: "POWERPNT".into(),
        window_title: "Slides".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    let ppt_btn = TaskbarAppButton {
        name: "PowerPoint - 1 running window".into(),
        automation_id: "Appid: Microsoft.Office.POWERPNT.EXE.15".into(),
        rect: WindowRect {
            x: 900,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(!taskbar_button_matches_rule_with_apps(
        &ppt_btn,
        &notepad_rule,
        &[notepad_ppt, real_ppt]
    ));

    let notepad_open = DetectedApp {
        hwnd: 104,
        pid: 2004,
        process_name: "notepad.exe".into(),
        display_name: "Notepad".into(),
        window_title: "notes - Open".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 800,
            height: 600,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    let openscreen_btn = TaskbarAppButton {
        name: "OpenScreen - 1 running window".into(),
        automation_id: "Appid: com.openscreen.privacy".into(),
        rect: WindowRect {
            x: 950,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(!taskbar_button_matches_rule_with_apps(
        &openscreen_btn,
        &notepad_rule,
        &[notepad_open]
    ));
}

#[test]
fn test_taskbar_stopwords_and_title_do_not_match_appid_or_unrelated_apps() {
    let notepad_rule = ProtectionRule {
        id: "app-notepad".into(),
        name: "Notepad".into(),
        short_name: "Notepad".into(),
        source_label: "notepad.exe".into(),
        match_process: Some("notepad".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let spotify_btn = TaskbarAppButton {
        name: "Spotify - 1 running window".into(),
        automation_id: "Appid: SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify".into(),
        rect: WindowRect {
            x: 700,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    for title in [
        "My Project - App",
        "Task - Run",
        "Editor - Window",
        "Cfg - Com",
    ] {
        let app = DetectedApp {
            hwnd: 201,
            pid: 3001,
            process_name: "notepad.exe".into(),
            display_name: "Notepad".into(),
            window_title: title.into(),
            rect: WindowRect {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
            },
            is_minimized: false,
            icon_key: "appWindow".into(),
            is_semi_transparent: false,
        };
        assert!(
            !taskbar_button_matches_rule_with_apps(&spotify_btn, &notepad_rule, &[app]),
            "Title {title:?} must not match Spotify taskbar button"
        );
    }

    // `WINWORD.EXE` alias must be `"microsoft word"` (not bare `"word"`) so 1Password / Bitwarden stay visible
    let word_rule = ProtectionRule {
        id: "app-winword".into(),
        name: "Winword".into(),
        short_name: "Winword".into(),
        source_label: "WINWORD.EXE".into(),
        match_process: Some("winword".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let onepass_btn = TaskbarAppButton {
        name: "1Password - 1 running window".into(),
        automation_id: "Appid: AgileBits.1Password".into(),
        rect: WindowRect {
            x: 750,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    let bitwarden_btn = TaskbarAppButton {
        name: "Bitwarden - 1 running window".into(),
        automation_id: "Appid: 8bitSolutions.Bitwarden".into(),
        rect: WindowRect {
            x: 800,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(!taskbar_button_matches_rule(&onepass_btn, &word_rule));
    assert!(!taskbar_button_matches_rule(&bitwarden_btn, &word_rule));
}

#[test]
fn test_strict_taskbar_match_ignores_title_heuristics_and_browser_titles_do_not_suppress_hide() {
    let notepad_rule = ProtectionRule {
        id: "app-notepad".into(),
        name: "Notepad".into(),
        short_name: "Notepad".into(),
        source_label: "notepad.exe".into(),
        match_process: Some("notepad".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let vscode_btn = TaskbarAppButton {
        name: "Visual Studio Code".into(),
        automation_id: "Appid: Microsoft.VisualStudioCode".into(),
        rect: WindowRect {
            x: 700,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    // In Allowlist mode, strict matching must NOT expose a pinned VS Code icon just because
    // an allowlisted Notepad window happens to be titled "notes - Code".
    assert!(!taskbar_button_matches_rule_strict(
        &vscode_btn,
        &notepad_rule
    ));
    let notepad_btn = TaskbarAppButton {
        name: "Notepad - 1 running window".into(),
        automation_id: "Appid: Microsoft.WindowsNotepad".into(),
        rect: WindowRect {
            x: 748,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(taskbar_button_matches_rule_strict(
        &notepad_btn,
        &notepad_rule
    ));

    // In Blacklist mode, a browser tab mentioning "KernelOS Toolbox" must NOT suppress hiding
    // KOS-PostInstall.exe's taskbar button.
    let kos_rule = ProtectionRule {
        id: "app-kos-postinstall".into(),
        name: "KOS-PostInstall".into(),
        short_name: "KOS-PostInstall".into(),
        source_label: "KOS-PostInstall.exe".into(),
        match_process: Some("kos-postinstall".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: false,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    let kos_app = DetectedApp {
        hwnd: 401,
        pid: 4001,
        process_name: "KOS-PostInstall.exe".into(),
        display_name: "KernelOS Toolbox".into(),
        window_title: "KernelOS Toolbox".into(),
        rect: WindowRect {
            x: 0,
            y: 0,
            width: 900,
            height: 600,
        },
        is_minimized: false,
        icon_key: "appWindow".into(),
        is_semi_transparent: false,
    };
    let chrome_app = DetectedApp {
        hwnd: 402,
        pid: 4002,
        process_name: "chrome.exe".into(),
        display_name: "Chrome".into(),
        window_title: "Docs - KernelOS Toolbox - Google Chrome".into(),
        rect: WindowRect {
            x: 100,
            y: 100,
            width: 1200,
            height: 800,
        },
        is_minimized: false,
        icon_key: "chrome".into(),
        is_semi_transparent: false,
    };
    let kos_btn = TaskbarAppButton {
        name: "KernelOS Toolbox - 1 running window".into(),
        automation_id: "Appid: KOS.PostInstall".into(),
        rect: WindowRect {
            x: 800,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };
    assert!(taskbar_button_matches_rule_with_apps(
        &kos_btn,
        &kos_rule,
        &[kos_app, chrome_app]
    ));
}

#[test]
fn only_fully_opaque_layers_can_occlude() {
    assert_eq!(layered_alpha(0), LayerOpacity::Invisible);
    for alpha in 1..=254 {
        assert_eq!(layered_alpha(alpha), LayerOpacity::Partial);
    }
    assert_eq!(layered_alpha(255), LayerOpacity::Opaque);
}

#[test]
fn test_strict_taskbar_match_does_not_leak_substring_or_prefixed_apps() {
    let code_rule = ProtectionRule {
        id: "app-code".into(),
        name: "VS Code".into(),
        short_name: "VS Code".into(),
        source_label: "Code.exe".into(),
        match_process: Some("code".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "code".into(),
        enabled: true,
        allowlisted: true,
        mode: RedactionMode::Hide,
        pinned: false,
    };

    let make_btn = |name: &str, automation_id: &str| TaskbarAppButton {
        name: name.into(),
        automation_id: automation_id.into(),
        rect: WindowRect {
            x: 700,
            y: 1152,
            width: 44,
            height: 48,
        },
        is_app: true,
    };

    // Real allowlisted VS Code taskbar buttons MUST match
    assert!(taskbar_button_matches_rule_strict(
        &make_btn(
            "Visual Studio Code - 2 running windows",
            "Appid: Microsoft.VisualStudioCode"
        ),
        &code_rule
    ));
    assert!(taskbar_button_matches_rule_strict(
        &make_btn(
            "Editor",
            r"Appid: C:\Users\Dev\AppData\Local\Programs\Microsoft VS Code\Code.exe"
        ),
        &code_rule
    ));

    // Unrelated private apps containing "code" as substring or prefix MUST NOT leak on taskbar
    for (name, aid) in [
        (
            "Passcode Vault - 1 running window",
            "Appid: com.example.passcode",
        ),
        ("Barcode Wallet", "Appid: BarcodeWallet"),
        (
            "Code-Private - 1 running window",
            r"Appid: C:\Apps\Code-private.exe",
        ),
        ("Decoder Pro", "Appid: DecoderPro"),
    ] {
        assert!(
            !taskbar_button_matches_rule_strict(&make_btn(name, aid), &code_rule),
            "Allowlisting Code.exe must not expose private taskbar icon {name:?} ({aid:?})"
        );
    }

    // Short process stems like Git.exe must not leak "Digital Bank"
    let git_rule = ProtectionRule {
        id: "app-git".into(),
        name: "Git".into(),
        short_name: "Git".into(),
        source_label: "git.exe".into(),
        match_process: Some("git".into()),
        match_title_contains: None,
        match_any: false,
        category: crate::models::RuleCategory::App,
        icon_key: "appWindow".into(),
        enabled: true,
        allowlisted: true,
        mode: RedactionMode::Hide,
        pinned: false,
    };
    assert!(!taskbar_button_matches_rule_strict(
        &make_btn("Digital Bank - 1 running window", "Appid: DigitalBank"),
        &git_rule
    ));
}

#[test]
fn test_layered_window_occludes_safe_screen_rejects_partial_alpha_and_colorkey() {
    const LWA_COLORKEY_BIT: u32 = 0x0000_0001;
    const LWA_ALPHA_BIT: u32 = 0x0000_0002;

    // Non-Zoom layered window must be strictly opaque (alpha=255, no colorkey, known attrs)
    assert!(super::affinity::layered_window_occludes_safe_screen(
        false,
        Some((255, LWA_ALPHA_BIT))
    ));
    assert!(!super::affinity::layered_window_occludes_safe_screen(
        false,
        Some((245, LWA_ALPHA_BIT))
    ));
    assert!(!super::affinity::layered_window_occludes_safe_screen(
        false,
        Some((255, LWA_ALPHA_BIT | LWA_COLORKEY_BIT))
    ));
    assert!(!super::affinity::layered_window_occludes_safe_screen(
        false, None
    ));

    // Zoom floating toolbar preserves intentional >= 80 alpha threshold so it is not erased
    assert!(super::affinity::layered_window_occludes_safe_screen(
        true,
        Some((200, LWA_ALPHA_BIT))
    ));
    assert!(!super::affinity::layered_window_occludes_safe_screen(
        true,
        Some((40, LWA_ALPHA_BIT))
    ));
}
