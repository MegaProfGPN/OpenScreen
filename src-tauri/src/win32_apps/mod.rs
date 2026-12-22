use crate::models::{DetectedApp, WindowRect};
use thiserror::Error;

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LayerOpacity {
    Invisible,
    Partial,
    Opaque,
}

#[cfg(any(windows, test))]
pub(crate) fn layered_alpha(alpha: u8) -> LayerOpacity {
    match alpha {
        0 => LayerOpacity::Invisible,
        255 => LayerOpacity::Opaque,
        _ => LayerOpacity::Partial,
    }
}

#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("Failed to set window display affinity on HWND {0}")]
    DisplayAffinityFailed(isize),
    #[error("Platform operation only supported on Windows")]
    UnsupportedPlatform,
}

/// Returns `true` for Zoom desktop processes (`Zoom.exe` and its screen-share/toolbar host `CptHost.exe`).
pub fn is_zoom_process(process_name: &str) -> bool {
    let lower = process_name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    stem == "zoom" || stem == "cpthost" || stem.starts_with("zoom_")
}

/// Returns `true` when a visible top-level window owned by `Zoom.exe` or `CptHost.exe` is an
/// actual user-visible Zoom surface (meeting window, Zoom Workplace, floating share toolbar,
/// mini video panel, or Zoom popup) rather than an internal shadow/accessibility/notifier helper.
pub fn should_include_zoom_window(
    class_name: &str,
    _window_title: &str,
    is_minimized: bool,
    rect: WindowRect,
) -> bool {
    let cls_lower = class_name.trim().to_ascii_lowercase();
    if cls_lower.is_empty()
        || cls_lower == "zoomshadowframeclass"
        || cls_lower == "tooltips_class32"
        || cls_lower == "gdi+ hook window class"
        || cls_lower == "cpt message window"
        || cls_lower == "batterypowermonitorclass"
        || cls_lower == "annotationbutton"
        || cls_lower.starts_with("zoom_acc_notify")
        || cls_lower.starts_with("zoom_pt_acc_notify")
        || cls_lower.starts_with("zoom_pt_notification_app_bar")
        || cls_lower.starts_with("cvideocapdevicesnotifier")
        || cls_lower.starts_with("tasksyncwindow_")
        || cls_lower.contains("shadow")
    {
        return false;
    }

    if is_minimized {
        // Keep minimized main/meeting windows in the app list, skip minimized helper overlays
        return matches!(
            cls_lower.as_str(),
            "zpptmainfrmwndclassex"
                | "confmultitabcontentwndclass"
                | "zpptenhanceloginmainwindowclassex"
                | "zpcontentviewwndclass"
        );
    }

    // Zoom's floating screen-share toolbar is ~460x38px and collapsed video strip is ~220x44px
    rect.width >= 120 && rect.height >= 28
}

/// Fast (< 0.02 ms) check for whether Zoom Workplace / Zoom Meeting is currently running on this PC.
/// Used by `OpenScreen Safe Screen` so it stays on-screen at `HWND_BOTTOM` (never parked off-screen
/// where Zoom's Share Window picker & capture engine filter it out).
#[cfg(windows)]
pub fn is_zoom_running() -> bool {
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    unsafe {
        let classes = [
            w!("ZPPTMainFrmWndClassEx"),
            w!("ConfMultiTabContentWndClass"),
            w!("ZPPTEnhanceLoginMainWindowClassEx"),
            w!("ZPContentViewWndClass"),
            w!("cpt message window"),
        ];
        classes
            .iter()
            .any(|cls| FindWindowW(*cls, None).is_ok_and(|h| !h.is_invalid()))
    }
}

#[cfg(not(windows))]
pub fn is_zoom_running() -> bool {
    false
}

