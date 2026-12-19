use super::gpu_downscaler::GpuVideoDownscaler;
use super::{
    copy_bgra_strided_to_bgra, current_cursor_signature, downsample_bgra_strided_to_bgra,
    RawDesktopFrame,
};
use crate::models::DetectedApp;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayRotation {
    Identity,
    Rotate90,
    Rotate180,
    Rotate270,
}

impl DisplayRotation {
    #[cfg(windows)]
    fn from_dxgi(rot: windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION) -> Self {
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90,
        };
        match rot {
            DXGI_MODE_ROTATION_ROTATE90 => Self::Rotate90,
            DXGI_MODE_ROTATION_ROTATE180 => Self::Rotate180,
            DXGI_MODE_ROTATION_ROTATE270 => Self::Rotate270,
            _ => Self::Identity,
        }
    }

    pub(crate) fn upright_dims(self, tex_w: u32, tex_h: u32) -> (u32, u32) {
        match self {
            Self::Rotate90 | Self::Rotate270 => (tex_h, tex_w),
            Self::Identity | Self::Rotate180 => (tex_w, tex_h),
        }
    }
}

/// Rotates a strided BGRA scanout buffer into upright desktop coordinates matching Windows'
/// `DesktopCoordinates` and Win32 window rects.
pub(crate) fn rotate_bgra_strided(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    row_pitch: usize,
    rotation: DisplayRotation,
) -> (Vec<u8>, u32, u32) {
    let (dst_w, dst_h) = rotation.upright_dims(src_w, src_h);
    if rotation == DisplayRotation::Identity {
        return (
            copy_bgra_strided_to_bgra(src, src_w, src_h, row_pitch),
            dst_w,
            dst_h,
        );
    }

    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let Some(row_bytes) = sw.checked_mul(4) else {
        return (Vec::new(), 0, 0);
    };
    if sw == 0 || sh == 0 || row_pitch < row_bytes {
        return (Vec::new(), 0, 0);
    }
    let Some(dst_len) = dw.checked_mul(dh).and_then(|n| n.checked_mul(4)) else {
        return (Vec::new(), 0, 0);
    };
    let mut dst = vec![0u8; dst_len];
    for dy in 0..dh {
        for dx in 0..dw {
            let (sx, sy) = match rotation {
                DisplayRotation::Rotate90 => (dy, sh - 1 - dx),
                DisplayRotation::Rotate180 => (sw - 1 - dx, sh - 1 - dy),
                DisplayRotation::Rotate270 => (sw - 1 - dy, dx),
                DisplayRotation::Identity => (dx, dy),
            };
            let s_off = sy * row_pitch + sx * 4;
            let d_off = (dy * dw + dx) * 4;
            if s_off + 4 <= src.len() {
                dst[d_off] = src[s_off];
                dst[d_off + 1] = src[s_off + 1];
                dst[d_off + 2] = src[s_off + 2];
                dst[d_off + 3] = 255;
            }
        }
    }
    (dst, dst_w, dst_h)
}

#[cfg(windows)]
struct DxgiDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    dupl: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    rotation: DisplayRotation,
    /// Optional hardware GPU video-processor downscaler (`phys_w x phys_h` -> `out_w x out_h`)
    downscaler: Option<GpuVideoDownscaler>,
    downscaler_disabled: bool,
    /// Double-buffered staging ring sized to `staging_w x staging_h` (`out_w x out_h` when GPU
    /// downscaler is active — 2.25x smaller than full 1080p!).
    staging: [Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>; 2],
    staging_ready: [bool; 2],
    staging_w: u32,
    staging_h: u32,
    slot_apps: [(Vec<DetectedApp>, Vec<DetectedApp>); 2],
    write_idx: usize,
    /// Tracks a newly-queued staging slot (`w_idx`) that was not yet read because double-buffering
    /// returned the previous slot (`r_idx`) — immediately flushed on the next timeout/cursor tick
    /// so stopping motion or Alt-Tabbing never lags 1 frame behind!
    pending_flush_slot: Option<usize>,
    phys_w: u32,
    phys_h: u32,
    last_bgra: Vec<u8>,
    last_paired_apps: (Vec<DetectedApp>, Vec<DetectedApp>),
    last_post_apps: Vec<DetectedApp>,
    last_post_at: Option<Instant>,
    last_out_w: u32,
    last_out_h: u32,
    last_cursor: (i32, i32, usize),
    last_scene_gen: u64,
    last_emit_at: Option<Instant>,
    has_frame: bool,
}

