use crate::models::{DetectedApp, ProtectionRule, WindowRect};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("Failed to set window display affinity on HWND {0}")]
    DisplayAffinityFailed(isize),
    #[error("Platform operation only supported on Windows")]
    UnsupportedPlatform,
}

/// Normalizes an executable filename (e.g. `WhatsApp.exe` -> `WhatsApp`, `Code.exe` -> `VS Code`)
/// and picks a matching Tabler icon key.
pub fn classify_process(exe_name: &str, window_title: &str) -> (String, String) {
    let lower = exe_name.to_ascii_lowercase();
    let title_lower = window_title.to_ascii_lowercase();

    if title_lower.contains("youtube") {
        return ("YouTube".into(), "youtube".into());
    }
    if lower.contains("whatsapp") || title_lower.contains("whatsapp") {
        return ("WhatsApp".into(), "whatsapp".into());
    }
    if lower.contains("discord") || title_lower.contains("discord") {
        return ("Discord".into(), "discord".into());
    }
    if lower.contains("chrome")
        || lower.contains("msedge")
        || lower.contains("brave")
        || lower.contains("firefox")
    {
        let base = if lower.contains("chrome") {
            "Chrome"
        } else if lower.contains("msedge") {
            "Edge"
        } else if lower.contains("brave") {
            "Brave"
        } else {
            "Firefox"
        };
        return (base.into(), "chrome".into());
    }
    if lower.contains("code") || lower.contains("cursor") || lower.contains("windowsterminal") {
        return ("VS Code".into(), "code".into());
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

/// Maps boolean bypass state to Windows display affinity flag value
/// (`0x11` = `WDA_EXCLUDEFROMCAPTURE`, `0x00` = `WDA_NONE`).
pub const fn display_affinity_value(exclude_from_capture: bool) -> u32 {
    if exclude_from_capture {
        0x0000_0011 // WDA_EXCLUDEFROMCAPTURE
    } else {
        0x0000_0000 // WDA_NONE
    }
}

/// Applies `WDA_EXCLUDEFROMCAPTURE` (0x11) when `exclude_from_capture` is `true` so Zoom, OBS,
/// Discord, Google Meet, and Windows screen recorders cannot see the OpenScreen control flyout.
/// Sets `WDA_NONE` (0x00) when `false` so OpenScreen becomes visible to recording & screen share again.
#[cfg(windows)]
pub fn set_window_capture_bypass(
    hwnd_raw: isize,
    exclude_from_capture: bool,
) -> Result<(), Win32Error> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WINDOW_DISPLAY_AFFINITY,
    };

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let affinity = WINDOW_DISPLAY_AFFINITY(display_affinity_value(exclude_from_capture));

    // SAFETY: `hwnd` is a valid top-level window handle provided by Tauri on the Windows desktop.
    let res = unsafe { SetWindowDisplayAffinity(hwnd, affinity) };
    res.map_err(|_| Win32Error::DisplayAffinityFailed(hwnd_raw))
}

#[cfg(not(windows))]
pub fn set_window_capture_bypass(
    _hwnd_raw: isize,
    _exclude_from_capture: bool,
) -> Result<(), Win32Error> {
    Err(Win32Error::UnsupportedPlatform)
}

