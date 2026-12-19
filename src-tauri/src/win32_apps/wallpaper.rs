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
        if src_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let src_bmp = CreateCompatibleBitmap(screen_dc, raw_w, raw_h);
        if src_bmp.is_invalid() {
            let _ = DeleteDC(src_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let old_src = SelectObject(src_dc, src_bmp);

        let ok = PrintWindow(host, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(host, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut result = None;
        if ok {
            let tw = target_w as i32;
            let th = target_h as i32;
            let buf_len = (target_w as usize)
                .checked_mul(target_h as usize)
                .and_then(|n| n.checked_mul(4));
            let scaled_dc = CreateCompatibleDC(screen_dc);
            let scaled_bmp = if scaled_dc.is_invalid() {
                windows::Win32::Graphics::Gdi::HBITMAP::default()
            } else {
                CreateCompatibleBitmap(screen_dc, tw, th)
            };
            if let (Some(len), false, false) =
                (buf_len, scaled_dc.is_invalid(), scaled_bmp.is_invalid())
            {
                let old_scaled = SelectObject(scaled_dc, scaled_bmp);

                let _ = SetStretchBltMode(scaled_dc, HALFTONE);
                let _ = SetBrushOrgEx(scaled_dc, 0, 0, None);
                let blt = StretchBlt(
                    scaled_dc, 0, 0, tw, th, src_dc, src_x, src_y, crop_w, crop_h, SRCCOPY,
                )
                .as_bool();
                // Win32 GetDIBits requires the bitmap NOT to be selected into any DC.
                SelectObject(scaled_dc, old_scaled);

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
                    let mut buf = vec![0u8; len];
                    let lines = GetDIBits(
                        scaled_dc,
                        scaled_bmp,
                        0,
                        target_h,
                        Some(buf.as_mut_ptr().cast()),
                        &mut bmi,
                        DIB_RGB_COLORS,
                    );
                    let has_content = lines == th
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
            }
            if !scaled_bmp.is_invalid() {
                let _ = DeleteObject(scaled_bmp);
            }
            if !scaled_dc.is_invalid() {
                let _ = DeleteDC(scaled_dc);
            }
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
