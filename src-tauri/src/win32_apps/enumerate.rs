use super::{
    classify_process, is_zoom_process, should_include_untitled_startup_window,
    should_include_zoom_window,
};
use crate::models::{DetectedApp, WindowRect};

#[cfg(windows)]
pub(super) fn resolve_process_exe_name(pid: u32) -> Option<String> {
    use std::collections::HashMap;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::core::PWSTR;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    type PidCacheMap = HashMap<(u32, u64), (String, Instant)>;
    static PID_CACHE: OnceLock<Mutex<PidCacheMap>> = OnceLock::new();
    let cache = PID_CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    unsafe {
        let proc_handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let creation_key = if GetProcessTimes(
            proc_handle,
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
        .is_ok()
        {
            ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64)
        } else {
            0
        };

        if creation_key != 0 {
            let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((name, ts)) = guard.get(&(pid, creation_key)) {
                if ts.elapsed() < Duration::from_secs(15) {
                    let hit = name.clone();
                    let _ = windows::Win32::Foundation::CloseHandle(proc_handle);
                    return Some(hit);
                }
            }
        }

        let mut path_buf = [0u16; 512];
        let mut size = path_buf.len() as u32;
        let resolved = if QueryFullProcessImageNameW(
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
            std::path::Path::new(&full_path)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
        } else {
            None
        };
        let _ = windows::Win32::Foundation::CloseHandle(proc_handle);

        if let (Some(ref name), true) = (&resolved, creation_key != 0) {
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() > 256 {
                let now = Instant::now();
                guard.retain(|_, (_, ts)| now.duration_since(*ts) < Duration::from_secs(15));
            }
            guard.insert((pid, creation_key), (name.clone(), Instant::now()));
        }
        resolved
    }
}

/// For Microsoft Store / UWP windows hosted inside `ApplicationFrameHost.exe`, inspects child
/// windows (`Windows.UI.Core.CoreWindow`) to extract the real underlying application PID so
/// EVERY Store app (WhatsApp, Spotify Store, Instagram, Mail, Photos, Notion, etc.) gets its
/// true unique process identity without hardcoding app names!
#[cfg(windows)]
fn resolve_uwp_child_pid(
    host_hwnd: windows::Win32::Foundation::HWND,
    host_pid: u32,
) -> Option<u32> {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};

    struct ChildProbe {
        host_pid: u32,
        child_pid: u32,
    }

    unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let probe = &mut *(lparam.0 as *mut ChildProbe);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && pid != probe.host_pid {
            probe.child_pid = pid;
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut probe = ChildProbe {
        host_pid,
        child_pid: 0,
    };
    unsafe {
        let _ = EnumChildWindows(
            host_hwnd,
            Some(child_proc),
            LPARAM((&mut probe as *mut ChildProbe) as isize),
        );
    }
    (probe.child_pid != 0).then_some(probe.child_pid)
}

