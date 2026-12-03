use crate::models::{
    DetectedApp, PreviewFrame, ProtectionRule, RedactionMode, RuleCategory, WindowRect,
};
use crate::ocr::{scan_rgba_for_secrets, SecretMatch};
use crate::redactor::{
    apply_blackout, apply_blur, apply_redaction, compute_visible_rects, CleanBackground,
};
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use std::time::{Duration, Instant};

pub struct RawDesktopFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
}

#[derive(Debug, Default)]
pub struct OcrCache {
    pub last_scan: Option<Instant>,
    pub last_flags: (bool, bool),
    pub matches: Vec<SecretMatch>,
    pub last_ocr_duration_ms: f32,
}

/// Holds the frozen audience framebuffer (with locked screen + locked cursor) so that ONLY
/// the Windows taskbar clock region can be live-patched in real time while everything else stays frozen.
pub struct FrozenState {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    pub clock_phys_rect: Option<WindowRect>,
    pub masked_regions: usize,
    pub ocr_hits: usize,
    pub last_clock_patch: Instant,
    pub frame: PreviewFrame,
}

/// Captures the primary Windows desktop monitor and scales it directly via hardware/GDI `StretchBlt`
/// to `max_width` so frame latency stays low (~15-30 ms) while preserving exact DPI coordinate mapping.
#[cfg(windows)]
pub fn capture_primary_desktop_scaled(max_width: u32) -> Option<RawDesktopFrame> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, GetDeviceCaps, ReleaseDC, SelectObject, SetBrushOrgEx, SetStretchBltMode,
        StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DESKTOPHORZRES, DESKTOPVERTRES,
        DIB_RGB_COLORS, HALFTONE, HORZRES, SRCCOPY, VERTRES,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }

        let phys_w = GetDeviceCaps(screen_dc, DESKTOPHORZRES);
        let phys_h = GetDeviceCaps(screen_dc, DESKTOPVERTRES);
        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);

        let full_w = if phys_w > 0 {
            phys_w
        } else {
            GetSystemMetrics(SM_CXSCREEN)
        };
        let full_h = if phys_h > 0 {
            phys_h
        } else {
            GetSystemMetrics(SM_CYSCREEN)
        };

        if full_w <= 0 || full_h <= 0 {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }

        let src_w = if log_w > 0 { log_w } else { full_w };
        let src_h = if log_h > 0 { log_h } else { full_h };

        let (out_w, out_h) = if max_width > 0 && (full_w as u32) > max_width {
            let scale = max_width as f32 / full_w as f32;
            let th = ((full_h as f32) * scale).round().max(1.0) as i32;
            (max_width as i32, th)
        } else {
            (full_w, full_h)
        };

        let mem_dc = CreateCompatibleDC(screen_dc);
        let bitmap = CreateCompatibleBitmap(screen_dc, out_w, out_h);
        let old_obj = SelectObject(mem_dc, bitmap);

        let blt_ok = if src_w != out_w || src_h != out_h {
            let _ = SetStretchBltMode(mem_dc, HALFTONE);
            let _ = SetBrushOrgEx(mem_dc, 0, 0, None);
            StretchBlt(
                mem_dc, 0, 0, out_w, out_h, screen_dc, 0, 0, src_w, src_h, SRCCOPY,
            )
            .as_bool()
        } else {
            BitBlt(mem_dc, 0, 0, out_w, out_h, screen_dc, 0, 0, SRCCOPY).is_ok()
        };

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: out_w,
                biHeight: -out_h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; (out_w * out_h * 4) as usize];
        if blt_ok {
            GetDIBits(
                mem_dc,
                bitmap,
                0,
                out_h as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
        }

        SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(bitmap);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        if !blt_ok {
            return None;
        }

        // Convert BGRA -> RGBA in place
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }

        Some(RawDesktopFrame {
            rgba: bgra,
            width: out_w as u32,
            height: out_h as u32,
            phys_width: full_w as u32,
            phys_height: full_h as u32,
        })
    }
}

#[cfg(not(windows))]
pub fn capture_primary_desktop_scaled(_max_width: u32) -> Option<RawDesktopFrame> {
    None
}

