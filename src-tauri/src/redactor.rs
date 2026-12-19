use crate::models::{CoverStyle, RedactionMode, WindowRect};
use std::time::{Duration, Instant};

thread_local! {
    static BLUR_SCRATCH: std::cell::RefCell<(Vec<u8>, Vec<u8>)> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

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

/// Tracks uncovered desktop pixels per-coordinate so `Hide` (Stealth) and `Safe Screen`
/// self-capture prevention can restore genuine background pixels even when other windows are open.
#[derive(Debug, Clone, Default)]
pub struct CleanBackground {
    pub rgba: Vec<u8>,
    pub known: Vec<bool>,
    pub width: u32,
    pub height: u32,
    pub is_bgra: bool,
    pub all_known: bool,
    pub last_update: Option<Instant>,
}

impl CleanBackground {
    pub fn new_bgra() -> Self {
        Self {
            is_bgra: true,
            ..Self::default()
        }
    }

    /// Resets cached background pixels so newly hidden windows can never leak stale pixels
    /// captured while they were previously visible.
    pub fn reset(&mut self) {
        self.rgba.clear();
        self.known.clear();
        self.width = 0;
        self.height = 0;
        self.all_known = false;
        self.last_update = None;
    }

    /// Throttled variant for the 120 FPS capture loop: initializes immediately on first frame
    /// or resolution change, then refreshes uncovered pixels at 4 Hz (every 250ms) instead of
    /// copying 3.7 MB on every single 8.3ms frame.
    pub fn update_outside_rects_throttled(
        &mut self,
        frame_pixels: &[u8],
        width: u32,
        height: u32,
        excluded: &[WindowRect],
    ) {
        let same_size =
            self.width == width && self.height == height && self.rgba.len() == frame_pixels.len();
        let throttle = if self.all_known {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(80)
        };
        if same_size && self.last_update.is_some_and(|t| t.elapsed() < throttle) {
            return;
        }
        self.update_outside_rects(frame_pixels, width, height, excluded);
    }

    pub fn update_outside_rects(
        &mut self,
        frame_rgba: &[u8],
        width: u32,
        height: u32,
        excluded: &[WindowRect],
    ) {
        let pixel_count = (width as usize) * (height as usize);
        if frame_rgba.len() != pixel_count * 4 {
            return;
        }

        if self.width != width || self.height != height || self.rgba.len() != frame_rgba.len() {
            self.width = width;
            self.height = height;
            let wallpaper = if width >= 320 && height >= 200 {
                if self.is_bgra {
                    crate::win32_apps::load_desktop_wallpaper_bgra(width, height)
                } else {
                    crate::win32_apps::load_desktop_wallpaper_rgba(width, height)
                }
            } else {
                None
            };
            if let Some(wallpaper) = wallpaper {
                if wallpaper.len() == frame_rgba.len() {
                    self.rgba = wallpaper;
                    self.known = vec![true; pixel_count];
                    self.all_known = true;
                } else {
                    self.rgba = vec![0u8; frame_rgba.len()];
                    self.known = vec![false; pixel_count];
                    self.all_known = false;
                }
            } else {
                self.rgba = vec![0u8; frame_rgba.len()];
                self.known = vec![false; pixel_count];
                self.all_known = false;
            }
        }

        let clamped: Vec<(usize, usize, usize, usize)> = excluded
            .iter()
            .filter_map(|&r| clamp_rect(r, width, height))
            .collect();

        if clamped.is_empty() {
            self.rgba.copy_from_slice(frame_rgba);
            if !self.all_known {
                self.known.fill(true);
                self.all_known = true;
            }
            self.last_update = Some(Instant::now());
            return;
        }

        let stride = width as usize;
        for y in 0..(height as usize) {
            // Fast row-level filter: collect only X intervals intersecting row `y`
            let mut x = 0usize;
            while x < stride {
                if let Some(&(_, _, ex1, _)) = clamped
                    .iter()
                    .find(|&&(ex0, ey0, ex1, ey1)| y >= ey0 && y < ey1 && x >= ex0 && x < ex1)
                {
                    x = ex1;
                    continue;
                }

                // Find how far this uncovered span runs along row `y`
                let next_excluded_x = clamped
                    .iter()
                    .filter(|&&(ex0, ey0, _, ey1)| y >= ey0 && y < ey1 && ex0 > x)
                    .map(|&(ex0, _, _, _)| ex0)
                    .min()
                    .unwrap_or(stride);

                let px_start = y * stride + x;
                let px_end = y * stride + next_excluded_x;
                self.rgba[px_start * 4..px_end * 4]
                    .copy_from_slice(&frame_rgba[px_start * 4..px_end * 4]);
                if !self.all_known {
                    self.known[px_start..px_end].fill(true);
                }

                x = next_excluded_x;
            }
        }
        self.last_update = Some(Instant::now());
    }

    pub fn restore_rect(&self, rgba: &mut [u8], width: u32, height: u32, rect: WindowRect) {
        let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
            return;
        };

        if self.width != width
            || self.height != height
            || self.rgba.len() != rgba.len()
            || self.known.len() != (width as usize) * (height as usize)
        {
            apply_cover(rgba, width, height, rect);
            return;
        }

        let stride = width as usize;
        // Fast SIMD scanline memcpy when every pixel is backed by wallpaper/desktop snapshot
        if self.all_known {
            for y in y0..y1 {
                let row_start = (y * stride + x0) * 4;
                let row_end = (y * stride + x1) * 4;
                rgba[row_start..row_end].copy_from_slice(&self.rgba[row_start..row_end]);
            }
            return;
        }

        let (border_px, fill_px) = if self.is_bgra {
            ([64u8, 48, 43, 255], [27u8, 21, 19, 255])
        } else {
            ([43u8, 48, 64, 255], [19u8, 21, 27, 255])
        };

        for y in y0..y1 {
            let is_border_y = y < y0 + 2 || y + 2 >= y1;
            for x in x0..x1 {
                let p_idx = y * stride + x;
                let b_idx = p_idx * 4;
                if self.known[p_idx] {
                    rgba[b_idx..b_idx + 4].copy_from_slice(&self.rgba[b_idx..b_idx + 4]);
                } else {
                    let is_border = is_border_y || x < x0 + 2 || x + 2 >= x1;
                    rgba[b_idx..b_idx + 4].copy_from_slice(if is_border {
                        &border_px
                    } else {
                        &fill_px
                    });
                }
            }
        }
    }
}

