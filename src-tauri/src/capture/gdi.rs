use super::RawDesktopFrame;
use crate::models::WindowRect;
use std::time::{Duration, Instant};

#[cfg(windows)]
struct ReusableCaptureSurface {
    mem_dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    old_obj: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *const u8,
    width: i32,
    height: i32,
}

#[cfg(windows)]
impl ReusableCaptureSurface {
    fn empty() -> Self {
        Self {
            mem_dc: windows::Win32::Graphics::Gdi::HDC::default(),
            bitmap: windows::Win32::Graphics::Gdi::HBITMAP::default(),
            old_obj: windows::Win32::Graphics::Gdi::HGDIOBJ::default(),
            bits: std::ptr::null(),
            width: 0,
            height: 0,
        }
    }

    unsafe fn ensure(
        &mut self,
        screen_dc: windows::Win32::Graphics::Gdi::HDC,
        width: i32,
        height: i32,
    ) -> bool {
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
            SetBrushOrgEx, SetStretchBltMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
            HALFTONE,
        };

        if !self.mem_dc.is_invalid()
            && !self.bitmap.is_invalid()
            && !self.bits.is_null()
            && self.width == width
            && self.height == height
        {
            return true;
        }

        self.release();

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down 32bpp BGRA DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return false;
        };
        if bitmap.is_invalid() || bits_ptr.is_null() {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap);
            }
            let _ = DeleteDC(mem_dc);
            return false;
        }

        let old_obj = SelectObject(mem_dc, bitmap);
        let _ = SetStretchBltMode(mem_dc, HALFTONE);
        let _ = SetBrushOrgEx(mem_dc, 0, 0, None);
        self.mem_dc = mem_dc;
        self.bitmap = bitmap;
        self.old_obj = old_obj;
        self.bits = bits_ptr.cast::<u8>();
        self.width = width;
        self.height = height;
        true
    }

    unsafe fn release(&mut self) {
        use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        if !self.mem_dc.is_invalid() {
            if !self.old_obj.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                self.old_obj = Default::default();
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
                self.bitmap = Default::default();
            }
            let _ = DeleteDC(self.mem_dc);
            self.mem_dc = Default::default();
        }
        self.bits = std::ptr::null();
        self.width = 0;
        self.height = 0;
    }
}

#[cfg(windows)]
impl Drop for ReusableCaptureSurface {
    fn drop(&mut self) {
        unsafe {
            self.release();
        }
    }
}

#[cfg(windows)]
thread_local! {
    static CAPTURE_SURFACE: std::cell::RefCell<ReusableCaptureSurface> =
        std::cell::RefCell::new(ReusableCaptureSurface::empty());

}

#[cfg(windows)]
pub(super) fn capture_primary_desktop_gdi_bgra(max_width: u32) -> Option<RawDesktopFrame> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, GdiFlush, GetDC, GetDeviceCaps, ReleaseDC, StretchBlt, DESKTOPHORZRES,
        DESKTOPVERTRES, HORZRES, SRCCOPY, VERTRES,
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

        let bgra = CAPTURE_SURFACE.with(|cell| {
            let mut surf = cell.borrow_mut();
            if !surf.ensure(screen_dc, out_w, out_h) {
                return None;
            }
            let blt_ok = if src_w != out_w || src_h != out_h {
                StretchBlt(
                    surf.mem_dc,
                    0,
                    0,
                    out_w,
                    out_h,
                    screen_dc,
                    0,
                    0,
                    src_w,
                    src_h,
                    SRCCOPY,
                )
                .as_bool()
            } else {
                BitBlt(surf.mem_dc, 0, 0, out_w, out_h, screen_dc, 0, 0, SRCCOPY).is_ok()
            };
            if !blt_ok {
                return None;
            }
            let _ = GdiFlush();

            let byte_len = (out_w as usize) * (out_h as usize) * 4;
            let src = std::slice::from_raw_parts(surf.bits, byte_len);
            let mut dst = src.to_vec();
            for px in dst.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            Some(dst)
        });

        let _ = ReleaseDC(None, screen_dc);
        let bgra = bgra?;

        Some(RawDesktopFrame {
            bgra,
            width: out_w as u32,
            height: out_h as u32,
            phys_width: full_w as u32,
            phys_height: full_h as u32,
            work_started: Instant::now(),
            paired_apps: None,
        })
    }
}

#[cfg(windows)]
struct CachedOccludedWindow {
    width: i32,
    height: i32,
    bgra: std::sync::Arc<Vec<u8>>,
    captured_at: Instant,
    refreshing: bool,
}

#[cfg(windows)]
impl CachedOccludedWindow {
    fn lookup(&mut self, tw: i32, th: i32) -> (Option<std::sync::Arc<Vec<u8>>>, bool) {
        use std::sync::Arc;
        let stale = self.width != tw
            || self.height != th
            || self.captured_at.elapsed() >= Duration::from_millis(250);
        let spawn = stale && !self.refreshing;
        if spawn {
            self.refreshing = true;
        }
        let pix = (!stale && !self.bgra.is_empty()).then(|| Arc::clone(&self.bgra));
        (pix, spawn)
    }

    fn failed_refresh(&mut self, width: i32, height: i32) {
        // Back off on repeated failures without extending the lifetime of old pixels.
        self.bgra = std::sync::Arc::new(Vec::new());
        self.width = width;
        self.height = height;
        self.captured_at = Instant::now();
        self.refreshing = false;
    }
}