/// Captures ONLY the Windows taskbar clock rectangle from the live desktop and patches it
/// directly into the frozen framebuffer so the clock keeps ticking in real time while the rest
/// of the screen and cursor stay 100% frozen.
#[cfg(windows)]
fn patch_live_clock_region(frozen: &mut FrozenState) -> bool {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetDeviceCaps, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, HORZRES, SRCCOPY, VERTRES,
    };

    let Some(clock_phys) = frozen.clock_phys_rect.filter(WindowRect::is_valid) else {
        return false;
    };
    if frozen.phys_width == 0 || frozen.phys_height == 0 {
        return false;
    }

    let dst_sx = frozen.width as f32 / frozen.phys_width as f32;
    let dst_sy = frozen.height as f32 / frozen.phys_height as f32;
    let dst_rect = scale_rect(clock_phys, dst_sx, dst_sy);

    let dx0 = dst_rect.x.max(0);
    let dy0 = dst_rect.y.max(0);
    let dx1 = (dst_rect.x + dst_rect.width).min(frozen.width as i32);
    let dy1 = (dst_rect.y + dst_rect.height).min(frozen.height as i32);
    let dw = dx1 - dx0;
    let dh = dy1 - dy0;
    if dw <= 0 || dh <= 0 {
        return false;
    }

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return false;
        }

        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);
        let src_sx = if log_w > 0 {
            log_w as f32 / frozen.phys_width as f32
        } else {
            1.0
        };
        let src_sy = if log_h > 0 {
            log_h as f32 / frozen.phys_height as f32
        } else {
            1.0
        };

        let src_x = (clock_phys.x as f32 * src_sx).round() as i32;
        let src_y = (clock_phys.y as f32 * src_sy).round() as i32;
        let src_w = ((clock_phys.width as f32) * src_sx).round().max(1.0) as i32;
        let src_h = ((clock_phys.height as f32) * src_sy).round().max(1.0) as i32;

        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, dw, dh);
        let old = SelectObject(mem_dc, bmp);

        let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
        let ok = StretchBlt(
            mem_dc, 0, 0, dw, dh, screen_dc, src_x, src_y, src_w, src_h, SRCCOPY,
        )
        .as_bool();

        let mut patched = false;
        if ok {
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: dw,
                    biHeight: -dh,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (dw * dh * 4) as usize];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                dh as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines > 0 {
                let stride = frozen.width as usize;
                for py in 0..(dh as usize) {
                    for px in 0..(dw as usize) {
                        let s_idx = (py * dw as usize + px) * 4;
                        let d_idx = ((dy0 as usize + py) * stride + (dx0 as usize + px)) * 4;
                        frozen.rgba[d_idx] = bgra[s_idx + 2];
                        frozen.rgba[d_idx + 1] = bgra[s_idx + 1];
                        frozen.rgba[d_idx + 2] = bgra[s_idx];
                        frozen.rgba[d_idx + 3] = 255;
                    }
                }
                patched = true;
            }
        }

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        patched
    }
}

#[cfg(not(windows))]
fn patch_live_clock_region(_frozen: &mut FrozenState) -> bool {
    false
}

/// Converts tightly packed RGBA pixels into top-down BGRA pixels for Win32 `StretchDIBits`.
pub fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(255);
    }
    bgra
}

/// Returns `(PreviewFrame, did_change)` where `did_change == true` only once per second when
/// the live Windows taskbar clock pixels were refreshed (saving 16x CPU/memory when frozen!).
pub fn refresh_frozen_frame_with_dirty(frozen: &mut FrozenState) -> (PreviewFrame, bool) {
    let mut changed = false;
    if frozen.last_clock_patch.elapsed() >= Duration::from_millis(900) {
        let started = Instant::now();
        if patch_live_clock_region(frozen) {
            if let Some(updated) = encode_rgba_to_preview(
                &frozen.rgba,
                frozen.width,
                frozen.height,
                frozen.masked_regions,
                frozen.ocr_hits,
                started.elapsed().as_secs_f32() * 1000.0,
            ) {
                frozen.frame = updated;
                changed = true;
            }
        }
        frozen.last_clock_patch = Instant::now();
    }
    (frozen.frame.clone(), changed)
}

/// Returns the frozen audience frame, refreshing ONLY the Windows taskbar clock pixels once per
/// second so time progresses in real time while the rest of the desktop & cursor stay frozen.
pub fn refresh_frozen_frame(frozen: &mut FrozenState) -> PreviewFrame {
    refresh_frozen_frame_with_dirty(frozen).0
}