/// Subtracts `occluder` from `target`, returning 0..=4 non-overlapping rectangles
/// representing the portions of `target` not covered by `occluder`.
pub fn subtract_rect(target: WindowRect, occluder: WindowRect) -> Vec<WindowRect> {
    let tx0 = target.x;
    let ty0 = target.y;
    let tx1 = target.x + target.width;
    let ty1 = target.y + target.height;

    let ox0 = occluder.x;
    let oy0 = occluder.y;
    let ox1 = occluder.x + occluder.width;
    let oy1 = occluder.y + occluder.height;

    let ix0 = tx0.max(ox0);
    let iy0 = ty0.max(oy0);
    let ix1 = tx1.min(ox1);
    let iy1 = ty1.min(oy1);

    // No overlap
    if ix1 <= ix0 || iy1 <= iy0 {
        return vec![target];
    }

    let mut pieces = Vec::with_capacity(4);
    // Top strip
    if iy0 > ty0 {
        pieces.push(WindowRect {
            x: tx0,
            y: ty0,
            width: tx1 - tx0,
            height: iy0 - ty0,
        });
    }
    // Bottom strip
    if ty1 > iy1 {
        pieces.push(WindowRect {
            x: tx0,
            y: iy1,
            width: tx1 - tx0,
            height: ty1 - iy1,
        });
    }
    // Left middle strip
    if ix0 > tx0 {
        pieces.push(WindowRect {
            x: tx0,
            y: iy0,
            width: ix0 - tx0,
            height: iy1 - iy0,
        });
    }
    // Right middle strip
    if tx1 > ix1 {
        pieces.push(WindowRect {
            x: ix1,
            y: iy0,
            width: tx1 - ix1,
            height: iy1 - iy0,
        });
    }
    pieces
}

