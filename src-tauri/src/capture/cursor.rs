use std::time::{Duration, Instant};

#[cfg(windows)]
struct CachedCursorSprite {
    dim: i32,
    hot_x: f32,
    hot_y: f32,
    /// Per-pixel `(b, g, r, alpha, invert_flag)`:
    /// `invert_flag == 1` marks XOR/inverted I-beam pixels so text cursors stay crisp on any background.
    pixels: Vec<[u8; 5]>,
}

#[cfg(windows)]
struct CursorRenderCache {
    entries: std::collections::HashMap<(usize, i32), CachedCursorSprite>,
    denom_w: f32,
    denom_h: f32,
    denom_updated: Option<Instant>,
}

#[cfg(windows)]
thread_local! {
    static CURSOR_CACHE: std::cell::RefCell<CursorRenderCache> = std::cell::RefCell::new(CursorRenderCache {
        entries: std::collections::HashMap::new(),
        denom_w: 0.0,
        denom_h: 0.0,
        denom_updated: None,
    });
}

#[cfg(windows)]
unsafe fn render_cursor_sprite(
    hcursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR,
    cursor_dim: i32,
) -> Option<CachedCursorSprite> {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetObjectW, ReleaseDC, SelectObject, SetDIBits, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DrawIconEx, GetIconInfo, DI_NORMAL, HICON, ICONINFO,
    };

    let dim = cursor_dim.clamp(16, 48);
    let hicon = HICON(hcursor.0);
    let mut icon_info = ICONINFO::default();
    let (hot_x, hot_y) = if GetIconInfo(hicon, &mut icon_info).is_ok() {
        let mut native_w = 32i32;
        let mut native_h = 32i32;
        let mut bm = BITMAP::default();
        if !icon_info.hbmColor.is_invalid()
            && GetObjectW(
                icon_info.hbmColor,
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) > 0
        {
            if bm.bmWidth > 0 && bm.bmHeight.abs() > 0 {
                native_w = bm.bmWidth;
                native_h = bm.bmHeight.abs();
            }
        } else if !icon_info.hbmMask.is_invalid()
            && GetObjectW(
                icon_info.hbmMask,
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) > 0
            && bm.bmWidth > 0
            && bm.bmHeight.abs() > 0
        {
            native_w = bm.bmWidth;
            // Monochrome cursor masks pack AND+XOR vertically (2x height)
            native_h = (bm.bmHeight.abs() / 2).max(1);
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask);
        }
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor);
        }
        (
            icon_info.xHotspot as f32 * (dim as f32 / native_w.max(1) as f32),
            icon_info.yHotspot as f32 * (dim as f32 / native_h.max(1) as f32),
        )
    } else {
        (0.0, 0.0)
    };

    let screen_dc = GetDC(None);
    if screen_dc.is_invalid() {
        return None;
    }

    let byte_len = (dim as usize) * (dim as usize) * 4;
    let mem_dc = CreateCompatibleDC(screen_dc);
    if mem_dc.is_invalid() {
        let _ = ReleaseDC(None, screen_dc);
        return None;
    }
    let bmp = CreateCompatibleBitmap(screen_dc, dim, dim);
    if bmp.is_invalid() {
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        return None;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: dim,
            biHeight: -dim,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    // Dual-pass black + white background render extracts exact premultiplied alpha AND XOR masks.
    // Win32 requires `bmp` NOT to be selected into any DC during SetDIBits / GetDIBits.
    let mut on_black = vec![0u8; byte_len];
    let set_black = SetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        on_black.as_ptr().cast(),
        &bmi,
        DIB_RGB_COLORS,
    );
    let old = SelectObject(mem_dc, bmp);
    let draw_black = DrawIconEx(mem_dc, 0, 0, hicon, dim, dim, 0, None, DI_NORMAL).is_ok();
    SelectObject(mem_dc, old);
    let get_black = GetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        Some(on_black.as_mut_ptr().cast()),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    let mut on_white = vec![255u8; byte_len];
    let set_white = SetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        on_white.as_ptr().cast(),
        &bmi,
        DIB_RGB_COLORS,
    );
    let old2 = SelectObject(mem_dc, bmp);
    let draw_white = DrawIconEx(mem_dc, 0, 0, hicon, dim, dim, 0, None, DI_NORMAL).is_ok();
    SelectObject(mem_dc, old2);
    let get_white = GetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        Some(on_white.as_mut_ptr().cast()),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(None, screen_dc);

    if set_black == 0
        || set_white == 0
        || !draw_black
        || !draw_white
        || get_black != dim
        || get_white != dim
    {
        return None;
    }

    let count = (dim * dim) as usize;
    let mut pixels = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * 4;
        let (bb, bg, br) = (
            on_black[o] as i32,
            on_black[o + 1] as i32,
            on_black[o + 2] as i32,
        );
        let (wb, wg, wr) = (
            on_white[o] as i32,
            on_white[o + 1] as i32,
            on_white[o + 2] as i32,
        );

        // Classic Windows XOR/inverted pixel (e.g. I-beam cursor): on_black is bright, on_white is dark
        if bb > wb + 32 || bg > wg + 32 || br > wr + 32 {
            pixels.push([0, 0, 0, 255, 1]);
        } else {
            let db = (wb - bb).clamp(0, 255);
            let dg = (wg - bg).clamp(0, 255);
            let dr = (wr - br).clamp(0, 255);
            let alpha = (255 - ((db + dg + dr) / 3)).clamp(0, 255) as u8;
            pixels.push([bb as u8, bg as u8, br as u8, alpha, 0]);
        }
    }

    Some(CachedCursorSprite {
        dim,
        hot_x,
        hot_y,
        pixels,
    })
}