/// Captures a single lower-Z-order non-protected window via `PrintWindow(PW_RENDERFULLCONTENT)`
/// and composites ONLY the pixels that intersect `clip_rect` into `dst_rgba`.
/// This allows `Hide` mode on Safe Screen to reveal real windows sitting behind the hidden app
/// without ever touching or hiding the app on the user's own monitor.
#[cfg(windows)]
fn composite_window_into_clip(
    hwnd_raw: isize,
    win_scaled_rect: WindowRect,
    clip_rect: WindowRect,
    dst_rgba: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let ix0 = win_scaled_rect.x.max(clip_rect.x).max(0);
    let iy0 = win_scaled_rect.y.max(clip_rect.y).max(0);
    let ix1 = (win_scaled_rect.x + win_scaled_rect.width)
        .min(clip_rect.x + clip_rect.width)
        .min(dst_w as i32);
    let iy1 = (win_scaled_rect.y + win_scaled_rect.height)
        .min(clip_rect.y + clip_rect.height)
        .min(dst_h as i32);

    if ix1 <= ix0 || iy1 <= iy0 || win_scaled_rect.width <= 0 || win_scaled_rect.height <= 0 {
        return;
    }

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 0 || raw_h <= 0 {
            return;
        }

        // Crop out the invisible Windows 10/11 drop-shadow border so PrintWindow aligns 1:1
        // with `DWMWA_EXTENDED_FRAME_BOUNDS` used in `win_scaled_rect`.
        let mut ext = RECT::default();
        let (crop_x, crop_y, crop_w, crop_h) = if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let cx = (ext.left - wr.left).clamp(0, raw_w - 1);
            let cy = (ext.top - wr.top).clamp(0, raw_h - 1);
            let cw = (ext.right - ext.left).clamp(1, raw_w - cx);
            let ch = (ext.bottom - ext.top).clamp(1, raw_h - cy);
            (cx, cy, cw, ch)
        } else {
            (0, 0, raw_w, raw_h)
        };

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }

        let src_dc = CreateCompatibleDC(screen_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, raw_w, raw_h);
        let old_src = SelectObject(src_dc, src_bmp);

        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        if ok {
            let tw = win_scaled_rect.width;
            let th = win_scaled_rect.height;
            let scaled_dc = CreateCompatibleDC(screen_dc);
            let scaled_bmp = CreateCompatibleBitmap(screen_dc, tw, th);
            let old_scaled = SelectObject(scaled_dc, scaled_bmp);

            let _ = SetStretchBltMode(scaled_dc, COLORONCOLOR);
            let blt = StretchBlt(
                scaled_dc, 0, 0, tw, th, src_dc, crop_x, crop_y, crop_w, crop_h, SRCCOPY,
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
                let mut bgra = vec![0u8; (tw * th * 4) as usize];
                let lines = GetDIBits(
                    scaled_dc,
                    scaled_bmp,
                    0,
                    th as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );

                let has_content = lines > 0 && bgra.iter().step_by(64).any(|&b| b > 4);

                if has_content {
                    let dst_stride = dst_w as usize;
                    let src_stride = tw as usize;
                    for y in iy0..iy1 {
                        let sy = (y - win_scaled_rect.y) as usize;
                        for x in ix0..ix1 {
                            let sx = (x - win_scaled_rect.x) as usize;
                            let s_idx = (sy * src_stride + sx) * 4;
                            let d_idx = (y as usize * dst_stride + x as usize) * 4;
                            dst_rgba[d_idx] = bgra[s_idx + 2];
                            dst_rgba[d_idx + 1] = bgra[s_idx + 1];
                            dst_rgba[d_idx + 2] = bgra[s_idx];
                            dst_rgba[d_idx + 3] = 255;
                        }
                    }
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
    }
}

#[cfg(not(windows))]
fn composite_window_into_clip(
    _hwnd_raw: isize,
    _win_scaled_rect: WindowRect,
    _clip_rect: WindowRect,
    _dst_rgba: &mut [u8],
    _dst_w: u32,
    _dst_h: u32,
) {
}

/// Composites the live Windows mouse cursor directly onto `rgba` (in a tiny patch around the cursor)
/// AFTER redaction so the cursor stays crisp in Safe Screen and freezes cleanly on Freeze Screen.
#[cfg(windows)]
fn overlay_live_cursor(rgba: &mut [u8], width: u32, height: u32, phys_w: u32, phys_h: u32) {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetDeviceCaps, ReleaseDC, SelectObject, SetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HORZRES, VERTRES,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, HICON,
        ICONINFO,
    };

    if width == 0 || height == 0 || phys_w == 0 || phys_h == 0 {
        return;
    }

    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err()
            || (ci.flags.0 & CURSOR_SHOWING.0) == 0
            || ci.hCursor.is_invalid()
        {
            return;
        }

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }

        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);
        let denom_w = if log_w > 0 {
            log_w as f32
        } else {
            phys_w as f32
        };
        let denom_h = if log_h > 0 {
            log_h as f32
        } else {
            phys_h as f32
        };

        let hicon = HICON(ci.hCursor.0);
        let mut icon_info = ICONINFO::default();
        let (hot_x, hot_y) = if GetIconInfo(hicon, &mut icon_info).is_ok() {
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask);
            }
            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor);
            }
            (icon_info.xHotspot as f32, icon_info.yHotspot as f32)
        } else {
            (0.0, 0.0)
        };

        let scale_x = width as f32 / denom_w;
        let scale_y = height as f32 / denom_h;
        let icon_scale = (width as f32 / phys_w as f32).clamp(0.5, 1.5);
        let cursor_dim = (32.0 * icon_scale).round().clamp(16.0, 48.0) as i32;

        let draw_x = (ci.ptScreenPos.x as f32 * scale_x - hot_x * icon_scale).round() as i32;
        let draw_y = (ci.ptScreenPos.y as f32 * scale_y - hot_y * icon_scale).round() as i32;

        let patch_x0 = draw_x.max(0);
        let patch_y0 = draw_y.max(0);
        let patch_x1 = (draw_x + cursor_dim + 16).min(width as i32);
        let patch_y1 = (draw_y + cursor_dim + 16).min(height as i32);

        let pw = patch_x1 - patch_x0;
        let ph = patch_y1 - patch_y0;
        if pw <= 0 || ph <= 0 {
            let _ = ReleaseDC(None, screen_dc);
            return;
        }

        let mut patch_bgra = vec![0u8; (pw * ph * 4) as usize];
        let stride = width as usize;
        for py in 0..(ph as usize) {
            for px in 0..(pw as usize) {
                let src_idx = ((patch_y0 as usize + py) * stride + (patch_x0 as usize + px)) * 4;
                let dst_idx = (py * pw as usize + px) * 4;
                patch_bgra[dst_idx] = rgba[src_idx + 2];
                patch_bgra[dst_idx + 1] = rgba[src_idx + 1];
                patch_bgra[dst_idx + 2] = rgba[src_idx];
                patch_bgra[dst_idx + 3] = 255;
            }
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, pw, ph);
        let old = SelectObject(mem_dc, bmp);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pw,
                biHeight: -ph,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let _ = SetDIBits(
            mem_dc,
            bmp,
            0,
            ph as u32,
            patch_bgra.as_ptr().cast(),
            &bmi,
            DIB_RGB_COLORS,
        );

        let _ = DrawIconEx(
            mem_dc,
            draw_x - patch_x0,
            draw_y - patch_y0,
            hicon,
            cursor_dim,
            cursor_dim,
            0,
            None,
            DI_NORMAL,
        );

        GetDIBits(
            mem_dc,
            bmp,
            0,
            ph as u32,
            Some(patch_bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        for py in 0..(ph as usize) {
            for px in 0..(pw as usize) {
                let src_idx = (py * pw as usize + px) * 4;
                let dst_idx = ((patch_y0 as usize + py) * stride + (patch_x0 as usize + px)) * 4;
                rgba[dst_idx] = patch_bgra[src_idx + 2];
                rgba[dst_idx + 1] = patch_bgra[src_idx + 1];
                rgba[dst_idx + 2] = patch_bgra[src_idx];
                rgba[dst_idx + 3] = 255;
            }
        }

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

#[cfg(not(windows))]
fn overlay_live_cursor(_rgba: &mut [u8], _width: u32, _height: u32, _phys_w: u32, _phys_h: u32) {}

fn scale_rect(rect: WindowRect, sx: f32, sy: f32) -> WindowRect {
    let x0 = (rect.x as f32 * sx).floor() as i32;
    let y0 = (rect.y as f32 * sy).floor() as i32;
    let x1 = ((rect.x + rect.width) as f32 * sx).ceil() as i32;
    let y1 = ((rect.y + rect.height) as f32 * sy).ceil() as i32;
    WindowRect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0),
        height: (y1 - y0).max(0),
    }
}

