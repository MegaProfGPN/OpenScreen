#[cfg(windows)]
use super::enumerate::resolve_process_exe_name;
#[cfg(windows)]
use super::is_zoom_process;
use super::Win32Error;
use crate::models::WindowRect;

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

/// Determines whether a `WS_EX_LAYERED` window sitting above `OpenScreen Safe Screen` should be
/// treated as opaque for Hall-of-Mirrors occlusion subtraction.
/// Non-Zoom windows must be strictly opaque (`alpha == 255`, no `LWA_COLORKEY`, known attributes)
/// to match `enumerate.rs`; Zoom floating toolbars keep their `>= 80` alpha threshold so
/// Hall-of-Mirrors cleanup never erases Zoom's own toolbar when Zoom protection is OFF.
pub(super) fn layered_window_occludes_safe_screen(
    is_zoom_win: bool,
    attrs: Option<(u8, u32)>,
) -> bool {
    const LWA_COLORKEY_BIT: u32 = 0x0000_0001;
    const LWA_ALPHA_BIT: u32 = 0x0000_0002;

    if is_zoom_win {
        return match attrs {
            Some((alpha, flags)) if (flags & LWA_ALPHA_BIT) != 0 => alpha >= 80,
            _ => true,
        };
    }

    let Some((alpha, flags)) = attrs else {
        return false;
    };
    if (flags & LWA_COLORKEY_BIT) != 0 {
        return false;
    }
    if (flags & LWA_ALPHA_BIT) != 0 && super::layered_alpha(alpha) != super::LayerOpacity::Opaque {
        return false;
    }
    true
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
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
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
                let attrs =
                    GetLayeredWindowAttributes(cur, None, Some(&mut alpha), Some(&mut flags))
                        .ok()
                        .map(|()| (alpha, flags.0));
                if !layered_window_occludes_safe_screen(is_zoom_win, attrs) {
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