/// Zero-GDI hot-path mouse cursor compositor in native BGRA:
/// Caches each unique cursor shape (`HCURSOR`) once and alpha-blends it in pure CPU (~0.01ms)
/// with ZERO per-frame `GetDC(None)`, `GetIconInfo`, or `CreateCompatibleBitmap` Win32k locks!
#[cfg(windows)]
pub(super) fn overlay_live_cursor_bgra(
    bgra: &mut [u8],
    width: u32,
    height: u32,
    phys_w: u32,
    phys_h: u32,
) {
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, HORZRES, VERTRES};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};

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

        let icon_scale = (width as f32 / phys_w as f32).clamp(0.5, 1.5);
        let cursor_dim = (32.0 * icon_scale).round().clamp(16.0, 48.0) as i32;
        let key = (ci.hCursor.0 as usize, cursor_dim);

        CURSOR_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache
                .denom_updated
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
            {
                let screen_dc = GetDC(None);
                if !screen_dc.is_invalid() {
                    let lw = GetDeviceCaps(screen_dc, HORZRES);
                    let lh = GetDeviceCaps(screen_dc, VERTRES);
                    let _ = ReleaseDC(None, screen_dc);
                    cache.denom_w = if lw > 0 { lw as f32 } else { phys_w as f32 };
                    cache.denom_h = if lh > 0 { lh as f32 } else { phys_h as f32 };
                } else {
                    cache.denom_w = phys_w as f32;
                    cache.denom_h = phys_h as f32;
                }
                cache.denom_updated = Some(Instant::now());
            }

            if !cache.entries.contains_key(&key) {
                if cache.entries.len() >= 32 {
                    cache.entries.clear();
                }
                if let Some(sprite) = render_cursor_sprite(ci.hCursor, cursor_dim) {
                    cache.entries.insert(key, sprite);
                }
            }

            let Some(sprite) = cache.entries.get(&key) else {
                return;
            };

            let scale_x = width as f32 / cache.denom_w.max(1.0);
            let scale_y = height as f32 / cache.denom_h.max(1.0);
            let draw_x = (ci.ptScreenPos.x as f32 * scale_x - sprite.hot_x).round() as i32;
            let draw_y = (ci.ptScreenPos.y as f32 * scale_y - sprite.hot_y).round() as i32;

            let dim = sprite.dim;
            let fw = width as i32;
            let fh = height as i32;
            let stride = width as usize;

            let sy0 = (-draw_y).max(0);
            let sx0 = (-draw_x).max(0);
            let sy1 = (fh - draw_y).min(dim);
            let sx1 = (fw - draw_x).min(dim);
            if sy1 <= sy0 || sx1 <= sx0 {
                return;
            }

            for sy in sy0..sy1 {
                let dy = (draw_y + sy) as usize;
                let s_row = (sy * dim) as usize;
                let d_row = dy * stride;
                for sx in sx0..sx1 {
                    let px = sprite.pixels[s_row + sx as usize];
                    let alpha = px[3];
                    if alpha == 0 {
                        continue;
                    }
                    let d_idx = (d_row + (draw_x + sx) as usize) * 4;
                    if px[4] != 0 {
                        // XOR invert for crisp text I-beam visibility on light & dark surfaces
                        bgra[d_idx] = 255 - bgra[d_idx];
                        bgra[d_idx + 1] = 255 - bgra[d_idx + 1];
                        bgra[d_idx + 2] = 255 - bgra[d_idx + 2];
                        bgra[d_idx + 3] = 255;
                    } else if alpha == 255 {
                        bgra[d_idx] = px[0];
                        bgra[d_idx + 1] = px[1];
                        bgra[d_idx + 2] = px[2];
                        bgra[d_idx + 3] = 255;
                    } else {
                        let inv_a = (255 - alpha) as u32;
                        bgra[d_idx] =
                            (px[0] as u32 + ((bgra[d_idx] as u32 * inv_a) >> 8)).min(255) as u8;
                        bgra[d_idx + 1] =
                            (px[1] as u32 + ((bgra[d_idx + 1] as u32 * inv_a) >> 8)).min(255) as u8;
                        bgra[d_idx + 2] =
                            (px[2] as u32 + ((bgra[d_idx + 2] as u32 * inv_a) >> 8)).min(255) as u8;
                        bgra[d_idx + 3] = 255;
                    }
                }
            }
        });
    }
}

#[cfg(not(windows))]
pub(super) fn overlay_live_cursor_bgra(
    _bgra: &mut [u8],
    _width: u32,
    _height: u32,
    _phys_w: u32,
    _phys_h: u32,
) {
}