/// Masks ONLY the app-buttons section of the Windows taskbar on the audience Safe Screen
/// (sampling the taskbar's own background color) so hidden app icons never leak to viewers,
/// while preserving the real live Windows clock (`TrayClock`) on the right side!
pub fn mask_taskbar_app_icons(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    taskbar: WindowRect,
    clock: Option<WindowRect>,
) {
    let tx0 = taskbar.x.max(0) as usize;
    let ty0 = taskbar.y.max(0) as usize;
    let tx1 = (taskbar.x + taskbar.width).min(width as i32).max(0) as usize;
    let ty1 = (taskbar.y + taskbar.height).min(height as i32).max(0) as usize;
    if tx1 <= tx0 || ty1 <= ty0 {
        return;
    }

    // Keep the clock region untouched so the real-time taskbar clock remains visible
    let mask_x1 = match clock.filter(WindowRect::is_valid) {
        Some(c) if taskbar.width > taskbar.height => (c.x.max(0) as usize).clamp(tx0, tx1),
        _ => tx1,
    };

    // Sample 5 pixels across the unobstructed inner top strip (preferring right-of-center near
    // the tray, away from Windows 11's left-side Widgets icon) and take the median RGB color!
    let stride = width as usize;
    let sample_y = (ty0 + 2).min(ty1 - 1);
    let span = mask_x1.saturating_sub(tx0).max(1);
    let sample_xs = [
        (tx0 + span / 5).min(mask_x1.saturating_sub(1)),
        (tx0 + span / 3).min(mask_x1.saturating_sub(1)),
        (tx0 + (span * 2) / 3).min(mask_x1.saturating_sub(1)),
        (tx0 + (span * 4) / 5).min(mask_x1.saturating_sub(1)),
        mask_x1.saturating_sub(4).max(tx0),
    ];
    let mut rs = [0u8; 5];
    let mut gs = [0u8; 5];
    let mut bs = [0u8; 5];
    for (i, &sx) in sample_xs.iter().enumerate() {
        let s_idx = (sample_y * stride + sx) * 4;
        rs[i] = rgba[s_idx];
        gs[i] = rgba[s_idx + 1];
        bs[i] = rgba[s_idx + 2];
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let bg = [rs[2], gs[2], bs[2], 255];

    // Preserve 1px top taskbar border line for a completely natural Windows appearance
    let fill_y0 = (ty0 + 1).min(ty1);
    for y in fill_y0..ty1 {
        for x in tx0..mask_x1 {
            let idx = (y * stride + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&bg);
        }
    }
}

fn encode_rgba_to_preview(
    rgba: &[u8],
    width: u32,
    height: u32,
    masked_regions: usize,
    ocr_hits: usize,
    latency_ms: f32,
) -> Option<PreviewFrame> {
    let mut rgb = Vec::with_capacity((width * height * 3) as usize);
    for px in rgba.as_chunks::<4>().0 {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }

    let mut jpeg_bytes = Vec::with_capacity(48_000);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 78);
    encoder
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .ok()?;

    let encoded = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    Some(PreviewFrame {
        data_url: format!("data:image/jpeg;base64,{encoded}"),
        width,
        height,
        masked_regions,
        ocr_hits,
        latency_ms,
    })
}