/// Returns physical desktop bounds of a specific HWND if it is currently visible and not minimized.
#[cfg(windows)]
pub fn get_window_physical_rect(hwnd_raw: isize) -> Option<WindowRect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsWindowVisible};

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
        {
            let _ = GetWindowRect(hwnd, &mut rect);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w > 0 && h > 0 {
            Some(WindowRect {
                x: rect.left,
                y: rect.top,
                width: w,
                height: h,
            })
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn get_window_physical_rect(_hwnd_raw: isize) -> Option<WindowRect> {
    None
}

/// Returns physical rectangles of all visible non-minimized top-level windows sitting ABOVE
/// `target_hwnd` in Z-order (excluding `exclude_pid`). Used to check whether `OpenScreen Safe Screen`
/// is actually visible on screen or buried behind another app (like Discord) so Hall-of-Mirrors
/// cleanup NEVER overwrites apps sitting in front of Safe Screen!
#[cfg(windows)]
pub fn get_windows_above_hwnd(target_hwnd_raw: isize, exclude_pid: u32) -> Vec<WindowRect> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetLayeredWindowAttributes, GetWindow, GetWindowLongPtrW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
        WS_EX_TRANSPARENT,
    };

    let mut rects = Vec::new();
    let mut cur = HWND(target_hwnd_raw as *mut core::ffi::c_void);
    if cur.is_invalid() {
        return rects;
    }

    unsafe {
        let mut hops = 0;
        while hops < 256 {
            hops += 1;
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
                break;
            };
            if prev.is_invalid() || prev == cur {
                break;
            }
            cur = prev;

            if !IsWindowVisible(cur).as_bool() || IsIconic(cur).as_bool() {
                continue;
            }

            // Never let click-through transparent overlays or toolwindows occlude real apps
            let ex_style = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
            if (ex_style & (WS_EX_TRANSPARENT.0 | WS_EX_TOOLWINDOW.0)) != 0 {
                continue;
            }
            if (ex_style & WS_EX_LAYERED.0) != 0 {
                let mut alpha: u8 = 255;
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                if GetLayeredWindowAttributes(cur, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                    && (flags.0 & LWA_ALPHA.0) != 0
                    && alpha < 240
                {
                    continue;
                }
            }

            let mut pid: u32 = 0;
            GetWindowThreadProcessId(cur, Some(&mut pid));
            if pid == 0 || pid == exclude_pid {
                continue;
            }

            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                cur,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                continue;
            }

            let mut r = RECT::default();
            if DwmGetWindowAttribute(
                cur,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut r as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
            .is_err()
            {
                let _ = GetWindowRect(cur, &mut r);
            }
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            if w >= 80 && h >= 60 {
                rects.push(WindowRect {
                    x: r.left,
                    y: r.top,
                    width: w,
                    height: h,
                });
            }
        }
    }

    rects
}

#[cfg(not(windows))]
pub fn get_windows_above_hwnd(_target_hwnd_raw: isize, _exclude_pid: u32) -> Vec<WindowRect> {
    Vec::new()
}

/// Returns the Windows primary taskbar (`Shell_TrayWnd`) rectangle in physical screen coordinates
/// so the audience Safe Screen view can cleanly exclude it when any `Hide` rule is active.
#[cfg(windows)]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsWindowVisible};

    unsafe {
        let hwnd = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w > 0 && h > 0 {
            Some(WindowRect {
                x: rect.left,
                y: rect.top,
                width: w,
                height: h,
            })
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    None
}

/// Returns the Windows taskbar clock rectangle (`TrayClockWClass` / rightmost `TrayNotifyWnd`
/// on Windows 10 & 11) in physical screen coordinates so Freeze Screen can keep ONLY the system
/// clock updating in real time while the rest of the screen and cursor stay frozen.
#[cfg(windows)]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible,
    };

    unsafe {
        let tray = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        if tray.is_invalid() || !IsWindowVisible(tray).as_bool() {
            return None;
        }
        let mut tray_r = RECT::default();
        GetWindowRect(tray, &mut tray_r).ok()?;
        let tray_w = tray_r.right - tray_r.left;
        let tray_h = tray_r.bottom - tray_r.top;
        if tray_w <= 0 || tray_h <= 0 {
            return None;
        }

        if let Ok(notify) = FindWindowExW(tray, None, w!("TrayNotifyWnd"), None) {
            if !notify.is_invalid() {
                if let Ok(clock) = FindWindowExW(notify, None, w!("TrayClockWClass"), None) {
                    if !clock.is_invalid() {
                        let mut cr = RECT::default();
                        if GetWindowRect(clock, &mut cr).is_ok() {
                            let cw = cr.right - cr.left;
                            let ch = cr.bottom - cr.top;
                            if cw >= 32 && ch >= 16 {
                                return Some(WindowRect {
                                    x: cr.left,
                                    y: cr.top,
                                    width: cw,
                                    height: ch,
                                });
                            }
                        }
                    }
                }

                // Windows 11 XAML taskbar fallback: rightmost clock + date + notification bell slice
                let mut nr = RECT::default();
                if GetWindowRect(notify, &mut nr).is_ok() {
                    let nw = nr.right - nr.left;
                    let nh = nr.bottom - nr.top;
                    if nw >= 40 && nh >= 16 {
                        let slice_w = nw.min(180);
                        return Some(WindowRect {
                            x: nr.right - slice_w,
                            y: nr.top,
                            width: slice_w,
                            height: nh,
                        });
                    }
                }
            }
        }

        // Universal fallback: rightmost 180px of horizontal taskbar
        if tray_w > tray_h {
            let slice_w = tray_w.min(180);
            Some(WindowRect {
                x: tray_r.right - slice_w,
                y: tray_r.top,
                width: slice_w,
                height: tray_h,
            })
        } else {
            let slice_h = tray_h.min(96);
            Some(WindowRect {
                x: tray_r.left,
                y: tray_r.bottom - slice_h,
                width: tray_w,
                height: slice_h,
            })
        }
    }
}