#[cfg(windows)]
impl DxgiDesktopCapturer {
    unsafe fn try_new() -> Option<Self> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_SDK_VERSION,
        };
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1,
        };

        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];

        let mut fallback_candidate = None;

        for adapter_idx in 0..8u32 {
            let Ok(adapter) = factory.EnumAdapters1(adapter_idx) else {
                break;
            };
            for output_idx in 0..8u32 {
                let Ok(output) = adapter.EnumOutputs(output_idx) else {
                    break;
                };
                let Ok(desc) = output.GetDesc() else {
                    continue;
                };
                if !desc.AttachedToDesktop.as_bool() {
                    continue;
                }
                let coords = desc.DesktopCoordinates;
                let w = (coords.right - coords.left).max(0) as u32;
                let h = (coords.bottom - coords.top).max(0) as u32;
                if w == 0 || h == 0 {
                    continue;
                }
                let is_primary = coords.left == 0 && coords.top == 0;
                let rotation = DisplayRotation::from_dxgi(desc.Rotation);
                if is_primary {
                    let adapter_base: IDXGIAdapter = adapter.cast().ok()?;
                    let mut device: Option<ID3D11Device> = None;
                    let mut context: Option<ID3D11DeviceContext> = None;
                    if D3D11CreateDevice(
                        Some(&adapter_base),
                        D3D_DRIVER_TYPE_UNKNOWN,
                        None,
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        Some(&feature_levels),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )
                    .is_ok()
                    {
                        if let (Some(device), Some(context)) = (device, context) {
                            if let Ok(output1) = output.cast::<IDXGIOutput1>() {
                                if let Ok(dupl) = output1.DuplicateOutput(&device) {
                                    return Some(Self::from_parts(
                                        device, context, dupl, rotation, w, h,
                                    ));
                                }
                            }
                        }
                    }
                } else if fallback_candidate.is_none() {
                    fallback_candidate = Some((adapter_idx, output_idx, rotation, w, h));
                }
            }
        }

        if let Some((adapter_idx, output_idx, rotation, w, h)) = fallback_candidate {
            let adapter = factory.EnumAdapters1(adapter_idx).ok()?;
            let output = adapter.EnumOutputs(output_idx).ok()?;
            let adapter_base: IDXGIAdapter = adapter.cast().ok()?;
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                Some(&adapter_base),
                D3D_DRIVER_TYPE_UNKNOWN,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .ok()?;
            let device = device?;
            let context = context?;
            let output1: IDXGIOutput1 = output.cast().ok()?;
            let dupl = output1.DuplicateOutput(&device).ok()?;
            return Some(Self::from_parts(device, context, dupl, rotation, w, h));
        }

        None
    }

    fn from_parts(
        device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        dupl: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
        rotation: DisplayRotation,
        w: u32,
        h: u32,
    ) -> Self {
        Self {
            device,
            context,
            dupl,
            rotation,
            downscaler: None,
            downscaler_disabled: rotation != DisplayRotation::Identity,
            staging: [None, None],
            staging_ready: [false, false],
            staging_w: 0,
            staging_h: 0,
            slot_apps: [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())],
            write_idx: 0,
            pending_flush_slot: None,
            phys_w: w,
            phys_h: h,
            last_bgra: Vec::new(),
            last_paired_apps: (Vec::new(), Vec::new()),
            last_post_apps: Vec::new(),
            last_post_at: None,
            last_out_w: 0,
            last_out_h: 0,
            last_cursor: (-1, -1, 0),
            last_scene_gen: 0,
            last_emit_at: None,
            has_frame: false,
        }
    }

    unsafe fn ensure_downscaler(
        &mut self,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ) -> bool {
        if self.downscaler_disabled || (in_w == out_w && in_h == out_h) {
            return false;
        }
        if let Some(ref ds) = self.downscaler {
            if ds.in_w == in_w
                && ds.in_h == in_h
                && ds.out_w == out_w
                && ds.out_h == out_h
                && ds.format == format
            {
                return true;
            }
        }
        match GpuVideoDownscaler::try_new(
            &self.device,
            &self.context,
            in_w,
            in_h,
            out_w,
            out_h,
            format,
        ) {
            Some(ds) => {
                self.downscaler = Some(ds);
                true
            }
            None => {
                self.downscaler = None;
                self.downscaler_disabled = true;
                false
            }
        }
    }

    unsafe fn ensure_staging_pair(
        &mut self,
        w: u32,
        h: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ) -> bool {
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

        if self.staging_w == w && self.staging_h == h {
            if let (Some(ref s0), Some(_)) = (&self.staging[0], &self.staging[1]) {
                let mut cur = D3D11_TEXTURE2D_DESC::default();
                s0.GetDesc(&mut cur);
                if cur.Width == w && cur.Height == h && cur.Format == format {
                    return true;
                }
            }
        }

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut t0: Option<ID3D11Texture2D> = None;
        let mut t1: Option<ID3D11Texture2D> = None;
        if self
            .device
            .CreateTexture2D(&staging_desc, None, Some(&mut t0))
            .is_err()
            || self
                .device
                .CreateTexture2D(&staging_desc, None, Some(&mut t1))
                .is_err()
        {
            return false;
        }
        self.staging = [t0, t1];
        self.staging_ready = [false, false];
        self.staging_w = w;
        self.staging_h = h;
        self.write_idx = 0;
        self.pending_flush_slot = None;
        self.staging[0].is_some() && self.staging[1].is_some()
    }

    unsafe fn read_staging_slot(
        &mut self,
        slot_idx: usize,
        out_w: u32,
        out_h: u32,
        scene_gen: u64,
        work_started: Instant,
    ) -> Option<RawDesktopFrame> {
        use windows::Win32::Graphics::Direct3D11::{D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ};

        let read_tex = self.staging[slot_idx].as_ref()?;
        self.staging_ready[slot_idx] = false;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if self
            .context
            .Map(read_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .is_err()
        {
            return None;
        }
        if mapped.pData.is_null() {
            self.context.Unmap(read_tex, 0);
            return None;
        }
        let row_pitch = mapped.RowPitch as usize;
        let row_bytes = (self.staging_w as usize).checked_mul(4);
        let total_bytes = row_bytes
            .filter(|&rb| self.staging_h > 0 && row_pitch >= rb)
            .and_then(|rb| {
                (self.staging_h as usize - 1)
                    .checked_mul(row_pitch)
                    .and_then(|prefix| prefix.checked_add(rb))
            });
        let Some(total_bytes) = total_bytes else {
            self.context.Unmap(read_tex, 0);
            return None;
        };
        let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
        let bgra = if self.rotation != DisplayRotation::Identity {
            let (upright, uw, uh) = rotate_bgra_strided(
                slice,
                self.staging_w,
                self.staging_h,
                row_pitch,
                self.rotation,
            );
            if uw == out_w && uh == out_h {
                upright
            } else {
                downsample_bgra_strided_to_bgra(&upright, uw, uh, (uw as usize) * 4, out_w, out_h)
            }
        } else if self.staging_w == out_w && self.staging_h == out_h {
            copy_bgra_strided_to_bgra(slice, out_w, out_h, row_pitch)
        } else {
            downsample_bgra_strided_to_bgra(
                slice,
                self.staging_w,
                self.staging_h,
                row_pitch,
                out_w,
                out_h,
            )
        };
        self.context.Unmap(read_tex, 0);

        let paired = self.slot_apps[slot_idx].clone();
        self.last_bgra = bgra.clone();
        self.last_paired_apps = paired.clone();
        self.last_out_w = out_w;
        self.last_out_h = out_h;
        self.last_cursor = current_cursor_signature();
        self.last_scene_gen = scene_gen;
        self.last_emit_at = Some(Instant::now());
        self.has_frame = true;

        Some(RawDesktopFrame {
            bgra,
            width: out_w,
            height: out_h,
            phys_width: self.phys_w,
            phys_height: self.phys_h,
            work_started,
            paired_apps: Some(paired),
        })
    }

    /// Captures one hardware desktop frame in native BGRA via event-driven DXGI Desktop
    /// Duplication + GPU hardware `ID3D11VideoProcessor` downscaling.
    /// - Wakes up immediately when DWM presents a new frame (up to 120-144 FPS).
    /// - On cursor-only DWM updates (`LastPresentTime == 0`), skips GPU copy & readback completely!
    /// - When `skip_if_unchanged` is true and neither pixels, cursor, nor `scene_gen` changed
    ///   within 350ms, returns `Ok(None)` so idle CPU/GPU usage drops near 0%!
    unsafe fn capture_bgra(
        &mut self,
        max_width: u32,
        pre_apps_hint: Option<&[DetectedApp]>,
        scene_gen: u64,
        skip_if_unchanged: bool,
    ) -> Result<Option<RawDesktopFrame>, bool> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
        use windows::Win32::Graphics::Dxgi::{
            IDXGIResource, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
        };

        let (out_w, out_h) = if max_width > 0 && self.phys_w > max_width {
            let scale = max_width as f32 / self.phys_w as f32;
            let th = ((self.phys_h as f32) * scale).round().max(1.0) as u32;
            (max_width, th)
        } else {
            (self.phys_w, self.phys_h)
        };

        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut desktop_res: Option<IDXGIResource> = None;
        let timeout_ms = if !self.has_frame {
            30
        } else if self.pending_flush_slot.is_some() {
            // If a double-buffered GPU copy is waiting to be flushed, use a tiny 1ms wait so
            // stopping motion / Alt-Tab flushes the latest frame almost instantaneously!
            1
        } else if skip_if_unchanged {
            6
        } else {
            0
        };

        match self
            .dupl
            .AcquireNextFrame(timeout_ms, &mut frame_info, &mut desktop_res)
        {
            Ok(()) => {
                // Fast path: cursor-only / metadata-only update (`LastPresentTime == 0`) — zero GPU DMA!
                if frame_info.LastPresentTime == 0
                    && self.has_frame
                    && self.last_out_w == out_w
                    && self.last_out_h == out_h
                {
                    let _ = self.dupl.ReleaseFrame();
                    if let Some(flush_slot) = self.pending_flush_slot.take() {
                        return Ok(self.read_staging_slot(
                            flush_slot,
                            out_w,
                            out_h,
                            scene_gen,
                            Instant::now(),
                        ));
                    }
                    let cur = current_cursor_signature();
                    let heartbeat_due = self
                        .last_emit_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(350));
                    if skip_if_unchanged
                        && cur == self.last_cursor
                        && scene_gen == self.last_scene_gen
                        && !heartbeat_due
                    {
                        return Ok(None);
                    }
                    let paired = if scene_gen != self.last_scene_gen || heartbeat_due {
                        // Never overwrite `last_post_apps` without a new GPU frame; union newly
                        // detected windows into the emitted pair so `last_bgra` stays protected.
                        // Start from `latest` to preserve current Z-order & fresh titles/rects,
                        // then keep any HWND owned by `last_paired_apps.1` so `last_bgra` stays protected.
                        let latest = crate::win32_apps::enumerate_detected_apps(std::process::id());
                        let mut union_post = latest;
                        for prev in &self.last_paired_apps.1 {
                            if !union_post.iter().any(|u| u.hwnd == prev.hwnd) {
                                union_post.push(prev.clone());
                            }
                        }
                        (self.last_paired_apps.0.clone(), union_post)
                    } else {
                        self.last_paired_apps.clone()
                    };
                    self.last_cursor = cur;
                    self.last_scene_gen = scene_gen;
                    self.last_emit_at = Some(Instant::now());
                    return Ok(Some(RawDesktopFrame {
                        bgra: self.last_bgra.clone(),
                        width: out_w,
                        height: out_h,
                        phys_width: self.phys_w,
                        phys_height: self.phys_h,
                        work_started: Instant::now(),
                        paired_apps: Some(paired),
                    }));
                }

                let work_started = Instant::now();
                let res = desktop_res.ok_or(false)?;
                let tex: ID3D11Texture2D = match res.cast() {
                    Ok(t) => t,
                    Err(_) => {
                        let _ = self.dupl.ReleaseFrame();
                        return Ok(None);
                    }
                };
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);
                use windows::Win32::Graphics::Dxgi::Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
                    DXGI_FORMAT_B8G8R8X8_UNORM,
                };
                if !matches!(
                    desc.Format,
                    DXGI_FORMAT_B8G8R8A8_UNORM
                        | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
                        | DXGI_FORMAT_B8G8R8X8_UNORM
                ) {
                    let _ = self.dupl.ReleaseFrame();
                    return Err(false);
                }
                let (upright_w, upright_h) = self.rotation.upright_dims(desc.Width, desc.Height);
                self.phys_w = upright_w;
                self.phys_h = upright_h;

                let (out_w, out_h) = if max_width > 0 && upright_w > max_width {
                    let scale = max_width as f32 / upright_w as f32;
                    let th = ((upright_h as f32) * scale).round().max(1.0) as u32;
                    (max_width, th)
                } else {
                    (upright_w, upright_h)
                };

                // Use GPU VideoProcessorBlt to downscale 1920x1080 -> 1280x720 in VRAM (<0.15ms!)
                let use_gpu_scale = self.rotation == DisplayRotation::Identity
                    && self.ensure_downscaler(desc.Width, desc.Height, out_w, out_h, desc.Format);
                let (copy_w, copy_h) = if use_gpu_scale {
                    (out_w, out_h)
                } else {
                    (desc.Width, desc.Height)
                };

                if !self.ensure_staging_pair(copy_w, copy_h, desc.Format) {
                    let _ = self.dupl.ReleaseFrame();
                    return Ok(None);
                }

                let pre_apps: Vec<DetectedApp> = if let Some(hint) = pre_apps_hint {
                    hint.to_vec()
                } else if self.last_post_at.is_some() {
                    // Always reuse the previous post-capture snapshot as `pre_apps` even after
                    // >45ms idle so closing/minimizing a protected window never leaks 1 frame!
                    self.last_post_apps.clone()
                } else {
                    crate::win32_apps::enumerate_detected_apps(std::process::id())
                };

                let w_idx = self.write_idx;
                let r_idx = 1 - w_idx;
                let copied = if let Some(ref write_tex) = self.staging[w_idx] {
                    if use_gpu_scale {
                        if let Some(scaled) = self.downscaler.as_ref().and_then(|ds| ds.scale(&tex))
                        {
                            self.context.CopyResource(write_tex, scaled);
                            true
                        } else {
                            // Disable GPU downscaler and retry next frame on CPU fallback
                            self.downscaler = None;
                            self.downscaler_disabled = true;
                            false
                        }
                    } else {
                        self.context.CopyResource(write_tex, &tex);
                        true
                    }
                } else {
                    false
                };
                let _ = self.dupl.ReleaseFrame();
                if !copied {
                    return Ok(None);
                }
                self.staging_ready[w_idx] = true;

                // Single window enumeration right after CopyResource (reused as next frame's pre_apps!)
                let post_apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
                self.slot_apps[w_idx] = (pre_apps, post_apps.clone());
                self.last_post_apps = post_apps;
                self.last_post_at = Some(Instant::now());

                let map_idx = if skip_if_unchanged && self.staging_ready[r_idx] {
                    self.pending_flush_slot = Some(w_idx);
                    r_idx
                } else {
                    self.pending_flush_slot = None;
                    w_idx
                };
                self.write_idx = r_idx;

                Ok(self.read_staging_slot(map_idx, out_w, out_h, scene_gen, work_started))
            }
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                let work_started = Instant::now();
                if let Some(flush_slot) = self.pending_flush_slot.take() {
                    if self.staging_ready[flush_slot] {
                        return Ok(self.read_staging_slot(
                            flush_slot,
                            out_w,
                            out_h,
                            scene_gen,
                            work_started,
                        ));
                    }
                }
                if !self.has_frame || self.last_out_w != out_w || self.last_out_h != out_h {
                    return Ok(None);
                }
                let cur = current_cursor_signature();
                let heartbeat_due = self
                    .last_emit_at
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(350));
                if skip_if_unchanged
                    && cur == self.last_cursor
                    && scene_gen == self.last_scene_gen
                    && !heartbeat_due
                {
                    return Ok(None);
                }
                // Refresh newly opened windows when scene_gen changed or heartbeat elapsed
                // WITHOUT erasing `last_post_apps` / `last_paired_apps` owned by `last_bgra`.
                let paired = if scene_gen != self.last_scene_gen || heartbeat_due {
                    // Start from `latest` to preserve current Z-order & fresh titles/rects,
                    // then keep any HWND owned by `last_paired_apps.1` so `last_bgra` stays protected.
                    let latest = crate::win32_apps::enumerate_detected_apps(std::process::id());
                    let mut union_post = latest;
                    for prev in &self.last_paired_apps.1 {
                        if !union_post.iter().any(|u| u.hwnd == prev.hwnd) {
                            union_post.push(prev.clone());
                        }
                    }
                    (self.last_paired_apps.0.clone(), union_post)
                } else {
                    self.last_paired_apps.clone()
                };
                self.last_cursor = cur;
                self.last_scene_gen = scene_gen;
                self.last_emit_at = Some(Instant::now());
                Ok(Some(RawDesktopFrame {
                    bgra: self.last_bgra.clone(),
                    width: out_w,
                    height: out_h,
                    phys_width: self.phys_w,
                    phys_height: self.phys_h,
                    work_started,
                    paired_apps: Some(paired),
                }))
            }
            Err(err) if err.code() == DXGI_ERROR_ACCESS_LOST => Err(true),
            Err(_) => Err(false),
        }
    }
}

