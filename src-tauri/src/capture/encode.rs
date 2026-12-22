use crate::models::PreviewFrame;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;

pub fn encode_rgba_to_preview(
    rgba: &[u8],
    width: u32,
    height: u32,
    masked_regions: usize,
    latency_ms: f32,
) -> Option<PreviewFrame> {
    encode_pixels_to_preview_scaled(
        rgba,
        width,
        height,
        width,
        false,
        masked_regions,
        latency_ms,
    )
}

/// Fast on-demand preview encoder from an existing BGRA framebuffer (e.g. shared from the
/// D3D11 Safe Screen thread), downsampling directly to `max_width` (typically 640px for the
/// Broadcast Studio monitor) in a single pass for ~2ms encode latency.
pub fn encode_bgra_to_preview_scaled(
    bgra: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    masked_regions: usize,
    latency_ms: f32,
) -> Option<PreviewFrame> {
    encode_pixels_to_preview_scaled(
        bgra,
        width,
        height,
        max_width,
        true,
        masked_regions,
        latency_ms,
    )
}

/// Encodes a scaled BGRA preview into raw binary bytes prefixed with a 12-byte header
/// (`[masked_regions: u32 LE, latency_ms_x10: u32 LE, seq: u32 LE, jpeg_bytes...]`) so the studio
/// UI can draw directly onto a `<canvas>` at 60 FPS via `createImageBitmap(blob)` + `bitmap.close()`
/// with ZERO Base64 overhead, ZERO JSON escaping, ZERO Chromium `data:image/jpeg` memory cache
/// bloat, and zero work when `seq` hasn't changed!
pub fn encode_bgra_to_binary_preview(
    bgra: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    masked_regions: usize,
    latency_ms: f32,
    seq: u32,
) -> Option<Vec<u8>> {
    let (jpeg_bytes, _, _) = encode_pixels_to_jpeg_raw(bgra, width, height, max_width, true, 86)?;
    let mut out = Vec::with_capacity(12 + jpeg_bytes.len());
    out.extend_from_slice(&(masked_regions as u32).to_le_bytes());
    out.extend_from_slice(&((latency_ms.max(0.0) * 10.0).round() as u32).to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&jpeg_bytes);
    Some(out)
}

/// Fast fixed-point 2x2 bilinear downscaler from BGRA/RGBA into packed RGB8 so studio
/// previews keep crisp, anti-aliased text and icons instead of jagged nearest-neighbor pixels.
pub(crate) fn downsample_to_rgb_bilinear(
    pixels: &[u8],
    width: u32,
    height: u32,
    out_w: u32,
    out_h: u32,
    is_bgra: bool,
    rgb: &mut Vec<u8>,
) {
    let sw = width as usize;
    let sh = height as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;
    rgb.clear();
    rgb.reserve(ow * oh * 3);
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 || pixels.len() < sw * sh * 4 {
        return;
    }

    let (r_idx, g_idx, b_idx) = if is_bgra { (2, 1, 0) } else { (0, 1, 2) };
    let sw_last = sw - 1;
    let sh_last = sh - 1;
    // Center-aligned fixed-point 16.8 sampling for sharp bilinear filtering without drift.
    let x_step = (sw << 8) / ow;
    let y_step = (sh << 8) / oh;

    let mut x_coords: Vec<(usize, usize, u32, u32)> = Vec::with_capacity(ow);
    for dx in 0..ow {
        let fx = (dx * x_step + (x_step >> 1)).saturating_sub(128);
        let sx0 = (fx >> 8).min(sw_last);
        let sx1 = (sx0 + 1).min(sw_last);
        let wx1 = (fx & 0xFF) as u32;
        let wx0 = 256 - wx1;
        x_coords.push((sx0 * 4, sx1 * 4, wx0, wx1));
    }

    for dy in 0..oh {
        let fy = (dy * y_step + (y_step >> 1)).saturating_sub(128);
        let sy0 = (fy >> 8).min(sh_last);
        let sy1 = (sy0 + 1).min(sh_last);
        let wy1 = (fy & 0xFF) as u32;
        let wy0 = 256 - wy1;
        let row0 = &pixels[sy0 * sw * 4..(sy0 + 1) * sw * 4];
        let row1 = &pixels[sy1 * sw * 4..(sy1 + 1) * sw * 4];

        for &(x0, x1, wx0, wx1) in &x_coords {
            let w00 = wx0 * wy0;
            let w10 = wx1 * wy0;
            let w01 = wx0 * wy1;
            let w11 = wx1 * wy1;

            let r = (row0[x0 + r_idx] as u32 * w00
                + row0[x1 + r_idx] as u32 * w10
                + row1[x0 + r_idx] as u32 * w01
                + row1[x1 + r_idx] as u32 * w11
                + 32_768)
                >> 16;
            let g = (row0[x0 + g_idx] as u32 * w00
                + row0[x1 + g_idx] as u32 * w10
                + row1[x0 + g_idx] as u32 * w01
                + row1[x1 + g_idx] as u32 * w11
                + 32_768)
                >> 16;
            let b = (row0[x0 + b_idx] as u32 * w00
                + row0[x1 + b_idx] as u32 * w10
                + row1[x0 + b_idx] as u32 * w01
                + row1[x1 + b_idx] as u32 * w11
                + 32_768)
                >> 16;
            rgb.push(r.min(255) as u8);
            rgb.push(g.min(255) as u8);
            rgb.push(b.min(255) as u8);
        }
    }
}

fn encode_pixels_to_jpeg_raw(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    is_bgra: bool,
    quality: u8,
) -> Option<(Vec<u8>, u32, u32)> {
    use std::cell::RefCell;

    thread_local! {
        static RGB_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    if width == 0 || height == 0 || pixels.len() < (width as usize) * (height as usize) * 4 {
        return None;
    }

    let (out_w, out_h) = if max_width > 0 && width > max_width {
        let th = ((height as f32) * (max_width as f32 / width as f32))
            .round()
            .max(1.0) as u32;
        (max_width, th)
    } else {
        (width, height)
    };

    let needed_rgb = (out_w as usize) * (out_h as usize) * 3;
    RGB_SCRATCH.with(|rgb_cell| {
        let mut rgb = rgb_cell.borrow_mut();
        rgb.clear();
        rgb.reserve(needed_rgb);
        if out_w == width && out_h == height {
            if is_bgra {
                for px in pixels.as_chunks::<4>().0 {
                    rgb.push(px[2]);
                    rgb.push(px[1]);
                    rgb.push(px[0]);
                }
            } else {
                for px in pixels.as_chunks::<4>().0 {
                    rgb.push(px[0]);
                    rgb.push(px[1]);
                    rgb.push(px[2]);
                }
            }
        } else {
            downsample_to_rgb_bilinear(pixels, width, height, out_w, out_h, is_bgra, &mut rgb);
        }

        let mut jpeg_bytes = Vec::with_capacity(65_536);
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, quality);
        encoder
            .encode(&rgb, out_w, out_h, image::ExtendedColorType::Rgb8)
            .ok()?;
        Some((jpeg_bytes, out_w, out_h))
    })
}

pub(super) fn encode_pixels_to_preview_scaled(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    is_bgra: bool,
    masked_regions: usize,
    latency_ms: f32,
) -> Option<PreviewFrame> {
    let (jpeg_bytes, out_w, out_h) =
        encode_pixels_to_jpeg_raw(pixels, width, height, max_width, is_bgra, 84)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    Some(PreviewFrame {
        data_url: format!("data:image/jpeg;base64,{encoded}"),
        width: out_w,
        height: out_h,
        masked_regions,
        latency_ms,
    })
}
