use crate::models::{RedactionMode, WindowRect};

fn clamp_rect(rect: WindowRect, width: u32, height: u32) -> Option<(usize, usize, usize, usize)> {
    let x0 = rect.x.max(0) as usize;
    let y0 = rect.y.max(0) as usize;
    let x1 = (rect.x + rect.width).min(width as i32).max(0) as usize;
    let y1 = (rect.y + rect.height).min(height as i32).max(0) as usize;

    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0, y0, x1, y1))
}

/// Applies an instant full-frame matte blackout (`#0B0D14`).
pub fn apply_blackout(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        px[0] = 11;
        px[1] = 13;
        px[2] = 20;
        px[3] = 255;
    }
}

/// Draws a quiet dark matte cover panel (`#13151B`) with a 2px subtle border (`#2B3040`)
/// over the sensitive window rectangle.
pub fn apply_cover(rgba: &mut [u8], width: u32, height: u32, rect: WindowRect) {
    let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
        return;
    };
    let stride = width as usize;

    for y in y0..y1 {
        let is_border_y = y < y0 + 2 || y + 2 >= y1;
        for x in x0..x1 {
            let is_border = is_border_y || x < x0 + 2 || x + 2 >= x1;
            let idx = (y * stride + x) * 4;
            if is_border {
                rgba[idx] = 43;
                rgba[idx + 1] = 48;
                rgba[idx + 2] = 64;
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = 19;
                rgba[idx + 1] = 21;
                rgba[idx + 2] = 27;
                rgba[idx + 3] = 255;
            }
        }
    }
}

/// Fast separable box blur (two passes for smooth Gaussian-like privacy blur)
/// restricted to `rect`.
pub fn apply_blur(rgba: &mut [u8], width: u32, height: u32, rect: WindowRect, radius: usize) {
    let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
        return;
    };
    if radius == 0 {
        return;
    }

    let rw = x1 - x0;
    let rh = y1 - y0;
    let stride = width as usize;
    let mut temp = vec![0u8; rw * rh * 4];

    for _pass in 0..2 {
        // Horizontal pass: rgba -> temp
        for ry in 0..rh {
            let y = y0 + ry;
            for rx in 0..rw {
                let mut sum = [0u32; 4];
                let start = rx.saturating_sub(radius);
                let end = (rx + radius).min(rw - 1);
                let count = (end - start + 1) as u32;
                for sx in start..=end {
                    let idx = (y * stride + (x0 + sx)) * 4;
                    sum[0] += rgba[idx] as u32;
                    sum[1] += rgba[idx + 1] as u32;
                    sum[2] += rgba[idx + 2] as u32;
                    sum[3] += rgba[idx + 3] as u32;
                }
                let out = (ry * rw + rx) * 4;
                temp[out] = (sum[0] / count) as u8;
                temp[out + 1] = (sum[1] / count) as u8;
                temp[out + 2] = (sum[2] / count) as u8;
                temp[out + 3] = (sum[3] / count) as u8;
            }
        }

        // Vertical pass: temp -> rgba
        for rx in 0..rw {
            let x = x0 + rx;
            for ry in 0..rh {
                let mut sum = [0u32; 4];
                let start = ry.saturating_sub(radius);
                let end = (ry + radius).min(rh - 1);
                let count = (end - start + 1) as u32;
                for sy in start..=end {
                    let idx = (sy * rw + rx) * 4;
                    sum[0] += temp[idx] as u32;
                    sum[1] += temp[idx + 1] as u32;
                    sum[2] += temp[idx + 2] as u32;
                    sum[3] += temp[idx + 3] as u32;
                }
                let out = ((y0 + ry) * stride + x) * 4;
                rgba[out] = (sum[0] / count) as u8;
                rgba[out + 1] = (sum[1] / count) as u8;
                rgba[out + 2] = (sum[2] / count) as u8;
                rgba[out + 3] = (sum[3] / count) as u8;
            }
        }
    }
}

/// Stealth hide: restores cached clean desktop pixels behind the hidden window when available,
/// falling back to a quiet dark canvas fill when no background snapshot exists yet.
pub fn apply_stealth_hide(
    rgba: &mut [u8],
    clean_background: Option<&[u8]>,
    width: u32,
    height: u32,
    rect: WindowRect,
) {
    let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
        return;
    };
    let stride = width as usize;

    match clean_background {
        Some(bg) if bg.len() == rgba.len() => {
            for y in y0..y1 {
                let row_start = (y * stride + x0) * 4;
                let row_end = (y * stride + x1) * 4;
                rgba[row_start..row_end].copy_from_slice(&bg[row_start..row_end]);
            }
        }
        _ => apply_cover(rgba, width, height, rect),
    }
}

pub fn apply_redaction(
    rgba: &mut [u8],
    clean_background: Option<&[u8]>,
    width: u32,
    height: u32,
    rect: WindowRect,
    mode: RedactionMode,
) {
    match mode {
        RedactionMode::Blur => apply_blur(rgba, width, height, rect, 10),
        RedactionMode::Cover => apply_cover(rgba, width, height, rect),
        RedactionMode::Hide => apply_stealth_hide(rgba, clean_background, width, height, rect),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_blackout_sets_obsidian_color() {
        let mut buf = vec![255u8; 4 * 4];
        apply_blackout(&mut buf);
        assert_eq!(&buf[0..4], &[11, 13, 20, 255]);
    }

    #[test]
    fn test_apply_cover_paints_only_target_rect() {
        let mut buf = vec![255u8; 10 * 10 * 4];
        let rect = WindowRect {
            x: 2,
            y: 2,
            width: 6,
            height: 6,
        };
        apply_cover(&mut buf, 10, 10, rect);
        // Outside remains white
        assert_eq!(&buf[0..4], &[255, 255, 255, 255]);
        // Center pixel inside cover is matte dark
        let center = (5 * 10 + 5) * 4;
        assert_eq!(&buf[center..center + 4], &[19, 21, 27, 255]);
    }

    #[test]
    fn test_apply_stealth_hide_restores_clean_background() {
        let bg = vec![42u8; 8 * 8 * 4];
        let mut frame = vec![200u8; 8 * 8 * 4];
        let rect = WindowRect {
            x: 1,
            y: 1,
            width: 4,
            height: 4,
        };
        apply_stealth_hide(&mut frame, Some(&bg), 8, 8, rect);
        assert_eq!(&frame[0..4], &[200, 200, 200, 200]);
        let inside = (2 * 8 + 2) * 4;
        assert_eq!(&frame[inside..inside + 4], &[42, 42, 42, 42]);
    }
}