#[cfg(windows)]
pub fn enumerate_detected_apps(exclude_pid: u32) -> Vec<DetectedApp> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetLayeredWindowAttributes, GetWindow, GetWindowLongPtrW,
        GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, GWL_EXSTYLE, GW_OWNER, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
        LWA_COLORKEY, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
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

        // Skip click-through transparent overlays so they never falsely occlude real apps.
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
            return BOOL(1);
        }

        // Perform all cheap in-process Win32 checks BEFORE calling `DwmGetWindowAttribute`
        // (which is a synchronous cross-process RPC to `dwm.exe` — filtering early cuts DWM
        // RPC traffic by ~95%!).
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == collector.exclude_pid {
            return BOOL(1);
        }

        let is_minimized = IsIconic(hwnd).as_bool();
        let mut raw_rect = RECT::default();
        if !is_minimized {
            if GetWindowRect(hwnd, &mut raw_rect).is_err() {
                return BOOL(1);
            }
            let rw = raw_rect.right - raw_rect.left;
            let rh = raw_rect.bottom - raw_rect.top;
            // Even compact Zoom toolbars are >= 120x28; skip hundreds of tiny 0x0/helper windows!
            if rw < 80 || rh < 28 {
                return BOOL(1);
            }
        } else {
            let _ = GetWindowRect(hwnd, &mut raw_rect);
        }

        let title_len = GetWindowTextLengthW(hwnd);
        let is_toolwindow = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
        let has_owner = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());

        // Minimized untitled windows are never meaningful visible overlays
        if title_len <= 0 && is_minimized {
            return BOOL(1);
        }

        // Resolve executable name before untitled/toolwindow fast-reject so Zoom's compact
        // untitled floating share toolbar (~460x38px) and collapsed video strip (~220x44px)
        // reach `should_include_zoom_window` instead of being discarded early.
        let mut effective_pid = pid;
        let mut process_name =
            resolve_process_exe_name(pid).unwrap_or_else(|| String::from("unknown.exe"));
        if process_name.eq_ignore_ascii_case("applicationframehost.exe") {
            if let Some(child_pid) = resolve_uwp_child_pid(hwnd, pid) {
                if let Some(child_exe) = resolve_process_exe_name(child_pid) {
                    effective_pid = child_pid;
                    process_name = child_exe;
                }
            }
        }

        let zoom_proc = is_zoom_process(&process_name);

        // Fast-reject non-Zoom untitled tiny/tool windows before touching DWM RPCs
        if !zoom_proc
            && title_len <= 0
            && (is_toolwindow
                || (raw_rect.right - raw_rect.left) < 200
                || (raw_rect.bottom - raw_rect.top) < 150)
        {
            return BOOL(1);
        }

        let mut window_title = if title_len > 0 {
            let mut title_buf = vec![0u16; (title_len + 1) as usize];
            let written = GetWindowTextW(hwnd, &mut title_buf);
            OsString::from_wide(&title_buf[..written as usize])
                .to_string_lossy()
                .trim()
                .to_string()
        } else {
            String::new()
        };

        if window_title == "Program Manager" {
            return BOOL(1);
        }

        let mut is_semi_transparent = false;
        if (ex_style & WS_EX_LAYERED.0) != 0 {
            let mut alpha: u8 = 255;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            // Fail closed on UpdateLayeredWindow (Err) and LWA_COLORKEY, and only skip truly
            // invisible layered windows (`alpha <= 16`) so semi-transparent/custom-alpha protected
            // windows never let unprotected backgrounds punch holes through redaction.
            if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok() {
                if (flags.0 & LWA_ALPHA.0) != 0 {
                    if alpha <= 16 {
                        return BOOL(1);
                    }
                    if alpha < 240 {
                        is_semi_transparent = true;
                    }
                }
                if (flags.0 & LWA_COLORKEY.0) != 0 {
                    is_semi_transparent = true;
                }
            } else {
                is_semi_transparent = true;
            }
        }

        let proc_lower = process_name.to_ascii_lowercase();
        let title_lower = window_title.to_ascii_lowercase();

        if is_toolwindow
            && !has_owner
            && !zoom_proc
            && !proc_lower.contains("shellexperiencehost")
            && !title_lower.contains("discord")
            && !title_lower.contains("whatsapp")
        {
            return BOOL(1);
        }

        // Only now query DWM (`DWMWA_CLOAKED` + `DWMWA_EXTENDED_FRAME_BOUNDS`) for real candidate apps!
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

        let mut rect = raw_rect;
        if !is_minimized {
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            );
        }

        let win_rect = WindowRect {
            x: rect.left,
            y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        };

        if zoom_proc {
            let mut cls_buf = [0u16; 128];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf);
            let class_name = if cls_len > 0 {
                OsString::from_wide(&cls_buf[..cls_len as usize])
                    .to_string_lossy()
                    .to_string()
            } else {
                String::new()
            };
            if !should_include_zoom_window(&class_name, &window_title, is_minimized, win_rect) {
                return BOOL(1);
            }
        } else {
            if !is_minimized && (win_rect.width < 80 || win_rect.height < 60) {
                return BOOL(1);
            }
            // Filter tiny owned toolwindows (tooltips / floating micro-pills) while keeping pop-out calls
            if is_toolwindow
                && has_owner
                && !proc_lower.contains("shellexperiencehost")
                && (is_minimized || win_rect.width < 140 || win_rect.height < 90)
            {
                return BOOL(1);
            }

            if window_title.is_empty()
                && !should_include_untitled_startup_window(
                    &process_name,
                    is_minimized,
                    is_toolwindow,
                    win_rect,
                )
            {
                return BOOL(1);
            }
        }

        let (display_name, icon_key) = classify_process(&process_name, &window_title);
        if window_title.is_empty() {
            window_title = display_name.clone();
        }

        collector.apps.push(DetectedApp {
            hwnd: hwnd.0 as isize,
            pid: effective_pid,
            process_name,
            display_name,
            window_title,
            rect: win_rect,
            is_minimized,
            icon_key,
            is_semi_transparent,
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

/// Checks whether ANY visible non-cloaked window above the taskbar — including OpenScreen's own
/// windows, unowned `WS_EX_TOOLWINDOW` popups (toast notifications from Slack/Signal/Telegram),
/// and `WS_EX_TRANSPARENT` overlays — intersects `rect`. Used to guard frozen live-clock patching
/// against leaking unredacted pixels into the frozen audience stream.
#[cfg(windows)]
pub fn is_rect_occluded_by_popup_or_window(rect: WindowRect) -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{SetLastError, BOOL, HWND, LPARAM, RECT, WIN32_ERROR};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowW, GetClassNameW, GetLayeredWindowAttributes, GetWindow,
        GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_HWNDPREV,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, WS_EX_LAYERED,
    };

    if !rect.is_valid() {
        return false;
    }

    let x1 = rect.x.saturating_add(rect.width);
    let y1 = rect.y.saturating_add(rect.height);

    unsafe fn window_occludes(hwnd: HWND, rx0: i32, ry0: i32, rx1: i32, ry1: i32) -> bool {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut cloaked: u32 = 0;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return false;
        }

        let mut class_buf = [0u16; 64];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                class_name.as_str(),
                "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Progman"
                    | "WorkerW"
                    | "EdgeUiInputTopWndClass"
                    | "EdgeUiInputWndClass"
            ) {
                return false;
            }
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_LAYERED.0) != 0 {
            let mut alpha: u8 = 255;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                && (flags.0 & LWA_ALPHA.0) != 0
                && alpha <= 16
            {
                return false;
            }
        }

        let mut r = RECT::default();
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        );
        if hr.is_err() && GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
        let rw = r.right.saturating_sub(r.left);
        let rh = r.bottom.saturating_sub(r.top);
        if rw <= 0 || rh <= 0 {
            return false;
        }
        r.left < rx1 && r.right > rx0 && r.top < ry1 && r.bottom > ry0
    }

    // Preferred path: walk Z-order strictly above `Shell_TrayWnd` so windows buried behind the
    // taskbar never cause false-positive occlusion. Clear thread-local `GetLastError` before
    // each `GetWindow` call because Win32 `GetWindow` does not reset it when returning NULL at
    // the top of Z-order; real errors (e.g. ERROR_INVALID_WINDOW_HANDLE) still fail closed.
    unsafe {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !tray.is_invalid() {
                SetLastError(WIN32_ERROR(0));
                let mut cur_res = GetWindow(tray, GW_HWNDPREV);
                let mut guard = 0usize;
                loop {
                    let hwnd = match cur_res {
                        Ok(h) => h,
                        Err(err) => {
                            return err.code().0 != 0;
                        }
                    };
                    if guard >= 512 {
                        return true;
                    }
                    guard += 1;
                    if window_occludes(hwnd, rect.x, rect.y, x1, y1) {
                        return true;
                    }
                    SetLastError(WIN32_ERROR(0));
                    cur_res = GetWindow(hwnd, GW_HWNDPREV);
                }
            }
        }
    }

    // Fallback when `Shell_TrayWnd` cannot be resolved: check all visible non-shell windows.
    struct Probe {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        occluded: bool,
    }
    unsafe extern "system" fn probe_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let probe = &mut *(lparam.0 as *mut Probe);
        if window_occludes(hwnd, probe.x0, probe.y0, probe.x1, probe.y1) {
            probe.occluded = true;
            return BOOL(0);
        }
        BOOL(1)
    }

    let mut probe = Probe {
        x0: rect.x,
        y0: rect.y,
        x1,
        y1,
        occluded: false,
    };
    unsafe {
        let _ = EnumWindows(
            Some(probe_proc),
            LPARAM((&mut probe as *mut Probe) as isize),
        );
    }
    probe.occluded
}

#[cfg(not(windows))]
pub fn is_rect_occluded_by_popup_or_window(_rect: WindowRect) -> bool {
    false
}