#[cfg(not(windows))]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    None
}

/// Loads the user's actual Windows desktop wallpaper image scaled to `(target_w, target_h)` RGBA
/// so `Hide` mode immediately reveals the real desktop background even when a hidden app was
/// already open before OpenScreen launched.
#[cfg(windows)]
pub fn load_desktop_wallpaper_rgba(target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    if target_w == 0 || target_h == 0 {
        return None;
    }

    let mut buf = vec![0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if !ok {
        return None;
    }

    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    let path = OsString::from_wide(&buf[..end]);
    let img = image::open(path).ok()?;
    let resized = img
        .resize_to_fill(target_w, target_h, image::imageops::FilterType::Triangle)
        .to_rgba8();
    Some(resized.into_raw())
}

#[cfg(not(windows))]
pub fn load_desktop_wallpaper_rgba(_target_w: u32, _target_h: u32) -> Option<Vec<u8>> {
    None
}

/// Enumerates visible top-level windows currently running on this Windows device,
/// excluding cloaked UWP shell hosts and OpenScreen's own process (`exclude_pid`).
#[cfg(windows)]
pub fn enumerate_detected_apps(exclude_pid: u32) -> Vec<DetectedApp> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetLayeredWindowAttributes, GetWindowLongPtrW, GetWindowRect,
        GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
        WS_EX_TRANSPARENT,
    };

    struct Collector {
        exclude_pid: u32,
        apps: Vec<DetectedApp>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let collector = &mut *(lparam.0 as *mut Collector);

        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }

        // Skip click-through transparent overlays & invisible layered windows so they never
        // falsely occlude real apps (e.g. Discord/WhatsApp) during Safe Screen Z-order checks.
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
            return BOOL(1);
        }
        if (ex_style & WS_EX_LAYERED.0) != 0 {
            let mut alpha: u8 = 255;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                && (flags.0 & LWA_ALPHA.0) != 0
                && alpha < 240
            {
                return BOOL(1);
            }
        }

        // Skip cloaked UWP/background windows
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return BOOL(1);
        }

        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return BOOL(1);
        }

        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == collector.exclude_pid {
            return BOOL(1);
        }

        let mut title_buf = vec![0u16; (title_len + 1) as usize];
        let written = GetWindowTextW(hwnd, &mut title_buf);
        let window_title = OsString::from_wide(&title_buf[..written as usize])
            .to_string_lossy()
            .trim()
            .to_string();

        if window_title.is_empty() || window_title == "Program Manager" {
            return BOOL(1);
        }

        // Resolve executable name
        let mut process_name = String::from("unknown.exe");
        if let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut path_buf = vec![0u16; 1024];
            let mut size = path_buf.len() as u32;
            if QueryFullProcessImageNameW(
                proc_handle,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok()
            {
                let full_path = OsString::from_wide(&path_buf[..size as usize])
                    .to_string_lossy()
                    .to_string();
                if let Some(file_name) = std::path::Path::new(&full_path).file_name() {
                    process_name = file_name.to_string_lossy().to_string();
                }
            }
            let _ = windows::Win32::Foundation::CloseHandle(proc_handle);
        }

        // Skip generic toolwindows (tray popups, overlays, helper bars) unless they are Windows Shell toasts
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0
            && !process_name
                .to_ascii_lowercase()
                .contains("shellexperiencehost")
        {
            return BOOL(1);
        }

        // Prefer DWM extended frame bounds for crisp drop-shadow-free redaction boxes
        let mut rect = RECT::default();
        let dwm_ok = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok();

        if !dwm_ok {
            let _ = GetWindowRect(hwnd, &mut rect);
        }

        let win_rect = WindowRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        };

        let is_minimized = IsIconic(hwnd).as_bool();
        if !is_minimized && (win_rect.width < 80 || win_rect.height < 60) {
            return BOOL(1);
        }

        let (display_name, icon_key) = classify_process(&process_name, &window_title);

        collector.apps.push(DetectedApp {
            hwnd: hwnd.0 as isize,
            pid,
            process_name,
            display_name,
            window_title,
            rect: win_rect,
            is_minimized,
            icon_key,
        });

        BOOL(1)
    }

    let mut collector = Collector {
        exclude_pid,
        apps: Vec::new(),
    };

    // SAFETY: `collector` lives for the entire synchronous duration of `EnumWindows`.
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut collector as *mut Collector) as isize),
        );
    }

    collector.apps
}

