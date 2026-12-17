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
    let (jpeg_bytes, _, _) = encode_pixels_to_jpeg_raw(bgra, width, height, max_width, true, 70)?;
    let mut out = Vec::with_capacity(12 + jpeg_bytes.len());
    out.extend_from_slice(&(masked_regions as u32).to_le_bytes());
    out.extend_from_slice(&((latency_ms.max(0.0) * 10.0).round() as u32).to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&jpeg_bytes);
    Some(out)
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
        static X_OFFSETS_SCRATCH: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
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
            let sw = width as usize;
            let sh = height as usize;
            let ow = out_w as usize;
            let oh = out_h as usize;
            X_OFFSETS_SCRATCH.with(|x_cell| {
                let mut x_offsets = x_cell.borrow_mut();
                x_offsets.clear();
                x_offsets.extend((0..ow).map(|dx| ((dx * sw) / ow).min(sw - 1) * 4));
                if is_bgra {
                    for dy in 0..oh {
                        let sy = (dy * sh / oh).min(sh - 1);
                        let row_off = sy * sw * 4;
                        let srow = &pixels[row_off..row_off + sw * 4];
                        for &sx_off in x_offsets.iter() {
                            rgb.push(srow[sx_off + 2]);
                            rgb.push(srow[sx_off + 1]);
                            rgb.push(srow[sx_off]);
                        }
                    }
                } else {
                    for dy in 0..oh {
                        let sy = (dy * sh / oh).min(sh - 1);
                        let row_off = sy * sw * 4;
                        let srow = &pixels[row_off..row_off + sw * 4];
                        for &sx_off in x_offsets.iter() {
                            rgb.push(srow[sx_off]);
                            rgb.push(srow[sx_off + 1]);
                            rgb.push(srow[sx_off + 2]);
                        }
                    }
                }
            });
        }

        let mut jpeg_bytes = Vec::with_capacity(32_768);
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
        encode_pixels_to_jpeg_raw(pixels, width, height, max_width, is_bgra, 68)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    Some(PreviewFrame {
        data_url: format!("data:image/jpeg;base64,{encoded}"),
        width: out_w,
        height: out_h,
        masked_regions,
        latency_ms,
    })
}
