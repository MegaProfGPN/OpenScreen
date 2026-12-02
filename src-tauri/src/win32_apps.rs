use crate::models::{DetectedApp, WindowRect};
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
    if lower.contains("whatsapp") {
        return ("WhatsApp".into(), "whatsapp".into());
    }
    if lower.contains("discord") {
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
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible,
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
}
