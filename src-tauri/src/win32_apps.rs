use crate::models::{DetectedApp, ProtectionRule, RedactionMode, WindowRect};
use thiserror::Error;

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
    if is_zoom_process(&lower)
        || title_lower.contains("zoom workplace")
        || title_lower.contains("zoom meeting")
    {
        return ("Zoom".into(), "zoom".into());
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

            // Never let click-through transparent overlays occlude real apps.
            // Keep Zoom floating toolbars/panels in occlusion check so Hall-of-Mirrors cleanup
            // never erases Zoom's own toolbar when Zoom protection is OFF.
            let ex_style = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TRANSPARENT.0) != 0 {
                continue;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(cur, Some(&mut pid));
            if pid == 0 || pid == exclude_pid {
                continue;
            }
            let is_zoom_win = (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0)) != 0
                && resolve_process_exe_name(pid).is_some_and(|exe| is_zoom_process(&exe));
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && !is_zoom_win {
                continue;
            }
            if (ex_style & WS_EX_LAYERED.0) != 0 {
                let mut alpha: u8 = 255;
                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                let min_alpha = if is_zoom_win { 80 } else { 240 };
                if GetLayeredWindowAttributes(cur, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                    && (flags.0 & LWA_ALPHA.0) != 0
                    && alpha < min_alpha
                {
                    continue;
                }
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
            let min_h = if is_zoom_win { 28 } else { 60 };
            if w >= 80 && h >= min_h {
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
/// Cached for 500ms to avoid redundant Win32 shell queries at 120 FPS.
#[cfg(windows)]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsWindowVisible};

    static CACHE: OnceLock<Mutex<(Option<Instant>, Option<WindowRect>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((None, None)));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ts) = guard.0 {
            if ts.elapsed() < Duration::from_millis(500) {
                return guard.1;
            }
        }
    }

    let fresh = unsafe {
        FindWindowW(w!("Shell_TrayWnd"), None)
            .ok()
            .filter(|h| !h.is_invalid() && IsWindowVisible(*h).as_bool())
            .and_then(|hwnd| {
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &mut rect).ok()?;
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                (w > 0 && h > 0).then_some(WindowRect {
                    x: rect.left,
                    y: rect.top,
                    width: w,
                    height: h,
                })
            })
    };

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = (Some(Instant::now()), fresh);
    fresh
}

#[cfg(not(windows))]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    None
}

/// Returns the Windows taskbar clock rectangle (`TrayClockWClass` / rightmost `TrayNotifyWnd`
/// on Windows 10 & 11) in physical screen coordinates so Freeze Screen can keep ONLY the system
/// clock updating in real time while the rest of the screen and cursor stay frozen.
/// Cached for 500ms to avoid redundant Win32 shell queries at 120 FPS.
#[cfg(windows)]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible,
    };

    static CACHE: OnceLock<Mutex<(Option<Instant>, Option<WindowRect>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((None, None)));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ts) = guard.0 {
            if ts.elapsed() < Duration::from_millis(500) {
                return guard.1;
            }
        }
    }

    let fresh = unsafe {
        (|| {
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
        })()
    };

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = (Some(Instant::now()), fresh);
    fresh
}

#[cfg(not(windows))]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    None
}

/// Finds the desktop host window (`Progman` or `WorkerW`) that owns `SHELLDLL_DefView`
/// (the real Windows desktop surface containing both wallpaper and all desktop icons).
#[cfg(windows)]
fn find_desktop_icon_host() -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::w;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW, FindWindowW};

    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if !progman.is_invalid()
                && FindWindowExW(progman, None, w!("SHELLDLL_DefView"), None)
                    .is_ok_and(|h| !h.is_invalid())
            {
                return Some(progman);
            }
        }

        struct Search {
            found: HWND,
        }
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = &mut *(lparam.0 as *mut Search);
            if FindWindowExW(hwnd, None, w!("SHELLDLL_DefView"), None)
                .is_ok_and(|h| !h.is_invalid())
            {
                state.found = hwnd;
                return BOOL(0);
            }
            BOOL(1)
        }

        let mut search = Search {
            found: HWND::default(),
        };
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM((&mut search as *mut Search) as isize),
        );
        (!search.found.is_invalid()).then_some(search.found)
    }
}