/// Computes the visible sub-rectangles of `target` after subtracting all higher-Z-order `occluders`.
pub fn compute_visible_rects(target: WindowRect, occluders: &[WindowRect]) -> Vec<WindowRect> {
    if !target.is_valid() {
        return Vec::new();
    }
    let mut regions = vec![target];
    for &occ in occluders {
        if !occ.is_valid() || regions.is_empty() {
            continue;
        }
        let mut next = Vec::with_capacity(regions.len());
        for r in regions {
            next.extend(subtract_rect(r, occ));
        }
        regions = next;
    }
    regions
}

/// Applies an instant full-frame pure black screen (`#000000`).
pub fn apply_blackout(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        *px = [0, 0, 0, 255];
    }
}

/// Paints a pure solid black screen (`#000000`) over the sensitive window rectangle.
pub fn apply_cover(rgba: &mut [u8], width: u32, height: u32, rect: WindowRect) {
    let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
        return;
    };
    let stride = width as usize;

    for y in y0..y1 {
        let row_start = (y * stride + x0) * 4;
        let row_end = (y * stride + x1) * 4;
        for px in rgba[row_start..row_end].as_chunks_mut::<4>().0 {
            *px = [0, 0, 0, 255];
        }
    }
}

/// Native-BGRA variant of `apply_cover_with_style` for the zero-swizzle 120 FPS pipeline.
pub fn apply_cover_with_style_bgra(
    bgra: &mut [u8],
    width: u32,
    height: u32,
    rect: WindowRect,
    style: CoverStyle,
) {
    apply_cover_with_style_inner(bgra, width, height, rect, style, true);
}

/// Applies the selected `CoverStyle` (`Solid`, `Frosted`, or `Paused`) over a protected rectangle.
pub fn apply_cover_with_style(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    rect: WindowRect,
    style: CoverStyle,
) {
    apply_cover_with_style_inner(rgba, width, height, rect, style, false);
}