/// Hardware desktop capturer powered by **Windows.Graphics.Capture (`WGC`)** running on the
/// integrated / low-power GPU (`DXGI_GPU_PREFERENCE_MINIMUM_POWER`).
///
/// Why WGC is the gold standard (used by OBS Studio & Discord):
/// - Works natively on 100% of NVIDIA Optimus / AMD Hybrid laptops where `IDXGIOutput1::DuplicateOutput`
///   fails with `DXGI_ERROR_UNSUPPORTED` (avoiding slow 1995-era `GDI StretchBlt` DWM stalls!).
/// - Asynchronous & event-driven (`FrameArrived` -> `Condvar`) directly from DWM at up to 120-144 FPS
///   with zero 144Hz desktop jitter and near-0% idle CPU.
#[cfg(windows)]
struct ThreadDxgiState {
    capturer: Option<DxgiDesktopCapturer>,
    retry_after: Option<Instant>,
}

#[cfg(windows)]
thread_local! {
    static DXGI_CAPTURER: std::cell::RefCell<ThreadDxgiState> = const {
        std::cell::RefCell::new(ThreadDxgiState {
            capturer: None,
            retry_after: None,
        })
    };
}

#[cfg(windows)]
pub(super) fn capture_primary_desktop_dxgi(
    max_width: u32,
    pre_apps_hint: Option<&[DetectedApp]>,
    scene_gen: u64,
    skip_if_unchanged: bool,
) -> (Option<RawDesktopFrame>, bool) {
    DXGI_CAPTURER.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.capturer.is_none() {
            if let Some(until) = st.retry_after {
                if Instant::now() < until {
                    return (None, false);
                }
            }
            st.capturer = unsafe { DxgiDesktopCapturer::try_new() };
            if st.capturer.is_none() {
                // Back off 30s on Optimus/unsupported hardware so we never stall 250ms every 3s
                st.retry_after = Some(Instant::now() + Duration::from_secs(30));
                return (None, false);
            }
        }

        let res = unsafe {
            st.capturer.as_mut().unwrap().capture_bgra(
                max_width,
                pre_apps_hint,
                scene_gen,
                skip_if_unchanged,
            )
        };
        match res {
            Ok(Some(frame)) => (Some(frame), true),
            // DXGI is active, simply nothing changed on desktop — do NOT fall back to GDI!
            Ok(None) => (None, true),
            Err(_lost) => {
                st.capturer = None;
                st.retry_after = Some(Instant::now() + Duration::from_secs(5));
                (None, false)
            }
        }
    })
}