/// Captures the real Windows desktop layer (`Progman` / `WorkerW` + `SHELLDLL_DefView`) via
/// `PrintWindow(..., PW_RENDERFULLCONTENT)` so `Hide` mode immediately reveals BOTH the user's
/// wallpaper AND all real desktop icons even when a fullscreen app was already covering the screen!
#[cfg(windows)]
fn capture_real_desktop_with_icons_rgba(target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetDeviceCaps, ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DESKTOPHORZRES, DESKTOPVERTRES, DIB_RGB_COLORS,
        HALFTONE, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let host = find_desktop_icon_host()?;

    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(host, &mut wr).is_err() {
            return None;
        }
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 0 || raw_h <= 0 {
            return None;
        }

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }

        let phys_w = GetDeviceCaps(screen_dc, DESKTOPHORZRES).max(0);
        let phys_h = GetDeviceCaps(screen_dc, DESKTOPVERTRES).max(0);
        let src_x = (-wr.left).clamp(0, raw_w - 1);
        let src_y = (-wr.top).clamp(0, raw_h - 1);
        let crop_w = if phys_w > 0 {
            phys_w.min(raw_w - src_x)
        } else {
            raw_w - src_x
        }
        .max(1);
        let crop_h = if phys_h > 0 {
            phys_h.min(raw_h - src_y)
        } else {
            raw_h - src_y
        }
        .max(1);

        let src_dc = CreateCompatibleDC(screen_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, raw_w, raw_h);
        let old_src = SelectObject(src_dc, src_bmp);

        let ok = PrintWindow(host, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(host, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut result = None;
        if ok {
            let tw = target_w as i32;
            let th = target_h as i32;
            let scaled_dc = CreateCompatibleDC(screen_dc);
            let scaled_bmp = CreateCompatibleBitmap(screen_dc, tw, th);
            let old_scaled = SelectObject(scaled_dc, scaled_bmp);

            let _ = SetStretchBltMode(scaled_dc, HALFTONE);
            let _ = SetBrushOrgEx(scaled_dc, 0, 0, None);
            let blt = StretchBlt(
                scaled_dc, 0, 0, tw, th, src_dc, src_x, src_y, crop_w, crop_h, SRCCOPY,
            )
            .as_bool();

            if blt {
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: tw,
                        biHeight: -th,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut buf = vec![0u8; (tw * th * 4) as usize];
                let lines = GetDIBits(
                    scaled_dc,
                    scaled_bmp,
                    0,
                    target_h,
                    Some(buf.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                let has_content = lines > 0
                    && buf
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .step_by(16)
                        .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4);
                if has_content {
                    for px in buf.as_chunks_mut::<4>().0 {
                        px.swap(0, 2);
                        px[3] = 255;
                    }
                    result = Some(buf);
                }
            }

            SelectObject(scaled_dc, old_scaled);
            let _ = DeleteObject(scaled_bmp);
            let _ = DeleteDC(scaled_dc);
        }

        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(None, screen_dc);
        result
    }
}

/// Loads the user's real Windows desktop (wallpaper + all desktop icons via `PrintWindow` on
/// `Progman`/`WorkerW`, falling back to `SPI_GETDESKWALLPAPER`) scaled to `(target_w, target_h)`
/// RGBA so `Hide` mode hides ONLY opened user applications and NEVER empties desktop icons!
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

    if let Some(desktop_with_icons) = capture_real_desktop_with_icons_rgba(target_w, target_h) {
        return Some(desktop_with_icons);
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

/// Loads the user's real Windows desktop (wallpaper + desktop icons) in native BGRA order
/// for the zero-swizzle 120 FPS D3D11/DXGI pipeline.
pub fn load_desktop_wallpaper_bgra(target_w: u32, target_h: u32) -> Option<Vec<u8>> {
    let mut buf = load_desktop_wallpaper_rgba(target_w, target_h)?;
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    Some(buf)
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
    if lower.is_empty() || lower == "unknown.exe" {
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
    let title_lower = app.window_title.to_ascii_lowercase();
    title_lower.contains("notification")
        || title_lower.contains("toast")
        || title_lower == "windows shell experience host"
}

#[cfg(windows)]
fn resolve_process_exe_name(pid: u32) -> Option<String> {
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
        WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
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

        if (ex_style & WS_EX_LAYERED.0) != 0 {
            let mut alpha: u8 = 255;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            let min_alpha = if zoom_proc { 80 } else { 240 };
            if GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)).is_ok()
                && (flags.0 & LWA_ALPHA.0) != 0
                && alpha < min_alpha
            {
                return BOOL(1);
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

/// Normalizes a taskbar label or process/rule keyword by lowercasing and turning punctuation
/// separators (`-`, `_`, `.`, `/`, `:`) into single spaces (e.g. `"Bitter-ai"` -> `"bitter ai"`).
fn normalize_taskbar_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Strips all non-alphanumeric separators so `"bitter-ai"`, `"Bitter AI"`, and `"BitterAI"`
/// all normalize to `"bitterai"`.
fn normalize_taskbar_compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn taskbar_haystack_matches_keyword(
    name_lower: &str,
    id_lower: &str,
    name_spaces: &str,
    id_spaces: &str,
    name_compact: &str,
    id_compact: &str,
    keyword: &str,
) -> bool {
    let kw = keyword.trim().to_ascii_lowercase();
    if kw.len() < 2 {
        return false;
    }
    if name_lower.contains(kw.as_str()) || id_lower.contains(kw.as_str()) {
        return true;
    }
    let kw_spaces = normalize_taskbar_spaces(&kw);
    if kw_spaces.len() >= 3
        && (name_spaces.contains(kw_spaces.as_str()) || id_spaces.contains(kw_spaces.as_str()))
    {
        return true;
    }
    let kw_compact = normalize_taskbar_compact(&kw);
    kw_compact.len() >= 4
        && (name_compact.contains(kw_compact.as_str()) || id_compact.contains(kw_compact.as_str()))
}

/// Returns `true` ONLY when `button` on the Windows taskbar belongs to an app actively protected
/// under **`Hide`** mode. Apps in `Blur` or `Cover` mode keep their taskbar icon visible so only
/// `Hide` removes the app icon from the taskbar. Structural buttons (`Start`, `Search`, `Task View`)
/// and disabled rules never match.
pub fn taskbar_button_matches_rule(button: &TaskbarAppButton, rule: &ProtectionRule) -> bool {
    taskbar_button_matches_rule_with_apps(button, rule, &[])
}

/// Extended taskbar matcher that also incorporates live `detected_apps` window titles for
/// `RuleCategory::App` rules whose executable name differs from their taskbar button label
/// (e.g. `bitter-ai.exe` -> `"Bitter AI"`, `KOS-PostInstall.exe` -> `"KernelOS Toolbox"`).
pub fn taskbar_button_matches_rule_with_apps(
    button: &TaskbarAppButton,
    rule: &ProtectionRule,
    detected_apps: &[DetectedApp],
) -> bool {
    if !button.is_app || !rule.enabled || rule.mode != RedactionMode::Hide {
        return false;
    }

    let name_lower = button.name.to_ascii_lowercase();
    let id_lower = button.automation_id.to_ascii_lowercase();
    if name_lower.is_empty() && id_lower.is_empty() {
        return false;
    }
    let name_spaces = normalize_taskbar_spaces(&button.name);
    let id_spaces = normalize_taskbar_spaces(&button.automation_id);
    let name_compact = normalize_taskbar_compact(&button.name);
    let id_compact = normalize_taskbar_compact(&button.automation_id);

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
                "devenv" => keywords.push("visual studio".into()),
                "msedge" => keywords.push("microsoft edge".into()),
                "chrome" => keywords.push("google chrome".into()),
                "explorer" => keywords.push("file explorer".into()),
                "firefox" => keywords.push("mozilla firefox".into()),
                "winword" => keywords.push("word".into()),
                "powerpnt" => keywords.push("powerpoint".into()),
                "excel" => keywords.push("excel".into()),
                "obs64" | "obs32" => keywords.push("obs studio".into()),
                "acrobat" | "acrord32" => keywords.push("adobe acrobat".into()),
                "soffice" => keywords.push("libreoffice".into()),
                "windowsterminal" => keywords.push("terminal".into()),
                "ms-teams" | "teams" => keywords.push("microsoft teams".into()),
                "zoom" | "cpthost" => {
                    keywords.push("zoom workplace".into());
                    keywords.push("zoom".into());
                }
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
    let short_kw = rule.short_name.trim().to_ascii_lowercase();
    if short_kw.len() >= 2 {
        keywords.push(short_kw);
    }

    // For App rules, also match against live running/minimized window titles of apps owned by
    // this rule (catches apps whose exe name differs from their taskbar label, e.g.
    // `bitter-ai.exe` -> `"Bitter AI"` or `KOS-PostInstall.exe` -> `"KernelOS Toolbox"`).
    if rule.category == crate::models::RuleCategory::App {
        for app in detected_apps {
            if !rule.matches_app_identity(app) {
                continue;
            }
            let title = app.window_title.trim();
            if title.len() >= 3 {
                keywords.push(title.to_ascii_lowercase());
                // Also extract trailing app-name segment from `"Document - App Name"` titles
                for sep in [" - ", " — ", " – ", " | "] {
                    if let Some((_, tail)) = title.rsplit_once(sep) {
                        let tail = tail.trim();
                        if tail.len() >= 3 {
                            keywords.push(tail.to_ascii_lowercase());
                        }
                    }
                }
            }
            let disp = app.display_name.trim();
            if disp.len() >= 3 {
                keywords.push(disp.to_ascii_lowercase());
            }
        }
    }

    keywords.iter().any(|kw| {
        taskbar_haystack_matches_keyword(
            &name_lower,
            &id_lower,
            &name_spaces,
            &id_spaces,
            &name_compact,
            &id_compact,
            kw,
        )
    })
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
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_ControlTypePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let Some(tb_rect) = get_taskbar_rect() else {
        return Vec::new();
    };

    unsafe {
        let _com_guard = ComGuard(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok());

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
}
