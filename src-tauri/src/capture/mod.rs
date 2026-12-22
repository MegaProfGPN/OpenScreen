mod clock;
mod cursor;
#[cfg(windows)]
mod dxgi;
mod encode;
mod gdi;
#[cfg(windows)]
mod gpu_downscaler;
mod pipeline;
mod taskbar;
#[cfg(windows)]
mod wgc;

pub use clock::{refresh_frozen_frame, refresh_frozen_frame_with_dirty};
pub use encode::{
    encode_bgra_to_binary_preview, encode_bgra_to_preview_scaled, encode_rgba_to_preview,
};
pub use pipeline::{
    capture_and_redact_raw, capture_and_redact_with_frozen_state, merge_bracketed_apps,
    merge_bracketed_apps_with_strategy, redact_raw_bgra_frame, resolve_effective_redaction_mode,
    BracketedApps, CaptureRequest, RedactedRawFrame,
};
pub use taskbar::{compact_taskbar_icons, TaskbarButtonCache};

use crate::models::{DetectedApp, PreviewFrame, WindowRect};
use std::time::Instant;

/// Maximum working capture & Safe Screen width (Full HD 1920px) so 1080p/1200p/1600p
/// displays stay razor-sharp in Safe Screen and expanded studio preview without 4K CPU bloat.
pub const MAX_CAPTURE_WIDTH: u32 = 1920;

/// Pause duration without capture polling (e.g. during Panic Blackout, Screen Freeze, Safe Screen
/// minimize, or sleep/resume) after which queued GPU pool frames and cached snapshots may be stale.
pub(super) const STALE_CAPTURE_GAP: std::time::Duration = std::time::Duration::from_millis(150);

/// Returns `true` when the capture loop resumed after an unmonitored pause long enough that
/// pre-queued WGC pool frames or buffered staging slots could hold pixels from a private window
/// opened and closed during the pause.
pub(super) fn is_stale_capture_gap(last_poll_at: Option<Instant>, now: Instant) -> bool {
    last_poll_at.is_some_and(|prev| now.saturating_duration_since(prev) >= STALE_CAPTURE_GAP)
}

/// Clamps preview/capture width requests into the supported sharp range `[480, MAX_CAPTURE_WIDTH]`.
pub fn clamp_capture_width(requested: u32) -> u32 {
    requested.clamp(480, MAX_CAPTURE_WIDTH)
}

/// A streaming copy is consumed on the following tick, or by the idle flush.
/// Synchronous previews and Freeze must consume their own write immediately.
#[cfg(windows)]
fn queue_readback(pending: &mut Option<usize>, write: usize, streaming: bool) -> Option<usize> {
    if streaming {
        pending.replace(write)
    } else {
        *pending = None;
        Some(write)
    }
}

pub struct RawDesktopFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    /// Timestamp when active frame processing began (after idle event-wait returned).
    pub work_started: Instant,
    /// When captured via double-buffered DXGI/WGC staging ring, carries the exact `(pre_apps, post_apps)`
    /// recorded around THAT specific staging slot's `CopyResource` so pixels and window rects stay
    /// 100% synchronized during rapid Alt-Tab / multitasking!
    pub paired_apps: Option<(Vec<DetectedApp>, Vec<DetectedApp>)>,
}

/// Caches UI Automation taskbar button rectangles asynchronously on a background thread so
/// slow Windows 11 UIA scans (~250ms!) NEVER block or stutter the 30-60 FPS capture loop!
#[derive(Debug)]

pub struct FrozenState {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    pub clock_phys_rect: Option<WindowRect>,
    pub masked_regions: usize,
    pub last_clock_patch: Instant,
    pub frame: PreviewFrame,
}

/// Fast RowPitch-aware BGRA -> downsampled RGBA converter used by DXGI Desktop Duplication
/// so GPU staging textures (which often have padded `RowPitch`) copy directly into our target
/// working resolution (`<= 1280px` wide) in a single cache-friendly pass.
pub fn downsample_bgra_strided_to_rgba(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    row_pitch: usize,
    out_w: u32,
    out_h: u32,
) -> Vec<u8> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;
    let mut dst = vec![0u8; ow * oh * 4];
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 || row_pitch < sw * 4 {
        return dst;
    }

    // Precompute source X byte offsets once so inner loop has zero integer division!
    let x_offsets: Vec<usize> = (0..ow).map(|dx| ((dx * sw) / ow).min(sw - 1) * 4).collect();

    for dy in 0..oh {
        let sy = ((dy * sh) / oh).min(sh - 1);
        let row_start = sy * row_pitch;
        if row_start + sw * 4 > src.len() {
            break;
        }
        let src_row = &src[row_start..row_start + sw * 4];
        let dst_row = &mut dst[dy * ow * 4..(dy + 1) * ow * 4];
        for (dx, &sx_off) in x_offsets.iter().enumerate() {
            let d_off = dx * 4;
            dst_row[d_off] = src_row[sx_off + 2];
            dst_row[d_off + 1] = src_row[sx_off + 1];
            dst_row[d_off + 2] = src_row[sx_off];
            dst_row[d_off + 3] = 255;
        }
    }
    dst
}

