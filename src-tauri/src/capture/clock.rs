use super::encode::encode_bgra_to_preview_scaled;
use super::{scale_rect, FrozenState};
use crate::models::{PreviewFrame, WindowRect};
use std::time::{Duration, Instant};

fn apply_bracketed_clock_patch<FPre, FCap, FPost>(
    frozen: &mut FrozenState,
    pre_occluded: FPre,
    capture_clock_bgra: FCap,
    post_occluded: FPost,
) -> bool
where
    FPre: FnOnce(WindowRect) -> bool,
    FCap: FnOnce(WindowRect, i32, i32) -> Option<Vec<u8>>,
    FPost: FnOnce(WindowRect) -> bool,
{
    let Some(clock_phys) = frozen.clock_phys_rect.filter(WindowRect::is_valid) else {
        return false;
    };
    if frozen.phys_width == 0 || frozen.phys_height == 0 {
        return false;
    }

    // Pre-capture privacy guard: skip capture if any visible window above the taskbar
    // (including OpenScreen's own windows, notification toasts, and overlays) overlaps the clock.
    if pre_occluded(clock_phys) {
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

    let Some(mut bgra) = capture_clock_bgra(clock_phys, dw, dh) else {
        return false;
    };
    let row_bytes = (dw as usize) * 4;
    let expected_len = row_bytes.saturating_mul(dh as usize);
    if bgra.len() != expected_len {
        return false;
    }

    // Post-capture privacy guard (TOCTOU protection): if a notification toast or popup appeared
    // over the taskbar clock while GDI capture ran, discard the captured pixels so they are
    // NEVER permanently baked into the frozen audience buffer.
    if post_occluded(clock_phys) {
        return false;
    }

    let stride = frozen.width as usize;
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
    any_diff
}

#[cfg(windows)]
fn capture_clock_rect_gdi(
    phys_width: u32,
    phys_height: u32,
    clock_phys: WindowRect,
    dw: i32,
    dh: i32,
) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetDeviceCaps, ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, HORZRES, SRCCOPY, VERTRES,
    };

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }

        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);
        let src_sx = if log_w > 0 {
            log_w as f32 / phys_width as f32
        } else {
            1.0
        };
        let src_sy = if log_h > 0 {
            log_h as f32 / phys_height as f32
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
            return None;
        }
        let bmp = CreateCompatibleBitmap(screen_dc, dw, dh);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let old = SelectObject(mem_dc, bmp);

        let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
        let ok = StretchBlt(
            mem_dc, 0, 0, dw, dh, screen_dc, src_x, src_y, src_w, src_h, SRCCOPY,
        )
        .as_bool();
        // Win32 GetDIBits requires the bitmap NOT to be selected into any DC.
        SelectObject(mem_dc, old);

        let mut captured = None;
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
                captured = Some(bgra);
            }
        }

        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        captured
    }
}

#[cfg(windows)]
fn patch_live_clock_region(frozen: &mut FrozenState) -> bool {
    let phys_w = frozen.phys_width;
    let phys_h = frozen.phys_height;
    apply_bracketed_clock_patch(
        frozen,
        crate::win32_apps::is_rect_occluded_by_popup_or_window,
        |clock_phys, dw, dh| capture_clock_rect_gdi(phys_w, phys_h, clock_phys, dw, dh),
        crate::win32_apps::is_rect_occluded_by_popup_or_window,
    )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frozen_state(width: u32, height: u32, clock_rect: WindowRect) -> FrozenState {
        let mut bgra = vec![20u8; (width * height * 4) as usize];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        FrozenState {
            bgra,
            width,
            height,
            phys_width: width,
            phys_height: height,
            clock_phys_rect: Some(clock_rect),
            masked_regions: 0,
            last_clock_patch: Instant::now(),
            frame: PreviewFrame {
                data_url: String::new(),
                width,
                height,
                masked_regions: 0,
                latency_ms: 0.0,
            },
        }
    }

    #[test]
    fn test_clock_patch_discards_pixels_when_popup_appears_mid_capture() {
        let clock = WindowRect {
            x: 16,
            y: 12,
            width: 4,
            height: 4,
        };
        let mut frozen = sample_frozen_state(20, 16, clock);
        let original = frozen.bgra.clone();

        // Pre-check sees clear taskbar, StretchBlt captures red OTP toast, post-check sees popup
        let changed = apply_bracketed_clock_patch(
            &mut frozen,
            |_| false,
            |_, dw, dh| {
                let mut leaked = vec![0u8; (dw * dh * 4) as usize];
                for px in leaked.as_chunks_mut::<4>().0 {
                    *px = [10, 20, 240, 255];
                }
                Some(leaked)
            },
            |_| true,
        );

        assert!(!changed, "mid-capture occlusion must abort clock patch");
        assert_eq!(
            frozen.bgra, original,
            "frozen frame buffer must remain untouched when a popup appears mid-capture"
        );
    }

    #[test]
    fn test_clock_patch_updates_frozen_buffer_when_unoccluded_before_and_after() {
        let clock = WindowRect {
            x: 16,
            y: 12,
            width: 4,
            height: 4,
        };
        let mut frozen = sample_frozen_state(20, 16, clock);

        let changed = apply_bracketed_clock_patch(
            &mut frozen,
            |_| false,
            |_, dw, dh| {
                let mut fresh = vec![0u8; (dw * dh * 4) as usize];
                for px in fresh.as_chunks_mut::<4>().0 {
                    *px = [200, 210, 220, 0];
                }
                Some(fresh)
            },
            |_| false,
        );

        assert!(changed);
        let px_off = (12 * 20 + 16) * 4;
        assert_eq!(&frozen.bgra[px_off..px_off + 4], &[200, 210, 220, 255]);
        // Pixels outside clock rect must remain untouched
        assert_eq!(&frozen.bgra[0..4], &[20, 20, 20, 255]);
    }
}