fn apply_cover_with_style_inner(
    buf: &mut [u8],
    width: u32,
    height: u32,
    rect: WindowRect,
    style: CoverStyle,
    is_bgra: bool,
) {
    let color = |r: u8, g: u8, b: u8| -> [u8; 4] {
        if is_bgra {
            [b, g, r, 255]
        } else {
            [r, g, b, 255]
        }
    };
    match style {
        CoverStyle::Solid => apply_cover(buf, width, height, rect),
        CoverStyle::Frosted => {
            let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
                return;
            };
            // Heavy fast pyramid blur + dark frosted graphite tint + 1px quiet hairline border
            apply_blur(buf, width, height, rect, 28);
            let border = color(44, 48, 56);
            let tint = color(16, 18, 22);
            let stride = width as usize;
            for y in y0..y1 {
                let border_y = y == y0 || y + 1 == y1;
                for x in x0..x1 {
                    let idx = (y * stride + x) * 4;
                    if border_y || x == x0 || x + 1 == x1 {
                        buf[idx..idx + 4].copy_from_slice(&border);
                    } else {
                        // Blend 64% dark frosted surface (#101216) over deeply blurred image
                        buf[idx] = ((buf[idx] as u32 * 92 + tint[0] as u32 * 164) >> 8) as u8;
                        buf[idx + 1] =
                            ((buf[idx + 1] as u32 * 92 + tint[1] as u32 * 164) >> 8) as u8;
                        buf[idx + 2] =
                            ((buf[idx + 2] as u32 * 92 + tint[2] as u32 * 164) >> 8) as u8;
                        buf[idx + 3] = 255;
                    }
                }
            }
        }
        CoverStyle::Paused => {
            let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
                return;
            };
            let border = color(38, 42, 50);
            let bar_col = color(212, 216, 224);
            let ring_col = color(74, 80, 92);
            let bg_col = color(17, 19, 23);
            let stride = width as usize;
            let rw = x1 - x0;
            let rh = y1 - y0;
            let cx = x0 + rw / 2;
            let cy = y0 + rh / 2;
            let badge_r = (rw.min(rh) / 10).clamp(14, 28) as isize;
            let r_outer_sq = badge_r * badge_r;
            let r_inner_sq = (badge_r - 2).max(1) * (badge_r - 2).max(1);
            let bar_h = (badge_r * 45 / 100).max(5);
            let bar_w = (badge_r / 5).max(2);
            let bar_gap = (badge_r / 4).max(3);

            for y in y0..y1 {
                let border_y = y == y0 || y + 1 == y1;
                let dy = y as isize - cy as isize;
                for x in x0..x1 {
                    let idx = (y * stride + x) * 4;
                    if border_y || x == x0 || x + 1 == x1 {
                        buf[idx..idx + 4].copy_from_slice(&border);
                        continue;
                    }

                    let dx = x as isize - cx as isize;
                    let d2 = dx * dx + dy * dy;
                    let in_ring = rw >= 80 && rh >= 60 && d2 <= r_outer_sq && d2 >= r_inner_sq;
                    let in_bars = rw >= 80
                        && rh >= 60
                        && dy.abs() <= bar_h
                        && ((dx >= -bar_gap - bar_w && dx <= -bar_gap)
                            || (dx >= bar_gap && dx <= bar_gap + bar_w));

                    if in_bars {
                        buf[idx..idx + 4].copy_from_slice(&bar_col);
                    } else if in_ring {
                        buf[idx..idx + 4].copy_from_slice(&ring_col);
                    } else {
                        buf[idx..idx + 4].copy_from_slice(&bg_col);
                    }
                }
            }
        }
    }
}