/// Normalizes an executable filename (e.g. `WhatsApp.exe` -> `WhatsApp`, `Code.exe` -> `VS Code`)
/// and picks a matching Tabler icon key.
pub fn classify_process(exe_name: &str, window_title: &str) -> (String, String) {
    let lower = exe_name.trim().to_lowercase();
    let stem = lower
        .strip_suffix(".root.exe")
        .or_else(|| lower.strip_suffix(".exe"))
        .or_else(|| lower.strip_suffix(".root"))
        .unwrap_or(&lower);
    let title_lower = window_title.to_lowercase();

    // Check explicit non-browser executable stems BEFORE title keywords so e.g. Discord,
    // Zoom, or VS Code viewing something titled "YouTube" or "WhatsApp" is never misclassified,
    // and unrelated names like `codec.exe` / `monochrome.exe` never falsely match VS Code / Chrome.
    if stem == "whatsapp" || stem.starts_with("whatsapp.") {
        return ("WhatsApp".into(), "whatsapp".into());
    }
    if stem == "discord"
        || stem.starts_with("discord.")
        || stem == "discordcanary"
        || stem == "discordptb"
    {
        return ("Discord".into(), "discord".into());
    }
    if stem == "telegram" || stem.starts_with("telegram.") {
        return ("Telegram".into(), "telegram".into());
    }
    if is_zoom_process(&lower) {
        return ("Zoom".into(), "zoom".into());
    }
    if matches!(stem, "code" | "cursor" | "windowsterminal")
        || stem.starts_with("code-")
        || stem.starts_with("code.")
    {
        return ("VS Code".into(), "code".into());
    }

    // Only inspect web/UWP title hints for browsers & UWP host (`ApplicationFrameHost.exe`)
    // so native apps like `notepad.exe` ("discord-notes.txt") are never misclassified.
    if stem == "applicationframehost" {
        // Never grant a shared host a known identity on a substring hit.
        // Do not persist unrecognized window titles as rule names.
        let (label, icon) = match crate::models::normalized_title(window_title).as_str() {
            "whatsapp" => ("WhatsApp", "whatsapp"),
            "telegram" => ("Telegram", "telegram"),
            "discord" => ("Discord", "discord"),
            "zoom" | "zoom meeting" | "zoom workplace" => ("Zoom", "zoom"),
            "youtube" => ("YouTube", "youtube"),
            "calculator" => ("Calculator", "appWindow"),
            "photos" => ("Photos", "appWindow"),
            "settings" => ("Settings", "appWindow"),
            _ => ("ApplicationFrameHost", "appWindow"),
        };
        return (label.into(), icon.into());
    }
    if crate::models::is_browser_process(&lower) {
        if title_lower.contains("youtube") {
            return ("YouTube".into(), "youtube".into());
        }
        if title_lower.contains("whatsapp") {
            return ("WhatsApp".into(), "whatsapp".into());
        }
        if title_lower.contains("discord") {
            return ("Discord".into(), "discord".into());
        }
        if title_lower.contains("telegram") {
            return ("Telegram".into(), "telegram".into());
        }
        if title_lower.contains("zoom workplace") || title_lower.contains("zoom meeting") {
            return ("Zoom".into(), "zoom".into());
        }
    }

    let browser_name = match stem {
        "chrome" => Some("Chrome"),
        "msedge" => Some("Edge"),
        "brave" => Some("Brave"),
        "firefox" => Some("Firefox"),
        "opera" => Some("Opera"),
        "vivaldi" => Some("Vivaldi"),
        "arc" => Some("Arc"),
        "zen" => Some("Zen"),
        "waterfox" => Some("Waterfox"),
        "librewolf" => Some("LibreWolf"),
        "floorp" => Some("Floorp"),
        "chromium" => Some("Chromium"),
        "thorium" => Some("Thorium"),
        "yandex" => Some("Yandex"),
        "whale" => Some("Whale"),
        "iexplore" => Some("Internet Explorer"),
        _ => None,
    };
    if let Some(name) = browser_name {
        return (name.into(), "chrome".into());
    }

    let stripped = exe_name
        .trim_end_matches(".exe")
        .trim_end_matches(".EXE")
        .to_string();
    let friendly = if stripped.is_empty() {
        "Application".into()
    } else {
        let mut chars = stripped.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => stripped,
        }
    };
    (friendly, "appWindow".into())
}

/// Enumerates visible top-level windows currently running on this Windows device,
/// excluding cloaked UWP shell hosts and OpenScreen's own process (`exclude_pid`).
/// Returns `true` when a visible, opaque top-level window with an empty title (e.g. Electron
/// apps like Discord/WhatsApp during the first ~100-400ms of startup before the window title
/// loads) should still be tracked for privacy redaction rather than skipped.
pub fn should_include_untitled_startup_window(
    process_name: &str,
    is_minimized: bool,
    is_toolwindow: bool,
    rect: WindowRect,
) -> bool {
    if is_minimized || is_toolwindow || rect.width < 200 || rect.height < 150 {
        return false;
    }
    let lower = process_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    !matches!(
        lower.as_str(),
        "explorer.exe"
            | "dwm.exe"
            | "shellexperiencehost.exe"
            | "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "textinputhost.exe"
            | "applicationframehost.exe"
            | "ctfmon.exe"
            | "nvcontainer.exe"
            | "systemsettings.exe"
            | "lockapp.exe"
            | "widgets.exe"
    )
}

/// Returns `true` when `app` is a Windows 10/11 Shell toast notification popup banner
/// (e.g. incoming WhatsApp, Discord, SMS, or OTP toast in the bottom-right corner) so OpenScreen's
/// Notification Auto-Shield can automatically hide it from the audience stream without touching
/// Start Menu or normal applications.
pub fn is_windows_notification_toast(app: &DetectedApp) -> bool {
    if app.is_minimized || !app.rect.is_valid() {
        return false;
    }
    let proc_lower = app.process_name.to_ascii_lowercase();
    if !proc_lower.contains("shellexperiencehost") {
        return false;
    }
    // Real Windows toast banners are compact popups (never full-screen overlays)
    if app.rect.width > 540 || app.rect.height > 360 {
        return false;
    }
    let title_lower = app.window_title.to_lowercase();
    if title_lower.contains("notification")
        || title_lower.contains("toast")
        || title_lower == "windows shell experience host"
    {
        return true;
    }
    // Non-English Windows toast banners from `ShellExperienceHost.exe` have compact toast
    // dimensions (~364x100..440x240) and non-empty localized titles (not Start/Action Center).
    !title_lower.trim().is_empty()
        && app.rect.width >= 200
        && app.rect.width <= 460
        && app.rect.height >= 60
        && app.rect.height <= 280
}

mod affinity;
mod enumerate;
mod taskbar;
mod wallpaper;

pub use affinity::{
    display_affinity_value, get_window_physical_rect, get_windows_above_hwnd,
    set_window_capture_bypass,
};
pub use enumerate::{enumerate_detected_apps, is_rect_occluded_by_popup_or_window};
pub use taskbar::{
    enumerate_taskbar_app_buttons, get_taskbar_clock_rect, get_taskbar_rect,
    is_openscreen_taskbar_button, taskbar_button_matches_rule, taskbar_button_matches_rule_strict,
    taskbar_button_matches_rule_with_apps, TaskbarAppButton,
};
pub use wallpaper::{load_desktop_wallpaper_bgra, load_desktop_wallpaper_rgba};

#[cfg(test)]
mod tests;