/// Zero-swizzle RowPitch-aware BGRA copy used when the GPU hardware `ID3D11VideoProcessor`
/// has already downscaled the desktop texture to `(width, height)`.
pub fn copy_bgra_strided_to_bgra(src: &[u8], width: u32, height: u32, row_pitch: usize) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w * 4;
    let mut dst = vec![0u8; row_bytes * h];
    if w == 0 || h == 0 || row_pitch < row_bytes {
        return dst;
    }
    let total = dst.len();
    if row_pitch == row_bytes && src.len() >= total {
        dst.copy_from_slice(&src[..total]);
        return dst;
    }
    for y in 0..h {
        let s_off = y * row_pitch;
        if s_off + row_bytes > src.len() {
            break;
        }
        let d_off = y * row_bytes;
        dst[d_off..d_off + row_bytes].copy_from_slice(&src[s_off..s_off + row_bytes]);
    }
    dst
}

/// Zero-swizzle RowPitch-aware BGRA downsampler fallback when hardware GPU scaling is unavailable.
pub fn downsample_bgra_strided_to_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    row_pitch: usize,
    out_w: u32,
    out_h: u32,
) -> Vec<u8> {
    if src_w == out_w && src_h == out_h {
        return copy_bgra_strided_to_bgra(src, out_w, out_h, row_pitch);
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;
    let mut dst = vec![0u8; ow * oh * 4];
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 || row_pitch < sw * 4 {
        return dst;
    }

    let x_offsets: Vec<usize> = (0..ow).map(|dx| ((dx * sw) / ow).min(sw - 1) * 4).collect();
    for dy in 0..oh {
        let sy = ((dy * sh) / oh).min(sh - 1);
        let row_start = sy * row_pitch;
        if row_start + sw * 4 > src.len() {
            break;
        }
        let src_row = &src[row_start..row_start + sw * 4];
        let dst_row = &mut dst[dy * ow * 4..(dy + 1) * ow * 4];
        for (dx, &sx_off) in x_offsets.iter().enumerate() {
            let d_off = dx * 4;
            dst_row[d_off..d_off + 4].copy_from_slice(&src_row[sx_off..sx_off + 4]);
            dst_row[d_off + 3] = 255;
        }
    }
    dst
}

#[cfg(windows)]
pub(super) fn current_cursor_signature() -> (i32, i32, usize) {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorInfo, CURSORINFO, CURSOR_SHOWING};
    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_ok() && (ci.flags.0 & CURSOR_SHOWING.0) != 0 {
            (ci.ptScreenPos.x, ci.ptScreenPos.y, ci.hCursor.0 as usize)
        } else {
            (-1, -1, 0)
        }
    }
}

/// Captures the primary Windows desktop monitor in native BGRA:
/// 1. **Windows.Graphics.Capture (`WGC`) on iGPU** (OBS/Discord grade: 120-144 FPS on all
///    Optimus/Hybrid/Single-GPU Win10/11 machines, zero GDI `StretchBlt`, zero DWM stall!)
/// 2. **DXGI Desktop Duplication** fallback for older Windows 10 builds
/// 3. **GDI DIBSection** last-resort fallback for headless/RDP sessions
#[cfg(windows)]
pub fn capture_primary_desktop_bgra(
    max_width: u32,
    pre_apps_hint: Option<&[DetectedApp]>,
    scene_gen: u64,
    skip_if_unchanged: bool,
) -> Option<RawDesktopFrame> {
    let (wgc_frame, wgc_active) =
        wgc::capture_primary_desktop_wgc(max_width, pre_apps_hint, scene_gen, skip_if_unchanged);
    if wgc_active && (wgc_frame.is_some() || skip_if_unchanged) {
        return wgc_frame;
    }
    let (frame, dxgi_active) =
        dxgi::capture_primary_desktop_dxgi(max_width, pre_apps_hint, scene_gen, skip_if_unchanged);
    if dxgi_active && (frame.is_some() || skip_if_unchanged) {
        return frame;
    }
    let pre = pre_apps_hint
        .map(<[DetectedApp]>::to_vec)
        .unwrap_or_else(|| crate::win32_apps::enumerate_detected_apps(std::process::id()));
    let mut frame = gdi::capture_primary_desktop_gdi_bgra(max_width)?;
    let post = crate::win32_apps::enumerate_detected_apps(std::process::id());
    frame.paired_apps = Some((pre, post));
    Some(frame)
}