pub struct CaptureRequest<'a> {
    pub rules: &'a [ProtectionRule],
    pub detected_apps: &'a [DetectedApp],
    pub safe_screen_visible_rects: &'a [WindowRect],
    pub taskbar_rect: Option<WindowRect>,
    pub taskbar_clock_rect: Option<WindowRect>,
    pub live: bool,
    pub panic_blackout: bool,
    pub audience_view: bool,
    pub max_width: u32,
}

/// Captures the screen at target resolution via fast GDI `StretchBlt`, applies Z-order
/// occlusion-aware Blur / Pure-Black Cover / Layered Hide ONLY to the audience feed,
/// masks taskbar app icons (preserving the live clock!) when Hide is active, composites
/// the live mouse cursor, and returns both the encoded `PreviewFrame` and a `FrozenState`.
pub fn capture_and_redact_with_frozen_state(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
    ocr_cache: &mut OcrCache,
) -> Option<(PreviewFrame, FrozenState)> {
    let started = Instant::now();
    let work_max_w = req.max_width.clamp(640, 1280);
    let mut frame = capture_primary_desktop_scaled(work_max_w)?;

    let sx = frame.width as f32 / frame.phys_width.max(1) as f32;
    let sy = frame.height as f32 / frame.phys_height.max(1) as f32;

    let safe_screen_scaled: Vec<WindowRect> = req
        .safe_screen_visible_rects
        .iter()
        .copied()
        .filter(WindowRect::is_valid)
        .map(|r| scale_rect(r, sx, sy))
        .filter(WindowRect::is_valid)
        .collect();

    struct ProtectedEntry {
        z_index: usize,
        mode: RedactionMode,
        visible_rects: Vec<WindowRect>,
    }

    struct UnprotectedEntry {
        z_index: usize,
        hwnd: isize,
        rect: WindowRect,
    }

    let mut upper_occluders: Vec<WindowRect> = Vec::new();
    let mut protected_entries: Vec<ProtectedEntry> = Vec::new();
    let mut unprotected_entries: Vec<UnprotectedEntry> = Vec::new();

    for (z_index, app) in req.detected_apps.iter().enumerate() {
        if app.is_minimized || !app.rect.is_valid() {
            continue;
        }
        let scaled = scale_rect(app.rect, sx, sy);
        if !scaled.is_valid() {
            continue;
        }

        let matched_mode = req
            .rules
            .iter()
            .find(|rule| rule.matches_app(app))
            .map(|rule| rule.mode);

        if let Some(mode) = matched_mode {
            let visible_rects = compute_visible_rects(scaled, &upper_occluders);
            if !visible_rects.is_empty() {
                protected_entries.push(ProtectedEntry {
                    z_index,
                    mode,
                    visible_rects,
                });
            }
            upper_occluders.push(scaled);
        } else {
            unprotected_entries.push(UnprotectedEntry {
                z_index,
                hwnd: app.hwnd,
                rect: scaled,
            });
            upper_occluders.push(scaled);
        }
    }

    let mut excluded_rects: Vec<WindowRect> = Vec::new();
    for entry in &protected_entries {
        excluded_rects.extend_from_slice(&entry.visible_rects);
    }
    excluded_rects.extend_from_slice(&safe_screen_scaled);
    clean_bg.update_outside_rects(&frame.rgba, frame.width, frame.height, &excluded_rects);

    for &ss_rect in &safe_screen_scaled {
        clean_bg.restore_rect(&mut frame.rgba, frame.width, frame.height, ss_rect);
    }

    let mut masked_regions = 0usize;
    let mut ocr_hits = 0usize;

    if req.live && req.audience_view {
        if req.panic_blackout {
            apply_blackout(&mut frame.rgba);
            masked_regions = 1;
        } else {
            for entry in &protected_entries {
                for &vrect in &entry.visible_rects {
                    match entry.mode {
                        RedactionMode::Hide => {
                            clean_bg.restore_rect(
                                &mut frame.rgba,
                                frame.width,
                                frame.height,
                                vrect,
                            );

                            for lower in unprotected_entries
                                .iter()
                                .rev()
                                .filter(|u| u.z_index > entry.z_index)
                            {
                                composite_window_into_clip(
                                    lower.hwnd,
                                    lower.rect,
                                    vrect,
                                    &mut frame.rgba,
                                    frame.width,
                                    frame.height,
                                );
                            }
                        }
                        RedactionMode::Blur => {
                            apply_blur(&mut frame.rgba, frame.width, frame.height, vrect, 16);
                        }
                        RedactionMode::Cover => {
                            apply_redaction(
                                &mut frame.rgba,
                                clean_bg,
                                frame.width,
                                frame.height,
                                vrect,
                                RedactionMode::Cover,
                            );
                        }
                    }
                }
                masked_regions += 1;
            }

            let detect_keys = req
                .rules
                .iter()
                .any(|r| r.id == "apikeys" && r.enabled && r.category == RuleCategory::Ocr);
            let detect_bal = req
                .rules
                .iter()
                .any(|r| r.id == "balances" && r.enabled && r.category == RuleCategory::Ocr);

            if detect_keys || detect_bal {
                let needs_rescan = ocr_cache.last_flags != (detect_keys, detect_bal)
                    || ocr_cache
                        .last_scan
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(850));

                if needs_rescan {
                    let ocr_start = Instant::now();
                    ocr_cache.matches = scan_rgba_for_secrets(
                        &frame.rgba,
                        frame.width,
                        frame.height,
                        detect_keys,
                        detect_bal,
                    );
                    ocr_cache.last_ocr_duration_ms = ocr_start.elapsed().as_secs_f32() * 1000.0;
                    ocr_cache.last_scan = Some(Instant::now());
                    ocr_cache.last_flags = (detect_keys, detect_bal);
                }

                for hit in &ocr_cache.matches {
                    apply_blur(&mut frame.rgba, frame.width, frame.height, hit.rect, 10);
                }
                ocr_hits = ocr_cache.matches.len();
                masked_regions += ocr_hits;
            } else {
                ocr_cache.matches.clear();
                ocr_cache.last_flags = (false, false);
            }

            // Mask taskbar app icons on the audience feed when any Hide rule is active,
            // while keeping the Windows taskbar clock untouched so it stays visible & realtime!
            let hide_taskbar_icons = req.rules.iter().any(|r| {
                r.enabled && r.category != RuleCategory::Ocr && r.mode == RedactionMode::Hide
            });
            if hide_taskbar_icons {
                if let Some(tb_phys) = req.taskbar_rect.filter(WindowRect::is_valid) {
                    let tb_scaled = scale_rect(tb_phys, sx, sy);
                    let clock_scaled = req
                        .taskbar_clock_rect
                        .filter(WindowRect::is_valid)
                        .map(|c| scale_rect(c, sx, sy));
                    mask_taskbar_app_icons(
                        &mut frame.rgba,
                        frame.width,
                        frame.height,
                        tb_scaled,
                        clock_scaled,
                    );
                }
            }

            // Composite live mouse cursor on top of redacted audience feed (skipped on blackout)
            overlay_live_cursor(
                &mut frame.rgba,
                frame.width,
                frame.height,
                frame.phys_width,
                frame.phys_height,
            );
        }
    } else {
        overlay_live_cursor(
            &mut frame.rgba,
            frame.width,
            frame.height,
            frame.phys_width,
            frame.phys_height,
        );
    }

    let latency_ms = started.elapsed().as_secs_f32() * 1000.0;
    let preview = encode_rgba_to_preview(
        &frame.rgba,
        frame.width,
        frame.height,
        masked_regions,
        ocr_hits,
        latency_ms,
    )?;

    let frozen_state = FrozenState {
        rgba: frame.rgba,
        width: frame.width,
        height: frame.height,
        phys_width: frame.phys_width,
        phys_height: frame.phys_height,
        clock_phys_rect: req.taskbar_clock_rect,
        masked_regions,
        ocr_hits,
        last_clock_patch: Instant::now(),
        frame: preview.clone(),
    };

    Some((preview, frozen_state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mask_taskbar_app_icons_preserves_clock_region() {
        let mut rgba = vec![200u8; 20 * 10 * 4];
        // Fill taskbar top-inner strip (y=8, x=0..15) with dark gray taskbar color
        for x in 0..15 {
            let idx = (8 * 20 + x) * 4;
            rgba[idx] = 24;
            rgba[idx + 1] = 24;
            rgba[idx + 2] = 24;
            rgba[idx + 3] = 255;
        }
        // Put a bright blue Widgets pixel on the far left (x=1, y=8) to verify median ignores it!
        let widget_idx = (8 * 20 + 1) * 4;
        rgba[widget_idx] = 50;
        rgba[widget_idx + 1] = 150;
        rgba[widget_idx + 2] = 255;
        rgba[widget_idx + 3] = 255;

        let taskbar = WindowRect {
            x: 0,
            y: 6,
            width: 20,
            height: 4,
        };
        let clock = Some(WindowRect {
            x: 15,
            y: 6,
            width: 5,
            height: 4,
        });

        mask_taskbar_app_icons(&mut rgba, 20, 10, taskbar, clock);

        // App icon area (x=8, y=8) should be masked to median taskbar background color
        let masked_idx = (8 * 20 + 8) * 4;
        assert_eq!(&rgba[masked_idx..masked_idx + 4], &[24, 24, 24, 255]);

        // Clock area (x=17, y=8) must remain untouched
        let clock_idx = (8 * 20 + 17) * 4;
        assert_eq!(&rgba[clock_idx..clock_idx + 4], &[200, 200, 200, 200]);
    }
}