/// O(1) per-pixel sliding-window separable box blur.
/// For desktop app windows (`>= 48x48` and `radius >= 6`), downsamples 4× into a compact pyramid
/// buffer (16× fewer pixels), runs 2 sliding-window passes, and bilinearly upsamples back —
/// delivering deep Gaussian-grade privacy blur in ~1ms instead of ~15ms!
pub fn apply_blur(rgba: &mut [u8], width: u32, height: u32, rect: WindowRect, radius: usize) {
    let Some((x0, y0, x1, y1)) = clamp_rect(rect, width, height) else {
        return;
    };
    if radius == 0 {
        return;
    }

    let rw = x1 - x0;
    let rh = y1 - y0;
    if rw == 0 || rh == 0 {
        return;
    }

    let stride = width as usize;

    // Fast 4× downsampled pyramid blur for real application window rectangles
    if rw >= 48 && rh >= 48 && radius >= 6 {
        let sw = (rw / 4).max(2);
        let sh = (rh / 4).max(2);
        let needed = sw * sh * 4;
        BLUR_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let (small, tmp) = &mut *scratch;
            if small.len() < needed {
                small.resize(needed, 0);
            }
            if tmp.len() < needed {
                tmp.resize(needed, 0);
            }
            let small = &mut small[..needed];
            let tmp = &mut tmp[..needed];

            // 4-tap box downsample from full rect into `sw x sh`
            for sy in 0..sh {
                let fy0 = y0 + (sy * 4).min(rh - 1);
                let fy1 = y0 + (sy * 4 + 2).min(rh - 1);
                for sx in 0..sw {
                    let fx0 = x0 + (sx * 4).min(rw - 1);
                    let fx1 = x0 + (sx * 4 + 2).min(rw - 1);
                    let i00 = (fy0 * stride + fx0) * 4;
                    let i10 = (fy0 * stride + fx1) * 4;
                    let i01 = (fy1 * stride + fx0) * 4;
                    let i11 = (fy1 * stride + fx1) * 4;
                    let dst = (sy * sw + sx) * 4;
                    small[dst] = ((rgba[i00] as u32
                        + rgba[i10] as u32
                        + rgba[i01] as u32
                        + rgba[i11] as u32)
                        >> 2) as u8;
                    small[dst + 1] = ((rgba[i00 + 1] as u32
                        + rgba[i10 + 1] as u32
                        + rgba[i01 + 1] as u32
                        + rgba[i11 + 1] as u32)
                        >> 2) as u8;
                    small[dst + 2] = ((rgba[i00 + 2] as u32
                        + rgba[i10 + 2] as u32
                        + rgba[i01 + 2] as u32
                        + rgba[i11 + 2] as u32)
                        >> 2) as u8;
                    small[dst + 3] = 255;
                }
            }

            let sr = (radius / 4).max(2);
            let sr_isize = sr as isize;
            let win = (2 * sr + 1) as u32;
            // Fixed-point reciprocal eliminates 3 integer divisions per pixel
            let inv_win = ((1u32 << 16) + win / 2) / win;
            let max_sx = (sw - 1) as isize;
            let max_sy = (sh - 1) as isize;

            for _pass in 0..2 {
                // Horizontal pass: small -> tmp
                for sy in 0..sh {
                    let row = sy * sw;
                    let mut sum = [0u32; 3];
                    for dx in -sr_isize..=sr_isize {
                        let cx = dx.clamp(0, max_sx) as usize;
                        let idx = (row + cx) * 4;
                        sum[0] += small[idx] as u32;
                        sum[1] += small[idx + 1] as u32;
                        sum[2] += small[idx + 2] as u32;
                    }
                    for sx in 0..sw {
                        let dst = (row + sx) * 4;
                        tmp[dst] = ((sum[0] * inv_win) >> 16).min(255) as u8;
                        tmp[dst + 1] = ((sum[1] * inv_win) >> 16).min(255) as u8;
                        tmp[dst + 2] = ((sum[2] * inv_win) >> 16).min(255) as u8;
                        tmp[dst + 3] = 255;

                        let rem = (sx as isize - sr_isize).clamp(0, max_sx) as usize;
                        let add = (sx as isize + sr_isize + 1).clamp(0, max_sx) as usize;
                        let r_idx = (row + rem) * 4;
                        let a_idx = (row + add) * 4;
                        sum[0] = sum[0] + small[a_idx] as u32 - small[r_idx] as u32;
                        sum[1] = sum[1] + small[a_idx + 1] as u32 - small[r_idx + 1] as u32;
                        sum[2] = sum[2] + small[a_idx + 2] as u32 - small[r_idx + 2] as u32;
                    }
                }
                // Vertical pass: tmp -> small
                for sx in 0..sw {
                    let mut sum = [0u32; 3];
                    for dy in -sr_isize..=sr_isize {
                        let cy = dy.clamp(0, max_sy) as usize;
                        let idx = (cy * sw + sx) * 4;
                        sum[0] += tmp[idx] as u32;
                        sum[1] += tmp[idx + 1] as u32;
                        sum[2] += tmp[idx + 2] as u32;
                    }
                    for sy in 0..sh {
                        let dst = (sy * sw + sx) * 4;
                        small[dst] = ((sum[0] * inv_win) >> 16).min(255) as u8;
                        small[dst + 1] = ((sum[1] * inv_win) >> 16).min(255) as u8;
                        small[dst + 2] = ((sum[2] * inv_win) >> 16).min(255) as u8;
                        small[dst + 3] = 255;

                        let rem = (sy as isize - sr_isize).clamp(0, max_sy) as usize;
                        let add = (sy as isize + sr_isize + 1).clamp(0, max_sy) as usize;
                        let r_idx = (rem * sw + sx) * 4;
                        let a_idx = (add * sw + sx) * 4;
                        sum[0] = sum[0] + tmp[a_idx] as u32 - tmp[r_idx] as u32;
                        sum[1] = sum[1] + tmp[a_idx + 1] as u32 - tmp[r_idx + 1] as u32;
                        sum[2] = sum[2] + tmp[a_idx + 2] as u32 - tmp[r_idx + 2] as u32;
                    }
                }
            }

            // Fixed-point bilinear upsample back into full rect (zero float math in inner loop)
            let x_step = (((sw - 1) << 8) / rw.max(1)).max(1);
            let y_step = (((sh - 1) << 8) / rh.max(1)).max(1);
            let sw_last = sw - 1;
            let sh_last = sh - 1;

            for ry in 0..rh {
                let fy = ry * y_step;
                let sy0 = (fy >> 8).min(sh_last);
                let sy1 = (sy0 + 1).min(sh_last);
                let wy1 = (fy & 0xFF) as u32;
                let wy0 = 256 - wy1;
                let row0 = sy0 * sw;
                let row1 = sy1 * sw;
                let dst_row = (y0 + ry) * stride + x0;

                let mut fx = 0usize;
                for rx in 0..rw {
                    let sx0 = (fx >> 8).min(sw_last);
                    let sx1 = (sx0 + 1).min(sw_last);
                    let wx1 = (fx & 0xFF) as u32;
                    let wx0 = 256 - wx1;
                    fx += x_step;

                    let w00 = wx0 * wy0;
                    let w10 = wx1 * wy0;
                    let w01 = wx0 * wy1;
                    let w11 = wx1 * wy1;

                    let p00 = (row0 + sx0) * 4;
                    let p10 = (row0 + sx1) * 4;
                    let p01 = (row1 + sx0) * 4;
                    let p11 = (row1 + sx1) * 4;
                    let dst = (dst_row + rx) * 4;

                    rgba[dst] = ((small[p00] as u32 * w00
                        + small[p10] as u32 * w10
                        + small[p01] as u32 * w01
                        + small[p11] as u32 * w11)
                        >> 16) as u8;
                    rgba[dst + 1] = ((small[p00 + 1] as u32 * w00
                        + small[p10 + 1] as u32 * w10
                        + small[p01 + 1] as u32 * w01
                        + small[p11 + 1] as u32 * w11)
                        >> 16) as u8;
                    rgba[dst + 2] = ((small[p00 + 2] as u32 * w00
                        + small[p10 + 2] as u32 * w10
                        + small[p01 + 2] as u32 * w01
                        + small[p11 + 2] as u32 * w11)
                        >> 16) as u8;
                    rgba[dst + 3] = 255;
                }
            }
        });
        return;
    }

    let mut temp = vec![0u8; rw * rh * 4];
    let r_isize = radius as isize;
    let win_size = (2 * radius + 1) as u32;

    for _pass in 0..3 {
        // Horizontal O(1) sliding sum: rgba -> temp
        let max_x = (rw - 1) as isize;
        for ry in 0..rh {
            let row_base = (y0 + ry) * stride + x0;
            let mut sum = [0u32; 4];

            for k in -r_isize..=r_isize {
                let sx = k.clamp(0, max_x) as usize;
                let idx = (row_base + sx) * 4;
                sum[0] += rgba[idx] as u32;
                sum[1] += rgba[idx + 1] as u32;
                sum[2] += rgba[idx + 2] as u32;
                sum[3] += rgba[idx + 3] as u32;
            }

            for rx in 0..rw {
                let out = (ry * rw + rx) * 4;
                temp[out] = (sum[0] / win_size) as u8;
                temp[out + 1] = (sum[1] / win_size) as u8;
                temp[out + 2] = (sum[2] / win_size) as u8;
                temp[out + 3] = (sum[3] / win_size) as u8;

                let out_x = (rx as isize - r_isize).clamp(0, max_x) as usize;
                let in_x = (rx as isize + r_isize + 1).clamp(0, max_x) as usize;
                let out_idx = (row_base + out_x) * 4;
                let in_idx = (row_base + in_x) * 4;

                sum[0] = sum[0] + rgba[in_idx] as u32 - rgba[out_idx] as u32;
                sum[1] = sum[1] + rgba[in_idx + 1] as u32 - rgba[out_idx + 1] as u32;
                sum[2] = sum[2] + rgba[in_idx + 2] as u32 - rgba[out_idx + 2] as u32;
                sum[3] = sum[3] + rgba[in_idx + 3] as u32 - rgba[out_idx + 3] as u32;
            }
        }

        // Vertical O(1) sliding sum: temp -> rgba
        let max_y = (rh - 1) as isize;
        for rx in 0..rw {
            let mut sum = [0u32; 4];

            for k in -r_isize..=r_isize {
                let sy = k.clamp(0, max_y) as usize;
                let idx = (sy * rw + rx) * 4;
                sum[0] += temp[idx] as u32;
                sum[1] += temp[idx + 1] as u32;
                sum[2] += temp[idx + 2] as u32;
                sum[3] += temp[idx + 3] as u32;
            }

            let dst_x = x0 + rx;
            for ry in 0..rh {
                let out = ((y0 + ry) * stride + dst_x) * 4;
                rgba[out] = (sum[0] / win_size) as u8;
                rgba[out + 1] = (sum[1] / win_size) as u8;
                rgba[out + 2] = (sum[2] / win_size) as u8;
                rgba[out + 3] = (sum[3] / win_size) as u8;

                let out_y = (ry as isize - r_isize).clamp(0, max_y) as usize;
                let in_y = (ry as isize + r_isize + 1).clamp(0, max_y) as usize;
                let out_idx = (out_y * rw + rx) * 4;
                let in_idx = (in_y * rw + rx) * 4;

                sum[0] = sum[0] + temp[in_idx] as u32 - temp[out_idx] as u32;
                sum[1] = sum[1] + temp[in_idx + 1] as u32 - temp[out_idx + 1] as u32;
                sum[2] = sum[2] + temp[in_idx + 2] as u32 - temp[out_idx + 2] as u32;
                sum[3] = sum[3] + temp[in_idx + 3] as u32 - temp[out_idx + 3] as u32;
            }
        }
    }
}

