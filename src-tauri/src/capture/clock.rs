use super::encode::encode_bgra_to_preview_scaled;
use super::{scale_rect, FrozenState};
use crate::models::{PreviewFrame, WindowRect};
use std::time::{Duration, Instant};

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

    // Privacy guard: if any visible window (including OpenScreen's own windows and notification
    // toasts) overlaps the taskbar clock region while frozen, skip live clock patching so
    // unredacted pixels never leak into the frozen stream!
    let clock_x1 = clock_phys.x.saturating_add(clock_phys.width);
    let clock_y1 = clock_phys.y.saturating_add(clock_phys.height);
    let occluded = crate::win32_apps::enumerate_detected_apps(0)
        .into_iter()
        .any(|app| {
            if app.is_minimized || !app.rect.is_valid() {
                return false;
            }
            let ax1 = app.rect.x.saturating_add(app.rect.width);
            let ay1 = app.rect.y.saturating_add(app.rect.height);
            app.rect.x < clock_x1
                && ax1 > clock_phys.x
                && app.rect.y < clock_y1
                && ay1 > clock_phys.y
        });
    if occluded {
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
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return false;
        }
        let bmp = CreateCompatibleBitmap(screen_dc, dw, dh);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return false;
        }
        let old = SelectObject(mem_dc, bmp);

        let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
        let ok = StretchBlt(
            mem_dc, 0, 0, dw, dh, screen_dc, src_x, src_y, src_w, src_h, SRCCOPY,
        )
        .as_bool();
        // Win32 GetDIBits requires the bitmap NOT to be selected into any DC.
        SelectObject(mem_dc, old);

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
            let mut bgra = vec![0u8; (dw as usize) * (dh as usize) * 4];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                dh as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines == dh {
                let stride = frozen.width as usize;
                let row_bytes = (dw as usize) * 4;
                for px in bgra.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                let mut any_diff = false;
                for py in 0..(dh as usize) {
                    let s_off = py * row_bytes;
                    let d_off = ((dy0 as usize + py) * stride + (dx0 as usize)) * 4;
                    let dst_slice = &mut frozen.bgra[d_off..d_off + row_bytes];
                    let src_slice = &bgra[s_off..s_off + row_bytes];
                    if dst_slice != src_slice {
                        dst_slice.copy_from_slice(src_slice);
                        any_diff = true;
                    }
                }
                patched = any_diff;
            }
        }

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

pub fn refresh_frozen_frame_with_dirty(frozen: &mut FrozenState) -> (PreviewFrame, bool) {
    let mut changed = false;
    if frozen.last_clock_patch.elapsed() >= Duration::from_millis(900) {
        let started = Instant::now();
        if patch_live_clock_region(frozen) {
            if let Some(updated) = encode_bgra_to_preview_scaled(
                &frozen.bgra,
                frozen.width,
                frozen.height,
                frozen.width,
                frozen.masked_regions,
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