#[cfg(all(windows, test))]
#[test]
fn expired_lower_window_pixels_are_not_replayed_while_refreshing() {
    let mut entry = CachedOccludedWindow {
        width: 1,
        height: 1,
        bgra: std::sync::Arc::new(vec![251, 3, 249, 255]),
        captured_at: Instant::now() - Duration::from_secs(2),
        refreshing: false,
    };
    let (pixels, spawn) = entry.lookup(1, 1);
    assert!(spawn);
    assert!(pixels.is_none());
    assert_eq!(entry.lookup(1, 1), (None, false));
    entry.failed_refresh(1, 1);
    assert!(entry.bgra.is_empty());
    assert_eq!(entry.lookup(1, 1), (None, false));
    entry.bgra = std::sync::Arc::new(vec![0, 0, 0, 255]);
    entry.captured_at = Instant::now();
    assert!(entry.lookup(1, 1).0.is_some());
    assert_eq!(entry.lookup(2, 1), (None, true));
}

#[cfg(windows)]
fn capture_occluded_window_bgra(hwnd_raw: isize, tw: i32, th: i32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    if tw <= 0 || th <= 0 {
        return None;
    }

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 0 || raw_h <= 0 {
            return None;
        }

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
            return None;
        }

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

        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut result = None;
        if ok {
            let scaled_dc = CreateCompatibleDC(screen_dc);
            let scaled_bmp = if scaled_dc.is_invalid() {
                windows::Win32::Graphics::Gdi::HBITMAP::default()
            } else {
                CreateCompatibleBitmap(screen_dc, tw, th)
            };
            if !scaled_dc.is_invalid() && !scaled_bmp.is_invalid() {
                let old_scaled = SelectObject(scaled_dc, scaled_bmp);

                let _ = SetStretchBltMode(scaled_dc, COLORONCOLOR);
                let blt = StretchBlt(
                    scaled_dc, 0, 0, tw, th, src_dc, crop_x, crop_y, crop_w, crop_h, SRCCOPY,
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
                    let mut bgra = vec![0u8; (tw as usize) * (th as usize) * 4];
                    let lines = GetDIBits(
                        scaled_dc,
                        scaled_bmp,
                        0,
                        th as u32,
                        Some(bgra.as_mut_ptr().cast()),
                        &mut bmi,
                        DIB_RGB_COLORS,
                    );

                    if lines == th {
                        for px in bgra.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                        result = Some(bgra);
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

/// Non-blocking async-cached version of occluded lower-window compositing (`Hide` mode).
/// NEVER runs synchronous `PrintWindow(PW_RENDERFULLCONTENT)` on the 120 FPS hot path (which
/// stalls Windows DWM & underlying apps down to ~30 FPS!). Instead, blits cached BGRA pixels
/// in <0.05ms and refreshes each occluded HWND asynchronously at most once every 250ms.
#[cfg(windows)]
pub(super) fn composite_window_into_clip_bgra(
    hwnd_raw: isize,
    pid: u32,
    win_scaled_rect: WindowRect,
    clip_rect: WindowRect,
    dst_bgra: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};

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

    type WindowCache = HashMap<(isize, u32), CachedOccludedWindow>;
    static CACHE: OnceLock<Mutex<WindowCache>> = OnceLock::new();
    let key = (hwnd_raw, pid);
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let tw = win_scaled_rect.width;
    let th = win_scaled_rect.height;

    let (cached_pixels, should_spawn) = {
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 24 {
            let now = Instant::now();
            map.retain(|_, v| now.duration_since(v.captured_at) < Duration::from_secs(5));
        }
        match map.get_mut(&key) {
            Some(entry) => entry.lookup(tw, th),
            None => {
                map.insert(
                    key,
                    CachedOccludedWindow {
                        width: 0,
                        height: 0,
                        bgra: Arc::new(Vec::new()),
                        captured_at: Instant::now()
                            .checked_sub(Duration::from_secs(1))
                            .unwrap_or_else(Instant::now),
                        refreshing: true,
                    },
                );
                (None, true)
            }
        }
    };

    if should_spawn {
        std::thread::spawn(move || {
            let captured = capture_occluded_window_bgra(hwnd_raw, tw, th);
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bgra) = captured {
                map.insert(
                    key,
                    CachedOccludedWindow {
                        width: tw,
                        height: th,
                        bgra: Arc::new(bgra),
                        captured_at: Instant::now(),
                        refreshing: false,
                    },
                );
            } else if let Some(entry) = map.get_mut(&key) {
                entry.failed_refresh(tw, th);
            }
        });
    }

    if let Some(bgra) = cached_pixels {
        let dst_stride = dst_w as usize;
        let src_stride = tw as usize;
        let copy_w = (ix1 - ix0) as usize;
        let sx0 = (ix0 - win_scaled_rect.x) as usize;
        let dx0 = ix0 as usize;
        for y in iy0..iy1 {
            let sy = (y - win_scaled_rect.y) as usize;
            let s_off = (sy * src_stride + sx0) * 4;
            let d_off = (y as usize * dst_stride + dx0) * 4;
            if s_off + copy_w * 4 <= bgra.len() && d_off + copy_w * 4 <= dst_bgra.len() {
                dst_bgra[d_off..d_off + copy_w * 4]
                    .copy_from_slice(&bgra[s_off..s_off + copy_w * 4]);
            }
        }
    }
}

#[cfg(not(windows))]
pub(super) fn composite_window_into_clip_bgra(
    _hwnd_raw: isize,
    _pid: u32,
    _win_scaled_rect: WindowRect,
    _clip_rect: WindowRect,
    _dst_bgra: &mut [u8],
    _dst_w: u32,
    _dst_h: u32,
) {
}