#[cfg(not(windows))]
pub fn enumerate_detected_apps(_exclude_pid: u32) -> Vec<DetectedApp> {
    Vec::new()
}

#[derive(Debug, Clone)]
pub struct TaskbarAppButton {
    pub name: String,
    pub automation_id: String,
    pub rect: WindowRect,
    /// `true` for actual app icons (eligible for `Hide`), `false` for structural centered-taskbar
    /// buttons (`Start`, `Search`, `Task View`) that travel with the cluster during re-centering.
    pub is_app: bool,
}

/// Returns `true` when `button` on the Windows taskbar belongs to an app actively protected
/// under ANY mode (`Blur`, `Cover`, or `Hide`). Structural buttons (`Start`, `Search`, `Task View`)
/// and disabled rules never match.
pub fn taskbar_button_matches_rule(button: &TaskbarAppButton, rule: &ProtectionRule) -> bool {
    if !button.is_app || !rule.enabled {
        return false;
    }

    let name_lower = button.name.to_ascii_lowercase();
    let id_lower = button.automation_id.to_ascii_lowercase();
    if name_lower.is_empty() && id_lower.is_empty() {
        return false;
    }

    let mut keywords: Vec<String> = Vec::new();
    if let Some(ref p) = rule.match_process {
        let stem = p
            .trim()
            .to_ascii_lowercase()
            .trim_end_matches(".exe")
            .trim_end_matches(".root")
            .to_string();
        if stem.len() >= 2 {
            match stem.as_str() {
                "code" => keywords.push("visual studio code".into()),
                "msedge" => keywords.push("microsoft edge".into()),
                "chrome" => keywords.push("google chrome".into()),
                "explorer" => keywords.push("file explorer".into()),
                "firefox" => keywords.push("mozilla firefox".into()),
                _ => {}
            }
            keywords.push(stem);
        }
    }
    if let Some(ref t) = rule.match_title_contains {
        let kw = t.trim().to_ascii_lowercase();
        if kw.len() >= 2 {
            keywords.push(kw);
        }
    }
    let display_kw = rule.name.trim().to_ascii_lowercase();
    if display_kw.len() >= 2 {
        keywords.push(display_kw);
    }

    keywords
        .iter()
        .any(|kw| name_lower.contains(kw.as_str()) || id_lower.contains(kw.as_str()))
}

/// Returns `true` when `button` on the taskbar belongs to OpenScreen itself
/// (used when `Hide OpenScreen` is ON so OpenScreen leaves no trace on the audience taskbar).
pub fn is_openscreen_taskbar_button(button: &TaskbarAppButton) -> bool {
    if !button.is_app {
        return false;
    }
    let name_lower = button.name.to_ascii_lowercase();
    let id_lower = button.automation_id.to_ascii_lowercase();
    name_lower.contains("openscreen") || id_lower.contains("openscreen")
}