/// Legacy slice helper preserved for compatibility and direct buffer tests.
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
    clean_bg: &CleanBackground,
    width: u32,
    height: u32,
    rect: WindowRect,
    mode: RedactionMode,
) {
    match mode {
        RedactionMode::Blur => apply_blur(rgba, width, height, rect, 18),
        RedactionMode::Cover => apply_cover(rgba, width, height, rect),
        RedactionMode::Hide => clean_bg.restore_rect(rgba, width, height, rect),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_background_updates_only_outside_excluded_rects() {
        let mut bg = CleanBackground::default();
        let frame1 = vec![50u8; 4 * 4 * 4];
        let excluded = vec![WindowRect {
            x: 2,
            y: 0,
            width: 2,
            height: 2,
        }];
        bg.update_outside_rects(&frame1, 4, 4, &excluded);

        assert!(bg.known[0]);
        assert!(!bg.known[2]);
    }

    #[test]
    fn test_apply_blur_smooths_sharp_contrast() {
        let mut buf = vec![0u8; 12 * 12 * 4];
        // Right half bright white, left half black
        for y in 0..12 {
            for x in 6..12 {
                let idx = (y * 12 + x) * 4;
                buf[idx] = 255;
                buf[idx + 1] = 255;
                buf[idx + 2] = 255;
                buf[idx + 3] = 255;
            }
        }
        let rect = WindowRect {
            x: 0,
            y: 0,
            width: 12,
            height: 12,
        };
        apply_blur(&mut buf, 12, 12, rect, 3);
        let boundary = (6 * 12 + 5) * 4;
        assert!(buf[boundary] > 40 && buf[boundary] < 215);
    }

    #[test]
    fn test_apply_blur_fast_downsampled_smooths_large_rect() {
        let w = 160u32;
        let h = 120u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in (w / 2)..w {
                let idx = ((y * w + x) * 4) as usize;
                buf[idx] = 255;
                buf[idx + 1] = 255;
                buf[idx + 2] = 255;
                buf[idx + 3] = 255;
            }
        }
        let rect = WindowRect {
            x: 0,
            y: 0,
            width: w as i32,
            height: h as i32,
        };
        apply_blur(&mut buf, w, h, rect, 18);
        let boundary = ((60 * w + 79) * 4) as usize;
        assert!(buf[boundary] > 40 && buf[boundary] < 215);
    }

    #[test]
    fn test_apply_blackout_sets_pure_black() {
        let mut buf = vec![255u8; 4 * 4];
        apply_blackout(&mut buf);
        assert_eq!(&buf[0..4], &[0, 0, 0, 255]);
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
        assert_eq!(&buf[0..4], &[255, 255, 255, 255]);
        let center = (5 * 10 + 5) * 4;
        assert_eq!(&buf[center..center + 4], &[0, 0, 0, 255]);
    }

    #[test]
    fn test_apply_cover_with_frosted_and_paused_styles() {
        let rect = WindowRect {
            x: 0,
            y: 0,
            width: 120,
            height: 90,
        };
        let mut frosted = vec![240u8; 120 * 90 * 4];
        apply_cover_with_style(&mut frosted, 120, 90, rect, CoverStyle::Frosted);
        // Border should be subtle hairline and interior dimmed frosted (not pure white, not pure black)
        assert_eq!(&frosted[0..3], &[44, 48, 56]);
        let mid = (45 * 120 + 60) * 4;
        assert!(frosted[mid] > 20 && frosted[mid] < 140);

        let mut paused = vec![240u8; 120 * 90 * 4];
        apply_cover_with_style(&mut paused, 120, 90, rect, CoverStyle::Paused);
        let corner_bg = (5 * 120 + 5) * 4;
        assert_eq!(&paused[corner_bg..corner_bg + 3], &[17, 19, 23]);

        // Native BGRA variant must match exact R<->B swapped constants
        let mut paused_bgra = vec![240u8; 120 * 90 * 4];
        apply_cover_with_style_bgra(&mut paused_bgra, 120, 90, rect, CoverStyle::Paused);
        assert_eq!(&paused_bgra[corner_bg..corner_bg + 3], &[23, 19, 17]);
    }

    #[test]
    fn test_compute_visible_rects_handles_full_and_partial_occlusion() {
        let behind = WindowRect {
            x: 10,
            y: 10,
            width: 100,
            height: 100,
        };
        let full_front = WindowRect {
            x: 0,
            y: 0,
            width: 200,
            height: 200,
        };
        assert!(compute_visible_rects(behind, &[full_front]).is_empty());

        let left_front = WindowRect {
            x: 0,
            y: 0,
            width: 60,
            height: 200,
        };
        let remaining = compute_visible_rects(behind, &[left_front]);
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            remaining[0],
            WindowRect {
                x: 60,
                y: 10,
                width: 50,
                height: 100
            }
        );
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

    #[test]
    fn test_clean_background_throttles_when_unknown_and_respects_bgra_fallback() {
        let mut bg = CleanBackground::new_bgra();
        let excluded = [WindowRect {
            x: 0,
            y: 0,
            width: 8,
            height: 8,
        }];
        let frame1 = vec![10u8; 8 * 8 * 4];
        bg.update_outside_rects_throttled(&frame1, 8, 8, &excluded);
        assert!(!bg.all_known);
        let first_ts = bg.last_update.expect("last_update set");

        // Immediate second call while !all_known must be throttled
        let frame2 = vec![99u8; 8 * 8 * 4];
        bg.update_outside_rects_throttled(&frame2, 8, 8, &excluded);
        assert_eq!(bg.last_update, Some(first_ts));

        // Unknown pixel fallback in BGRA mode must write B=64, G=48, R=43, A=255 for border
        // and B=27, G=21, R=19, A=255 for interior
        let mut out = vec![0u8; 8 * 8 * 4];
        bg.restore_rect(&mut out, 8, 8, excluded[0]);
        assert_eq!(&out[0..4], &[64, 48, 43, 255]);
        let center = (4 * 8 + 4) * 4;
        assert_eq!(&out[center..center + 4], &[27, 21, 19, 255]);
    }
}
