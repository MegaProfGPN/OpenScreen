use crate::models::{DetectedApp, PreviewFrame, ProtectionRule, RedactionMode, RuleCategory};
use crate::ocr::scan_rgba_for_secrets;
use crate::redactor::{apply_blackout, apply_blur, apply_redaction};
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::{imageops::FilterType, ImageBuffer, Rgba};
use std::time::Instant;

pub struct RawDesktopFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Captures the primary Windows desktop monitor locally into an RGBA buffer.
/// Because OpenScreen's main flyout sets `WDA_EXCLUDEFROMCAPTURE`, it is excluded automatically.
#[cfg(windows)]
pub fn capture_primary_desktop() -> Option<RawDesktopFrame> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return None;
        }

        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
        let old_obj = SelectObject(mem_dc, bitmap);

        let blt_ok = BitBlt(mem_dc, 0, 0, width, height, screen_dc, 0, 0, SRCCOPY).is_ok();

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        if blt_ok {
            GetDIBits(
                mem_dc,
                bitmap,
                0,
                height as u32,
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
            width: width as u32,
            height: height as u32,
        })
    }
}

#[cfg(not(windows))]
pub fn capture_primary_desktop() -> Option<RawDesktopFrame> {
    None
}

/// Captures, redacts active rules & local OCR hits, resizes to `max_width` for fast transport,
/// and returns a JPEG data URL suitable for both the PIP Mini-Monitor and Safe Screen window.
pub fn capture_and_redact_frame(
    rules: &[ProtectionRule],
    detected_apps: &[DetectedApp],
    clean_bg_cache: &mut Option<Vec<u8>>,
    live: bool,
    panic_blackout: bool,
    audience_view: bool,
    max_width: u32,
) -> Option<PreviewFrame> {
    let started = Instant::now();
    let mut frame = capture_primary_desktop()?;

    let mut masked_regions = 0usize;
    let mut ocr_hits = 0usize;

    if live && audience_view {
        if panic_blackout {
            apply_blackout(&mut frame.rgba);
            masked_regions = 1;
        } else {
            let mut matched: Vec<(&DetectedApp, RedactionMode)> = Vec::new();
            for app in detected_apps {
                for rule in rules {
                    if rule.matches_app(app) {
                        matched.push((app, rule.mode));
                        break;
                    }
                }
            }

            // Refresh clean background snapshot when no windows are currently masked
            if matched.is_empty() {
                *clean_bg_cache = Some(frame.rgba.clone());
            }

            let bg_ref = clean_bg_cache.as_deref();
            for (app, mode) in matched {
                apply_redaction(
                    &mut frame.rgba,
                    bg_ref,
                    frame.width,
                    frame.height,
                    app.rect,
                    mode,
                );
                masked_regions += 1;
            }

            // Optional offline OCR scan for API keys and currency balances
            let detect_keys = rules
                .iter()
                .any(|r| r.id == "apikeys" && r.enabled && r.category == RuleCategory::Ocr);
            let detect_bal = rules
                .iter()
                .any(|r| r.id == "balances" && r.enabled && r.category == RuleCategory::Ocr);

            if detect_keys || detect_bal {
                let secrets = scan_rgba_for_secrets(
                    &frame.rgba,
                    frame.width,
                    frame.height,
                    detect_keys,
                    detect_bal,
                );
                for hit in &secrets {
                    apply_blur(&mut frame.rgba, frame.width, frame.height, hit.rect, 8);
                }
                ocr_hits = secrets.len();
                masked_regions += ocr_hits;
            }
        }
    }

    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(frame.width, frame.height, frame.rgba)?;

    let (out_w, out_h, resized) = if frame.width > max_width {
        let scale = max_width as f32 / frame.width as f32;
        let target_h = ((frame.height as f32) * scale).round().max(1.0) as u32;
        let r = image::imageops::resize(&img, max_width, target_h, FilterType::Triangle);
        (max_width, target_h, r)
    } else {
        (frame.width, frame.height, img)
    };

    let rgb = image::DynamicImage::ImageRgba8(resized).to_rgb8();
    let mut jpeg_bytes = Vec::with_capacity(48_000);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 78);
    encoder
        .encode(rgb.as_raw(), out_w, out_h, image::ExtendedColorType::Rgb8)
        .ok()?;

    let encoded = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
    let latency_ms = started.elapsed().as_secs_f32() * 1000.0;

    Some(PreviewFrame {
        data_url: format!("data:image/jpeg;base64,{encoded}"),
        width: out_w,
        height: out_h,
        masked_regions,
        ocr_hits,
        latency_ms,
    })
}