/// Queries the Windows 10/11 taskbar (`Shell_TrayWnd`) via UI Automation (`IUIAutomation`) to
/// obtain the exact physical screen bounding rectangle of each running/pinned app icon button.
/// Used to erase ONLY the taskbar button(s) of apps set to `Hide` on the audience Safe Screen,
/// leaving all other taskbar buttons, Start, Search, Tray, and Clock untouched.
#[cfg(windows)]
pub fn enumerate_taskbar_app_buttons() -> Vec<TaskbarAppButton> {
    use windows::core::{w, VARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_ControlTypePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    let Some(tb_rect) = get_taskbar_rect() else {
        return Vec::new();
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let Ok(uia) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let Ok(tray_hwnd) = FindWindowW(w!("Shell_TrayWnd"), None) else {
            return Vec::new();
        };
        if tray_hwnd.is_invalid() {
            return Vec::new();
        }
        let Ok(tray_elem) = uia.ElementFromHandle(tray_hwnd) else {
            return Vec::new();
        };
        let Ok(cond) = uia.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        ) else {
            return Vec::new();
        };
        let Ok(elements) = tray_elem.FindAll(TreeScope_Descendants, &cond) else {
            return Vec::new();
        };
        let count = elements.Length().unwrap_or(0);
        let mut buttons = Vec::new();

        for i in 0..count {
            let Ok(elem) = elements.GetElement(i) else {
                continue;
            };
            let Ok(rc) = elem.CurrentBoundingRectangle() else {
                continue;
            };
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w <= 12 || h <= 12 || w > 340 {
                continue;
            }
            // Must sit inside the taskbar strip
            let cx = rc.left + w / 2;
            let cy = rc.top + h / 2;
            if cx < tb_rect.x
                || cx > tb_rect.x + tb_rect.width
                || cy < tb_rect.y
                || cy > tb_rect.y + tb_rect.height
            {
                continue;
            }

            let name = elem
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let auto_id = elem
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let class_name = elem
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();

            let auto_lower = auto_id.to_ascii_lowercase();
            let name_lower = name.trim().to_ascii_lowercase();

            // Skip far-left Widgets and far-right system tray / clock controls
            if name_lower.is_empty()
                || name_lower.contains("widgets")
                || name_lower.contains("weather")
                || name_lower.contains("show hidden icons")
                || name_lower.contains("notification")
                || name_lower.contains("show desktop")
                || name_lower.contains("system clock")
                || name_lower.contains("input indicator")
                || auto_lower.contains("widgets")
                || auto_lower.contains("systemtray")
            {
                continue;
            }

            let is_structural_cluster_btn = matches!(
                name_lower.as_str(),
                "start" | "search" | "type here to search" | "task view" | "copilot"
            ) || auto_lower == "startbutton"
                || auto_lower == "searchbutton"
                || auto_lower == "taskviewbutton";

            let is_win11_app_btn =
                auto_lower.starts_with("appid:") || class_name.contains("TaskListButton");

            let is_app = !is_structural_cluster_btn && (is_win11_app_btn || !name_lower.is_empty());

            buttons.push(TaskbarAppButton {
                name,
                automation_id: auto_id,
                rect: WindowRect {
                    x: rc.left,
                    y: rc.top,
                    width: w,
                    height: h,
                },
                is_app,
            });
        }

        // Sort left-to-right and deduplicate nested/overlapping UIA child buttons
        buttons.sort_by_key(|b| (b.rect.x, -b.rect.width));
        let mut deduped: Vec<TaskbarAppButton> = Vec::with_capacity(buttons.len());
        for btn in buttons {
            if let Some(prev) = deduped.last_mut() {
                let overlap = (prev.rect.x + prev.rect.width).min(btn.rect.x + btn.rect.width)
                    - prev.rect.x.max(btn.rect.x);
                let min_w = prev.rect.width.min(btn.rect.width).max(1);
                if overlap * 2 > min_w {
                    if btn.is_app && !prev.is_app {
                        *prev = btn;
                    }
                    continue;
                }
            }
            deduped.push(btn);
        }

        deduped
    }
}

#[cfg(not(windows))]
pub fn enumerate_taskbar_app_buttons() -> Vec<TaskbarAppButton> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // Active Blur/Cover rules ALSO hide their app's taskbar icon on the audience screen
        assert!(taskbar_button_matches_rule(&chrome_btn, &chrome_blur));
        let mut disabled_chrome = chrome_blur;
        disabled_chrome.enabled = false;
        assert!(!taskbar_button_matches_rule(&chrome_btn, &disabled_chrome));
    }
}