#[cfg(not(windows))]
pub fn capture_primary_desktop_bgra(
    _max_width: u32,
    _pre_apps_hint: Option<&[DetectedApp]>,
    _scene_gen: u64,
    _skip_if_unchanged: bool,
) -> Option<RawDesktopFrame> {
    None
}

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

/// Converts RGBA pixels into BGRA **in-place** with zero extra allocation.
pub fn rgba_to_bgra_in_place(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
}

/// Returns `(PreviewFrame, did_change)` where `did_change == true` only once per second when
pub(super) fn scale_rect(rect: WindowRect, sx: f32, sy: f32) -> WindowRect {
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

/// Compacts & re-centers contiguous taskbar button clusters on the audience frame when one or
/// more apps are set to `Hide`:
/// - Erases the hidden app button(s) cleanly with the sampled surrounding taskbar background.
/// - Slides the remaining visible icons tightly together (preserving native inter-button spacing)
///   with zero empty gap, and re-centers centered Windows 11 taskbars (or keeps left-aligned
pub fn downsample_bgra_to_bgra(
    bgra: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
) -> (Vec<u8>, u32, u32) {
    let (out_w, out_h) = if max_width > 0 && width > max_width {
        let th = ((height as f32) * (max_width as f32 / width as f32))
            .round()
            .max(1.0) as u32;
        (max_width, th)
    } else {
        (width, height)
    };
    let sw = width as usize;
    let sh = height as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;
    if ow == sw && oh == sh {
        return (bgra.to_vec(), out_w, out_h);
    }
    let mut out = vec![0u8; ow * oh * 4];
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 || bgra.len() < sw * sh * 4 {
        return (out, out_w, out_h);
    }
    let x_offsets: Vec<usize> = (0..ow).map(|dx| ((dx * sw) / ow).min(sw - 1) * 4).collect();
    for dy in 0..oh {
        let sy = ((dy * sh) / oh).min(sh - 1);
        let srow = &bgra[sy * sw * 4..(sy + 1) * sw * 4];
        let drow = &mut out[dy * ow * 4..(dy + 1) * ow * 4];
        for (dx, &sx_off) in x_offsets.iter().enumerate() {
            let d_off = dx * 4;
            drow[d_off..d_off + 4].copy_from_slice(&srow[sx_off..sx_off + 4]);
            drow[d_off + 3] = 255;
        }
    }
    (out, out_w, out_h)
}

/// Fast single-pass downsample from full-res RGBA into a compact `max_width` BGRA buffer
/// for the unredacted `My screen` preview tab (~0.3ms for 1280->560).
pub fn downsample_rgba_to_bgra(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
) -> (Vec<u8>, u32, u32) {
    let (out_w, out_h) = if max_width > 0 && width > max_width {
        let th = ((height as f32) * (max_width as f32 / width as f32))
            .round()
            .max(1.0) as u32;
        (max_width, th)
    } else {
        (width, height)
    };
    let sw = width as usize;
    let sh = height as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;
    let mut out = vec![0u8; ow * oh * 4];
    if sw == 0 || sh == 0 || ow == 0 || oh == 0 || rgba.len() < sw * sh * 4 {
        return (out, out_w, out_h);
    }
    let x_offsets: Vec<usize> = (0..ow).map(|dx| ((dx * sw) / ow).min(sw - 1) * 4).collect();
    for dy in 0..oh {
        let sy = ((dy * sh) / oh).min(sh - 1);
        let srow = &rgba[sy * sw * 4..(sy + 1) * sw * 4];
        let drow = &mut out[dy * ow * 4..(dy + 1) * ow * 4];
        for (dx, &sx_off) in x_offsets.iter().enumerate() {
            let d_off = dx * 4;
            drow[d_off] = srow[sx_off + 2];
            drow[d_off + 1] = srow[sx_off + 1];
            drow[d_off + 2] = srow[sx_off];
            drow[d_off + 3] = 255;
        }
    }
    (out, out_w, out_h)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod review_tests;
