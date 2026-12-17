use crate::models::{
    CoverStyle, DetectedApp, PreviewFrame, ProtectionRule, ProtectionStrategy, RedactionMode,
    RuleCategory, WindowRect,
};
use crate::redactor::{
    apply_blackout, apply_blur, apply_cover_with_style_bgra, compute_visible_rects, CleanBackground,
};
use crate::win32_apps::{
    is_openscreen_taskbar_button, is_windows_notification_toast,
    taskbar_button_matches_rule_with_apps, TaskbarAppButton,
};
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use std::time::{Duration, Instant};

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
pub struct TaskbarButtonCache {
    shared: std::sync::Arc<std::sync::Mutex<TaskbarCacheInner>>,
}

#[derive(Debug, Default)]
struct TaskbarCacheInner {
    last_scan: Option<Instant>,
    refreshing: bool,
    buttons: Vec<TaskbarAppButton>,
}

impl Default for TaskbarButtonCache {
    fn default() -> Self {
        Self {
            shared: std::sync::Arc::new(std::sync::Mutex::new(TaskbarCacheInner::default())),
        }
    }
}

impl TaskbarButtonCache {
    /// Immediately returns the latest cached taskbar buttons in <0.01ms (never blocks!).
    /// If the cache is stale (>= 2000ms) and no refresh is already in flight, spawns a
    /// background thread to refresh UIA asynchronously.
    pub fn get_or_refresh(&mut self, any_active: bool) -> Vec<TaskbarAppButton> {
        if !any_active {
            return Vec::new();
        }
        let (buttons, should_spawn) = {
            let mut inner = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let stale = inner
                .last_scan
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(2000));
            let spawn = stale && !inner.refreshing;
            if spawn {
                inner.refreshing = true;
            }
            (inner.buttons.clone(), spawn)
        };

        if should_spawn {
            let shared = std::sync::Arc::clone(&self.shared);
            std::thread::spawn(move || {
                let fresh = crate::win32_apps::enumerate_taskbar_app_buttons();
                let mut inner = shared.lock().unwrap_or_else(|e| e.into_inner());
                inner.buttons = fresh;
                inner.last_scan = Some(Instant::now());
                inner.refreshing = false;
            });
        }

        buttons
    }
}

/// Holds the frozen audience framebuffer (native BGRA with locked screen + locked cursor) so that
/// ONLY the Windows taskbar clock region can be live-patched in real time while everything else stays frozen.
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
fn current_cursor_signature() -> (i32, i32, usize) {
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

/// Hardware GPU downscaler powered by D3D11 `ID3D11VideoProcessor` (`VideoProcessorBlt`).
/// Scales full desktop frames (e.g. `1920x1080` -> `1280x720`) directly in VRAM (~0.15ms)
/// BEFORE staging readback, cutting PCIe/VRAM readback bandwidth by >2.25x while delivering
/// crisp hardware bilinear filtering.
#[cfg(windows)]
struct GpuVideoDownscaler {
    video_device: windows::Win32::Graphics::Direct3D11::ID3D11VideoDevice,
    video_context: windows::Win32::Graphics::Direct3D11::ID3D11VideoContext,
    enumerator: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorEnumerator,
    processor: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessor,
    output_tex: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    output_view: windows::Win32::Graphics::Direct3D11::ID3D11VideoProcessorOutputView,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
}

#[cfg(windows)]
impl GpuVideoDownscaler {
    unsafe fn try_new(
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    ) -> Option<Self> {
        use windows::core::Interface;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Resource, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice,
            ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET, D3D11_TEX2D_VPOV,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
            D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            D3D11_VPOV_DIMENSION_TEXTURE2D,
        };
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_RATIONAL, DXGI_SAMPLE_DESC};

        let video_device: ID3D11VideoDevice = device.cast().ok()?;
        let video_context: ID3D11VideoContext = context.cast().ok()?;

        let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: DXGI_RATIONAL {
                Numerator: 120,
                Denominator: 1,
            },
            InputWidth: in_w,
            InputHeight: in_h,
            OutputFrameRate: DXGI_RATIONAL {
                Numerator: 120,
                Denominator: 1,
            },
            OutputWidth: out_w,
            OutputHeight: out_h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = video_device
            .CreateVideoProcessorEnumerator(&content_desc)
            .ok()?;
        let processor = video_device.CreateVideoProcessor(&enumerator, 0).ok()?;

        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: out_w,
            Height: out_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut out_tex: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&tex_desc, None, Some(&mut out_tex))
            .ok()?;
        let output_tex = out_tex?;

        let out_res: ID3D11Resource = output_tex.cast().ok()?;
        let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut out_view: Option<ID3D11VideoProcessorOutputView> = None;
        video_device
            .CreateVideoProcessorOutputView(
                &out_res,
                &enumerator,
                &out_view_desc,
                Some(&mut out_view),
            )
            .ok()?;
        let output_view = out_view?;

        let src_rc = RECT {
            left: 0,
            top: 0,
            right: in_w as i32,
            bottom: in_h as i32,
        };
        let dst_rc = RECT {
            left: 0,
            top: 0,
            right: out_w as i32,
            bottom: out_h as i32,
        };
        video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rc));
        video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rc));
        video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst_rc));

        Some(Self {
            video_device,
            video_context,
            enumerator,
            processor,
            output_tex,
            output_view,
            in_w,
            in_h,
            out_w,
            out_h,
            format,
        })
    }

    unsafe fn scale(
        &self,
        src_tex: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    ) -> Option<&windows::Win32::Graphics::Direct3D11::ID3D11Texture2D> {
        use std::mem::ManuallyDrop;
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Resource, ID3D11VideoProcessorInputView, D3D11_TEX2D_VPIV,
            D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
            D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VPIV_DIMENSION_TEXTURE2D,
        };

        let src_res: ID3D11Resource = src_tex.cast().ok()?;
        let in_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut in_view: Option<ID3D11VideoProcessorInputView> = None;
        self.video_device
            .CreateVideoProcessorInputView(&src_res, &self.enumerator, &in_desc, Some(&mut in_view))
            .ok()?;
        let in_view = in_view?;

        let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(in_view)),
            ..Default::default()
        }];
        let res =
            self.video_context
                .VideoProcessorBlt(&self.processor, &self.output_view, 0, &streams);
        // Explicitly release the ManuallyDrop COM reference to avoid leaking input views
        let [stream] = streams;
        let _ = ManuallyDrop::into_inner(stream.pInputSurface);

        res.ok()?;
        Some(&self.output_tex)
    }
}

#[cfg(windows)]
struct DxgiDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    dupl: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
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
                                    return Some(Self::from_parts(device, context, dupl, w, h));
                                }
                            }
                        }
                    }
                } else if fallback_candidate.is_none() {
                    fallback_candidate = Some((adapter_idx, output_idx, w, h));
                }
            }
        }

        if let Some((adapter_idx, output_idx, w, h)) = fallback_candidate {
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
            return Some(Self::from_parts(device, context, dupl, w, h));
        }

        None
    }

    fn from_parts(
        device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
        context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        dupl: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
        w: u32,
        h: u32,
    ) -> Self {
        Self {
            device,
            context,
            dupl,
            downscaler: None,
            downscaler_disabled: false,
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
        let total_bytes = row_pitch.saturating_mul(self.staging_h as usize);
        let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
        let bgra = if self.staging_w == out_w && self.staging_h == out_h {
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
                        paired_apps: Some(self.last_paired_apps.clone()),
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
                self.phys_w = desc.Width;
                self.phys_h = desc.Height;

                let (out_w, out_h) = if max_width > 0 && desc.Width > max_width {
                    let scale = max_width as f32 / desc.Width as f32;
                    let th = ((desc.Height as f32) * scale).round().max(1.0) as u32;
                    (max_width, th)
                } else {
                    (desc.Width, desc.Height)
                };

                // Use GPU VideoProcessorBlt to downscale 1920x1080 -> 1280x720 in VRAM (<0.15ms!)
                let use_gpu_scale =
                    self.ensure_downscaler(desc.Width, desc.Height, out_w, out_h, desc.Format);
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
                } else if self
                    .last_post_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(45))
                {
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
                // Refresh window rects when scene_gen changed or heartbeat elapsed so rule toggles /
                // window moves without desktop redraws still take effect cleanly.
                let paired = if scene_gen != self.last_scene_gen || heartbeat_due {
                    let latest = crate::win32_apps::enumerate_detected_apps(std::process::id());
                    let p = (self.last_post_apps.clone(), latest.clone());
                    self.last_post_apps = latest;
                    self.last_post_at = Some(Instant::now());
                    self.last_paired_apps = p.clone();
                    p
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
/// - Disables the yellow capture border (`SetIsBorderRequired(false)`) and pairs with hardware
///   `ID3D11VideoProcessor` downscaling in VRAM (`1920x1080` -> `1280x720`) before staging readback.
#[cfg(windows)]
struct WgcDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    winrt_device: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    _item: windows::Graphics::Capture::GraphicsCaptureItem,
    frame_pool: windows::Graphics::Capture::Direct3D11CaptureFramePool,
    session: windows::Graphics::Capture::GraphicsCaptureSession,
    pool_size: windows::Graphics::SizeInt32,
    frame_signal: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    downscaler: Option<GpuVideoDownscaler>,
    downscaler_disabled: bool,
    staging: [Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>; 2],
    staging_ready: [bool; 2],
    staging_w: u32,
    staging_h: u32,
    slot_apps: [(Vec<DetectedApp>, Vec<DetectedApp>); 2],
    write_idx: usize,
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
impl Drop for WgcDesktopCapturer {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();
    }
}

#[cfg(windows)]
impl WgcDesktopCapturer {
    unsafe fn create_low_power_d3d11_device() -> Option<(
        windows::Win32::Graphics::Direct3D11::ID3D11Device,
        windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    )> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D::{
            D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
        };
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_SDK_VERSION,
        };
        use windows::Win32::Graphics::Dxgi::{
            CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory6,
            DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        };

        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;

        // Prefer iGPU (`MINIMUM_POWER`, e.g. AMD Radeon / Intel Iris) so WGC + DWM + Safe Screen
        // all share ONE GPU with ZERO NVIDIA Optimus wake-up and ZERO cross-GPU PCIe copies!
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            if let Ok(factory6) = factory.cast::<IDXGIFactory6>() {
                for idx in 0..8u32 {
                    let Ok(adapter) = factory6.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                        idx,
                        DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                    ) else {
                        break;
                    };
                    if let Ok(desc) = adapter.GetDesc1() {
                        if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                            continue;
                        }
                        if let Ok(base) = adapter.cast::<IDXGIAdapter>() {
                            if D3D11CreateDevice(
                                Some(&base),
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
                                if let (Some(d), Some(c)) = (device.take(), context.take()) {
                                    return Some((d, c));
                                }
                            }
                        }
                    }
                }
            }
        }

        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .ok()?;
        Some((device?, context?))
    }

    unsafe fn try_new() -> Option<Self> {
        use std::sync::{Arc, Condvar, Mutex};
        use windows::core::{factory, Interface};
        use windows::Foundation::TypedEventHandler;
        use windows::Graphics::Capture::{
            Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
        };
        use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
        use windows::Graphics::DirectX::DirectXPixelFormat;
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Dxgi::IDXGIDevice;
        use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
        use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
        use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
        use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

        let _ = RoInitialize(RO_INIT_MULTITHREADED);

        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return None;
        }

        let (device, context) = Self::create_low_power_d3d11_device()?;
        let dxgi_device: IDXGIDevice = device.cast().ok()?;
        let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device).ok()?;
        let winrt_device: IDirect3DDevice = inspectable.cast().ok()?;

        let hmonitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if hmonitor.is_invalid() {
            return None;
        }
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
        let item: GraphicsCaptureItem = interop.CreateForMonitor(hmonitor).ok()?;
        let size = item.Size().ok()?;
        if size.Width <= 0 || size.Height <= 0 {
            return None;
        }

        let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )
        .ok()?;

        let frame_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let sig_clone = Arc::clone(&frame_signal);
        let handler =
            TypedEventHandler::new(move |_pool: &Option<Direct3D11CaptureFramePool>, _| {
                let (lock, cvar) = &*sig_clone;
                if let Ok(mut ready) = lock.lock() {
                    *ready = true;
                    cvar.notify_one();
                }
                Ok(())
            });
        frame_pool.FrameArrived(&handler).ok()?;

        let session = frame_pool.CreateCaptureSession(&item).ok()?;
        // Hide the Windows 11 yellow capture border and keep cursor compositing cleanly above redactions
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture().ok()?;

        Some(Self {
            device,
            context,
            winrt_device,
            _item: item,
            frame_pool,
            session,
            pool_size: size,
            frame_signal,
            downscaler: None,
            downscaler_disabled: false,
            staging: [None, None],
            staging_ready: [false, false],
            staging_w: 0,
            staging_h: 0,
            slot_apps: [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())],
            write_idx: 0,
            pending_flush_slot: None,
            phys_w: size.Width as u32,
            phys_h: size.Height as u32,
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
        })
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
        let total_bytes = row_pitch.saturating_mul(self.staging_h as usize);
        let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
        let bgra = if self.staging_w == out_w && self.staging_h == out_h {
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

    unsafe fn capture_bgra(
        &mut self,
        max_width: u32,
        pre_apps_hint: Option<&[DetectedApp]>,
        scene_gen: u64,
        skip_if_unchanged: bool,
    ) -> Result<Option<RawDesktopFrame>, ()> {
        use windows::core::Interface;
        use windows::Graphics::DirectX::DirectXPixelFormat;
        use windows::Win32::Graphics::Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC};
        use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;

        // Wait event-driven for a newly arrived WGC frame (0% CPU while idle, <0.05ms wake on 144Hz!)
        let wait_ms = if !self.has_frame {
            60
        } else if self.pending_flush_slot.is_some() {
            1
        } else if skip_if_unchanged {
            6
        } else {
            0
        };

        let mut latest_frame = None;
        while let Ok(f) = self.frame_pool.TryGetNextFrame() {
            latest_frame = Some(f);
        }

        if latest_frame.is_none() && wait_ms > 0 {
            let (lock, cvar) = &*self.frame_signal;
            if let Ok(mut ready) = lock.lock() {
                if !*ready {
                    let (g, _) = cvar
                        .wait_timeout(ready, Duration::from_millis(wait_ms))
                        .unwrap_or_else(|e| e.into_inner());
                    ready = g;
                }
                *ready = false;
            }
            while let Ok(f) = self.frame_pool.TryGetNextFrame() {
                latest_frame = Some(f);
            }
        }

        let (out_w, out_h) = if max_width > 0 && self.phys_w > max_width {
            let scale = max_width as f32 / self.phys_w as f32;
            let th = ((self.phys_h as f32) * scale).round().max(1.0) as u32;
            (max_width, th)
        } else {
            (self.phys_w, self.phys_h)
        };

        let Some(frame) = latest_frame else {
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
            let paired = if scene_gen != self.last_scene_gen || heartbeat_due {
                let latest = crate::win32_apps::enumerate_detected_apps(std::process::id());
                let p = (self.last_post_apps.clone(), latest.clone());
                self.last_post_apps = latest;
                self.last_post_at = Some(Instant::now());
                self.last_paired_apps = p.clone();
                p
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
                work_started,
                paired_apps: Some(paired),
            }));
        };

        let work_started = Instant::now();
        if let Ok(content_size) = frame.ContentSize() {
            if content_size.Width > 0
                && content_size.Height > 0
                && (content_size.Width != self.pool_size.Width
                    || content_size.Height != self.pool_size.Height)
            {
                let _ = self.frame_pool.Recreate(
                    &self.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    content_size,
                );
                self.pool_size = content_size;
            }
        }

        let surface = frame.Surface().map_err(|_| ())?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|_| ())?;
        let tex: ID3D11Texture2D = access.GetInterface().map_err(|_| ())?;

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut desc);
        self.phys_w = desc.Width;
        self.phys_h = desc.Height;

        let (out_w, out_h) = if max_width > 0 && desc.Width > max_width {
            let scale = max_width as f32 / desc.Width as f32;
            let th = ((desc.Height as f32) * scale).round().max(1.0) as u32;
            (max_width, th)
        } else {
            (desc.Width, desc.Height)
        };

        let use_gpu_scale =
            self.ensure_downscaler(desc.Width, desc.Height, out_w, out_h, desc.Format);
        let (copy_w, copy_h) = if use_gpu_scale {
            (out_w, out_h)
        } else {
            (desc.Width, desc.Height)
        };

        if !self.ensure_staging_pair(copy_w, copy_h, desc.Format) {
            return Ok(None);
        }

        let pre_apps: Vec<DetectedApp> = if let Some(hint) = pre_apps_hint {
            hint.to_vec()
        } else if self
            .last_post_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(45))
        {
            self.last_post_apps.clone()
        } else {
            crate::win32_apps::enumerate_detected_apps(std::process::id())
        };

        let w_idx = self.write_idx;
        let r_idx = 1 - w_idx;
        let copied = if let Some(ref write_tex) = self.staging[w_idx] {
            if use_gpu_scale {
                if let Some(scaled) = self.downscaler.as_ref().and_then(|ds| ds.scale(&tex)) {
                    self.context.CopyResource(write_tex, scaled);
                    true
                } else {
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
        drop(tex);
        drop(access);
        drop(surface);
        drop(frame);

        if !copied {
            return Ok(None);
        }
        self.staging_ready[w_idx] = true;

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
}

#[cfg(windows)]
struct ThreadWgcState {
    capturer: Option<WgcDesktopCapturer>,
    retry_after: Option<Instant>,
}

#[cfg(windows)]
thread_local! {
    static WGC_CAPTURER: std::cell::RefCell<ThreadWgcState> = const {
        std::cell::RefCell::new(ThreadWgcState {
            capturer: None,
            retry_after: None,
        })
    };
}

#[cfg(windows)]
fn capture_primary_desktop_wgc(
    max_width: u32,
    pre_apps_hint: Option<&[DetectedApp]>,
    scene_gen: u64,
    skip_if_unchanged: bool,
) -> (Option<RawDesktopFrame>, bool) {
    WGC_CAPTURER.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.capturer.is_none() {
            if let Some(until) = st.retry_after {
                if Instant::now() < until {
                    return (None, false);
                }
            }
            st.capturer = unsafe { WgcDesktopCapturer::try_new() };
            if st.capturer.is_none() {
                st.retry_after = Some(Instant::now() + Duration::from_secs(15));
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
            Ok(None) => (None, true),
            Err(()) => {
                st.capturer = None;
                st.retry_after = Some(Instant::now() + Duration::from_millis(500));
                (None, false)
            }
        }
    })
}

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
fn capture_primary_desktop_dxgi(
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

#[cfg(windows)]
struct ReusableCaptureSurface {
    mem_dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    old_obj: windows::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *const u8,
    width: i32,
    height: i32,
}

#[cfg(windows)]
impl ReusableCaptureSurface {
    fn empty() -> Self {
        Self {
            mem_dc: windows::Win32::Graphics::Gdi::HDC::default(),
            bitmap: windows::Win32::Graphics::Gdi::HBITMAP::default(),
            old_obj: windows::Win32::Graphics::Gdi::HGDIOBJ::default(),
            bits: std::ptr::null(),
            width: 0,
            height: 0,
        }
    }

    unsafe fn ensure(
        &mut self,
        screen_dc: windows::Win32::Graphics::Gdi::HDC,
        width: i32,
        height: i32,
    ) -> bool {
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
            SetStretchBltMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, COLORONCOLOR, DIB_RGB_COLORS,
        };

        if !self.mem_dc.is_invalid()
            && !self.bitmap.is_invalid()
            && !self.bits.is_null()
            && self.width == width
            && self.height == height
        {
            return true;
        }

        self.release();

        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down 32bpp BGRA DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return false;
        };
        if bitmap.is_invalid() || bits_ptr.is_null() {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(bitmap);
            }
            let _ = DeleteDC(mem_dc);
            return false;
        }

        let old_obj = SelectObject(mem_dc, bitmap);
        let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
        self.mem_dc = mem_dc;
        self.bitmap = bitmap;
        self.old_obj = old_obj;
        self.bits = bits_ptr.cast::<u8>();
        self.width = width;
        self.height = height;
        true
    }

    unsafe fn release(&mut self) {
        use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        if !self.mem_dc.is_invalid() {
            if !self.old_obj.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                self.old_obj = Default::default();
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap);
                self.bitmap = Default::default();
            }
            let _ = DeleteDC(self.mem_dc);
            self.mem_dc = Default::default();
        }
        self.bits = std::ptr::null();
        self.width = 0;
        self.height = 0;
    }
}

#[cfg(windows)]
impl Drop for ReusableCaptureSurface {
    fn drop(&mut self) {
        unsafe {
            self.release();
        }
    }
}

#[cfg(windows)]
thread_local! {
    static CAPTURE_SURFACE: std::cell::RefCell<ReusableCaptureSurface> =
        std::cell::RefCell::new(ReusableCaptureSurface::empty());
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
        capture_primary_desktop_wgc(max_width, pre_apps_hint, scene_gen, skip_if_unchanged);
    if wgc_active && (wgc_frame.is_some() || skip_if_unchanged) {
        return wgc_frame;
    }
    let (frame, dxgi_active) =
        capture_primary_desktop_dxgi(max_width, pre_apps_hint, scene_gen, skip_if_unchanged);
    if dxgi_active && (frame.is_some() || skip_if_unchanged) {
        return frame;
    }
    capture_primary_desktop_gdi_bgra(max_width)
}

#[cfg(windows)]
fn capture_primary_desktop_gdi_bgra(max_width: u32) -> Option<RawDesktopFrame> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, GdiFlush, GetDC, GetDeviceCaps, ReleaseDC, StretchBlt, DESKTOPHORZRES,
        DESKTOPVERTRES, HORZRES, SRCCOPY, VERTRES,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }

        let phys_w = GetDeviceCaps(screen_dc, DESKTOPHORZRES);
        let phys_h = GetDeviceCaps(screen_dc, DESKTOPVERTRES);
        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);

        let full_w = if phys_w > 0 {
            phys_w
        } else {
            GetSystemMetrics(SM_CXSCREEN)
        };
        let full_h = if phys_h > 0 {
            phys_h
        } else {
            GetSystemMetrics(SM_CYSCREEN)
        };

        if full_w <= 0 || full_h <= 0 {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }

        let src_w = if log_w > 0 { log_w } else { full_w };
        let src_h = if log_h > 0 { log_h } else { full_h };

        let (out_w, out_h) = if max_width > 0 && (full_w as u32) > max_width {
            let scale = max_width as f32 / full_w as f32;
            let th = ((full_h as f32) * scale).round().max(1.0) as i32;
            (max_width as i32, th)
        } else {
            (full_w, full_h)
        };

        let bgra = CAPTURE_SURFACE.with(|cell| {
            let mut surf = cell.borrow_mut();
            if !surf.ensure(screen_dc, out_w, out_h) {
                return None;
            }
            let blt_ok = if src_w != out_w || src_h != out_h {
                StretchBlt(
                    surf.mem_dc,
                    0,
                    0,
                    out_w,
                    out_h,
                    screen_dc,
                    0,
                    0,
                    src_w,
                    src_h,
                    SRCCOPY,
                )
                .as_bool()
            } else {
                BitBlt(surf.mem_dc, 0, 0, out_w, out_h, screen_dc, 0, 0, SRCCOPY).is_ok()
            };
            if !blt_ok {
                return None;
            }
            let _ = GdiFlush();

            let byte_len = (out_w as usize) * (out_h as usize) * 4;
            let src = std::slice::from_raw_parts(surf.bits, byte_len);
            let mut dst = src.to_vec();
            for px in dst.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
            Some(dst)
        });

        let _ = ReleaseDC(None, screen_dc);
        let bgra = bgra?;

        Some(RawDesktopFrame {
            bgra,
            width: out_w as u32,
            height: out_h as u32,
            phys_width: full_w as u32,
            phys_height: full_h as u32,
            work_started: Instant::now(),
            paired_apps: None,
        })
    }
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

/// Captures ONLY the Windows taskbar clock rectangle from the live desktop and patches it
/// directly into the frozen framebuffer so the clock keeps ticking in real time while the rest
/// of the screen and cursor stay 100% frozen.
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
        let bmp = CreateCompatibleBitmap(screen_dc, dw, dh);
        let old = SelectObject(mem_dc, bmp);

        let _ = SetStretchBltMode(mem_dc, COLORONCOLOR);
        let ok = StretchBlt(
            mem_dc, 0, 0, dw, dh, screen_dc, src_x, src_y, src_w, src_h, SRCCOPY,
        )
        .as_bool();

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
            let mut bgra = vec![0u8; (dw * dh * 4) as usize];
            let lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                dh as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines > 0 {
                let stride = frozen.width as usize;
                let row_bytes = (dw as usize) * 4;
                for py in 0..(dh as usize) {
                    let s_off = py * row_bytes;
                    let d_off = ((dy0 as usize + py) * stride + (dx0 as usize)) * 4;
                    frozen.bgra[d_off..d_off + row_bytes]
                        .copy_from_slice(&bgra[s_off..s_off + row_bytes]);
                    for px in frozen.bgra[d_off..d_off + row_bytes].as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                }
                patched = true;
            }
        }

        SelectObject(mem_dc, old);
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

/// Converts tightly packed RGBA pixels into top-down BGRA pixels for Win32 / D3D11.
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
/// the live Windows taskbar clock pixels were refreshed (saving 16x CPU/memory when frozen!).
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

#[cfg(windows)]
struct CachedOccludedWindow {
    width: i32,
    height: i32,
    bgra: std::sync::Arc<Vec<u8>>,
    captured_at: Instant,
    refreshing: bool,
}

#[cfg(windows)]
fn capture_occluded_window_bgra(hwnd_raw: isize, tw: i32, th: i32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    if tw <= 0 || th <= 0 {
        return None;
    }

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return None;
        }
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 0 || raw_h <= 0 {
            return None;
        }

        let mut ext = RECT::default();
        let (crop_x, crop_y, crop_w, crop_h) = if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            let cx = (ext.left - wr.left).clamp(0, raw_w - 1);
            let cy = (ext.top - wr.top).clamp(0, raw_h - 1);
            let cw = (ext.right - ext.left).clamp(1, raw_w - cx);
            let ch = (ext.bottom - ext.top).clamp(1, raw_h - cy);
            (cx, cy, cw, ch)
        } else {
            (0, 0, raw_w, raw_h)
        };

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }

        let src_dc = CreateCompatibleDC(screen_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, raw_w, raw_h);
        let old_src = SelectObject(src_dc, src_bmp);

        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut result = None;
        if ok {
            let scaled_dc = CreateCompatibleDC(screen_dc);
            let scaled_bmp = CreateCompatibleBitmap(screen_dc, tw, th);
            let old_scaled = SelectObject(scaled_dc, scaled_bmp);

            let _ = SetStretchBltMode(scaled_dc, COLORONCOLOR);
            let blt = StretchBlt(
                scaled_dc, 0, 0, tw, th, src_dc, crop_x, crop_y, crop_w, crop_h, SRCCOPY,
            )
            .as_bool();

            if blt {
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: tw,
                        biHeight: -th,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bgra = vec![0u8; (tw * th * 4) as usize];
                let lines = GetDIBits(
                    scaled_dc,
                    scaled_bmp,
                    0,
                    th as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );

                if lines > 0
                    && bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .step_by(16)
                        .any(|px| px[0] > 4 || px[1] > 4 || px[2] > 4)
                {
                    for px in bgra.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    result = Some(bgra);
                }
            }

            SelectObject(scaled_dc, old_scaled);
            let _ = DeleteObject(scaled_bmp);
            let _ = DeleteDC(scaled_dc);
        }

        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(None, screen_dc);
        result
    }
}

/// Non-blocking async-cached version of occluded lower-window compositing (`Hide` mode).
/// NEVER runs synchronous `PrintWindow(PW_RENDERFULLCONTENT)` on the 120 FPS hot path (which
/// stalls Windows DWM & underlying apps down to ~30 FPS!). Instead, blits cached BGRA pixels
/// in <0.05ms and refreshes each occluded HWND asynchronously at most once every 250ms.
#[cfg(windows)]
fn composite_window_into_clip_bgra(
    hwnd_raw: isize,
    win_scaled_rect: WindowRect,
    clip_rect: WindowRect,
    dst_bgra: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};

    let ix0 = win_scaled_rect.x.max(clip_rect.x).max(0);
    let iy0 = win_scaled_rect.y.max(clip_rect.y).max(0);
    let ix1 = (win_scaled_rect.x + win_scaled_rect.width)
        .min(clip_rect.x + clip_rect.width)
        .min(dst_w as i32);
    let iy1 = (win_scaled_rect.y + win_scaled_rect.height)
        .min(clip_rect.y + clip_rect.height)
        .min(dst_h as i32);

    if ix1 <= ix0 || iy1 <= iy0 || win_scaled_rect.width <= 0 || win_scaled_rect.height <= 0 {
        return;
    }

    static CACHE: OnceLock<Mutex<HashMap<isize, CachedOccludedWindow>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let tw = win_scaled_rect.width;
    let th = win_scaled_rect.height;

    let (cached_pixels, should_spawn) = {
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 24 {
            let now = Instant::now();
            map.retain(|_, v| now.duration_since(v.captured_at) < Duration::from_secs(5));
        }
        match map.get_mut(&hwnd_raw) {
            Some(entry) => {
                let stale = entry.width != tw
                    || entry.height != th
                    || entry.captured_at.elapsed() >= Duration::from_millis(250);
                let spawn = stale && !entry.refreshing;
                if spawn {
                    entry.refreshing = true;
                }
                let pix = (entry.width == tw && entry.height == th && !entry.bgra.is_empty())
                    .then(|| Arc::clone(&entry.bgra));
                (pix, spawn)
            }
            None => {
                map.insert(
                    hwnd_raw,
                    CachedOccludedWindow {
                        width: 0,
                        height: 0,
                        bgra: Arc::new(Vec::new()),
                        captured_at: Instant::now()
                            .checked_sub(Duration::from_secs(1))
                            .unwrap_or_else(Instant::now),
                        refreshing: true,
                    },
                );
                (None, true)
            }
        }
    };

    if should_spawn {
        std::thread::spawn(move || {
            let captured = capture_occluded_window_bgra(hwnd_raw, tw, th);
            let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bgra) = captured {
                map.insert(
                    hwnd_raw,
                    CachedOccludedWindow {
                        width: tw,
                        height: th,
                        bgra: Arc::new(bgra),
                        captured_at: Instant::now(),
                        refreshing: false,
                    },
                );
            } else if let Some(entry) = map.get_mut(&hwnd_raw) {
                entry.captured_at = Instant::now();
                entry.refreshing = false;
            }
        });
    }

    if let Some(bgra) = cached_pixels {
        let dst_stride = dst_w as usize;
        let src_stride = tw as usize;
        let copy_w = (ix1 - ix0) as usize;
        let sx0 = (ix0 - win_scaled_rect.x) as usize;
        let dx0 = ix0 as usize;
        for y in iy0..iy1 {
            let sy = (y - win_scaled_rect.y) as usize;
            let s_off = (sy * src_stride + sx0) * 4;
            let d_off = (y as usize * dst_stride + dx0) * 4;
            if s_off + copy_w * 4 <= bgra.len() && d_off + copy_w * 4 <= dst_bgra.len() {
                dst_bgra[d_off..d_off + copy_w * 4]
                    .copy_from_slice(&bgra[s_off..s_off + copy_w * 4]);
            }
        }
    }
}

#[cfg(not(windows))]
fn composite_window_into_clip_bgra(
    _hwnd_raw: isize,
    _win_scaled_rect: WindowRect,
    _clip_rect: WindowRect,
    _dst_bgra: &mut [u8],
    _dst_w: u32,
    _dst_h: u32,
) {
}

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

    let byte_len = (dim * dim * 4) as usize;
    let mem_dc = CreateCompatibleDC(screen_dc);
    let bmp = CreateCompatibleBitmap(screen_dc, dim, dim);
    let old = SelectObject(mem_dc, bmp);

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

    // Dual-pass black + white background render extracts exact premultiplied alpha AND XOR masks
    let mut on_black = vec![0u8; byte_len];
    let _ = SetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        on_black.as_ptr().cast(),
        &bmi,
        DIB_RGB_COLORS,
    );
    let _ = DrawIconEx(mem_dc, 0, 0, hicon, dim, dim, 0, None, DI_NORMAL);
    let _ = GetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        Some(on_black.as_mut_ptr().cast()),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    let mut on_white = vec![255u8; byte_len];
    let _ = SetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        on_white.as_ptr().cast(),
        &bmi,
        DIB_RGB_COLORS,
    );
    let _ = DrawIconEx(mem_dc, 0, 0, hicon, dim, dim, 0, None, DI_NORMAL);
    let _ = GetDIBits(
        mem_dc,
        bmp,
        0,
        dim as u32,
        Some(on_white.as_mut_ptr().cast()),
        &mut bmi,
        DIB_RGB_COLORS,
    );

    SelectObject(mem_dc, old);
    let _ = DeleteObject(bmp);
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(None, screen_dc);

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
fn overlay_live_cursor_bgra(bgra: &mut [u8], width: u32, height: u32, phys_w: u32, phys_h: u32) {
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
fn overlay_live_cursor_bgra(
    _bgra: &mut [u8],
    _width: u32,
    _height: u32,
    _phys_w: u32,
    _phys_h: u32,
) {
}

fn scale_rect(rect: WindowRect, sx: f32, sy: f32) -> WindowRect {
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
///   taskbars anchored left) so the audience taskbar looks 100% native!
pub fn compact_taskbar_icons(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    buttons: &[(WindowRect, bool)],
    taskbar_rect: Option<WindowRect>,
) {
    if !buttons.iter().any(|&(_, hidden)| hidden) {
        return;
    }

    let fw = width as i32;
    let fh = height as i32;
    let stride = width as usize;

    // Partition sorted buttons into contiguous horizontal clusters (gap <= 24px)
    let mut clusters: Vec<Vec<(WindowRect, bool)>> = Vec::new();
    for &(rect, hidden) in buttons {
        if !rect.is_valid() {
            continue;
        }
        let join_prev = clusters
            .last()
            .and_then(|c| c.last())
            .is_some_and(|(p, _)| {
                let gap = rect.x - (p.x + p.width);
                gap <= 24
            });
        if join_prev {
            if let Some(last) = clusters.last_mut() {
                last.push((rect, hidden));
            }
        } else {
            clusters.push(vec![(rect, hidden)]);
        }
    }

    let tb_valid = taskbar_rect.filter(WindowRect::is_valid);

    for cluster in clusters {
        if !cluster.iter().any(|&(_, hidden)| hidden) {
            continue;
        }

        let cx0 = cluster
            .iter()
            .map(|(r, _)| r.x)
            .min()
            .unwrap_or(0)
            .clamp(0, fw) as usize;
        let cx1 = cluster
            .iter()
            .map(|(r, _)| r.x + r.width)
            .max()
            .unwrap_or(0)
            .clamp(0, fw) as usize;
        if cx1 <= cx0 {
            continue;
        }

        let (tb_y0, tb_y1) = match tb_valid {
            Some(tb) => (
                tb.y.clamp(0, fh) as usize,
                (tb.y + tb.height).clamp(0, fh) as usize,
            ),
            None => (
                cluster
                    .iter()
                    .map(|(r, _)| r.y)
                    .min()
                    .unwrap_or(0)
                    .clamp(0, fh) as usize,
                cluster
                    .iter()
                    .map(|(r, _)| r.y + r.height)
                    .max()
                    .unwrap_or(0)
                    .clamp(0, fh) as usize,
            ),
        };
        let fill_y0 = (tb_y0 + 1).min(tb_y1);
        let band_h = tb_y1.saturating_sub(fill_y0);
        let cluster_w = cx1 - cx0;
        if band_h == 0 || cluster_w == 0 {
            continue;
        }

        // Snapshot original cluster pixels so we can cleanly re-blit kept buttons without overlap corruption
        let mut scratch = vec![0u8; cluster_w * band_h * 4];
        for row in 0..band_h {
            let src_start = ((fill_y0 + row) * stride + cx0) * 4;
            let dst_start = row * cluster_w * 4;
            scratch[dst_start..dst_start + cluster_w * 4]
                .copy_from_slice(&rgba[src_start..src_start + cluster_w * 4]);
        }

        // Sample 6 clean taskbar background pixels strictly OUTSIDE `[cx0..cx1)`
        let max_x = width.saturating_sub(1) as usize;
        let mid_y = (fill_y0 + band_h / 2).min(height.saturating_sub(1) as usize);
        let top_y = fill_y0.min(height.saturating_sub(1) as usize);
        let sample_pts = [
            (cx0.saturating_sub(3), mid_y),
            (cx0.saturating_sub(8), top_y),
            (cx0.saturating_sub(14), mid_y),
            ((cx1 + 2).min(max_x), mid_y),
            ((cx1 + 7).min(max_x), top_y),
            ((cx1 + 13).min(max_x), mid_y),
        ];
        let mut rs = [0u8; 6];
        let mut gs = [0u8; 6];
        let mut bs = [0u8; 6];
        for (i, &(sx, sy)) in sample_pts.iter().enumerate() {
            let idx = (sy * stride + sx) * 4;
            rs[i] = rgba[idx];
            gs[i] = rgba[idx + 1];
            bs[i] = rgba[idx + 2];
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let bg = [rs[3], gs[3], bs[3], 255];

        // Clear the entire cluster band to the clean taskbar background color
        for y in fill_y0..tb_y1 {
            for x in cx0..cx1 {
                let idx = (y * stride + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&bg);
            }
        }

        let kept: Vec<WindowRect> = cluster
            .iter()
            .filter_map(|&(r, hidden)| (!hidden).then_some(r))
            .collect();
        if kept.is_empty() {
            continue;
        }

        // Preserve native inter-button pixel spacing (median adjacent gap inside this cluster)
        let mut gaps: Vec<usize> = cluster
            .windows(2)
            .filter_map(|w| {
                let g = w[1].0.x - (w[0].0.x + w[0].0.width);
                (g >= 0).then_some((g as usize).min(12))
            })
            .collect();
        let std_gap = if gaps.is_empty() {
            0
        } else {
            gaps.sort_unstable();
            gaps[gaps.len() / 2]
        };

        let kept_widths: Vec<usize> = kept
            .iter()
            .map(|r| {
                let bx0 = r.x.clamp(0, fw) as usize;
                let bx1 = (r.x + r.width).clamp(0, fw) as usize;
                bx1.saturating_sub(bx0)
            })
            .collect();
        let compacted_w: usize =
            kept_widths.iter().sum::<usize>() + std_gap * kept.len().saturating_sub(1);

        let is_left_aligned = tb_valid.is_some_and(|tb| {
            let tb_x = tb.x.max(0) as usize;
            let tb_w = tb.width.max(1) as usize;
            cx0 < tb_x + tb_w / 8
        });

        let mut dst_x = if is_left_aligned {
            cx0
        } else {
            cx0 + cluster_w.saturating_sub(compacted_w) / 2
        };

        for (btn, bw) in kept.iter().zip(kept_widths.iter().copied()) {
            if bw == 0 {
                continue;
            }
            let src_rel_x = (btn.x.clamp(0, fw) as usize).saturating_sub(cx0);
            let copy_w = bw
                .min(cluster_w.saturating_sub(src_rel_x))
                .min((width as usize).saturating_sub(dst_x));
            if copy_w == 0 {
                break;
            }
            for row in 0..band_h {
                let s_off = (row * cluster_w + src_rel_x) * 4;
                let d_off = ((fill_y0 + row) * stride + dst_x) * 4;
                rgba[d_off..d_off + copy_w * 4]
                    .copy_from_slice(&scratch[s_off..s_off + copy_w * 4]);
            }
            dst_x = dst_x.saturating_add(bw + std_gap);
        }
    }
}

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

fn encode_pixels_to_preview_scaled(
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

pub struct RedactedRawFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    pub masked_regions: usize,
    pub latency_ms: f32,
    /// Optional unredacted compact BGRA copy (with live cursor) produced ONLY while the user is
    /// actively viewing the `My screen` preview tab — zero extra desktop capture!
    pub local_unredacted_bgra: Option<(Vec<u8>, u32, u32)>,
}

/// Fast single-pass zero-swizzle downsample from BGRA into compact `max_width` BGRA.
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

pub struct CaptureRequest<'a> {
    pub rules: &'a [ProtectionRule],
    pub detected_apps: &'a [DetectedApp],
    pub safe_screen_visible_rects: &'a [WindowRect],
    pub taskbar_rect: Option<WindowRect>,
    pub taskbar_clock_rect: Option<WindowRect>,
    pub taskbar_buttons: &'a [TaskbarAppButton],
    pub hide_openscreen_taskbar: bool,
    pub strategy: ProtectionStrategy,
    pub cover_style: CoverStyle,
    pub hide_notifications: bool,
    pub drop_if_mid_capture_appearance: bool,
    /// When > 0, also extracts a compact unredacted BGRA copy at this max width BEFORE applying
    /// Blur/Cover/Hide so the `My screen` preview tab runs at high FPS without extra captures.
    pub capture_unredacted_local_max_width: u32,
    pub live: bool,
    pub panic_blackout: bool,
    pub audience_view: bool,
    pub max_width: u32,
}

#[derive(Debug, Clone)]
pub struct BracketedApps {
    pub apps: Vec<DetectedApp>,
    pub protected_transitioned: bool,
    pub protected_appeared_mid_capture: bool,
}

/// Resolves the effective redaction mode for `app` under the active `strategy` (`Blacklist` vs
/// `Allowlist` / Focus mode), prioritizing Windows Toast Notification Auto-Shield and explicit
/// browser-tab rules (`RuleCategory::Tab`).
pub fn resolve_effective_redaction_mode(
    app: &DetectedApp,
    rules: &[ProtectionRule],
    strategy: ProtectionStrategy,
    hide_notifications: bool,
) -> Option<RedactionMode> {
    if app.is_minimized || !app.rect.is_valid() {
        return None;
    }

    // 1. Notification Toast Auto-Shield: hide Windows toast popups automatically
    if is_windows_notification_toast(app) {
        return hide_notifications.then_some(RedactionMode::Hide);
    }

    // 2. Per-Tab browser rules take priority even when the browser itself is allowed!
    if let Some(tab_rule) = rules
        .iter()
        .find(|r| r.enabled && r.category == RuleCategory::Tab && r.matches_app(app))
    {
        return Some(tab_rule.mode);
    }

    // 3. App-level strategy: Blacklist ("Hide selected") vs Allowlist ("Show only selected")
    let matched_app_rule = rules
        .iter()
        .find(|r| r.enabled && r.category == RuleCategory::App && r.matches_app(app));

    match strategy {
        ProtectionStrategy::Blacklist => matched_app_rule.map(|r| r.mode),
        ProtectionStrategy::Allowlist => {
            if matched_app_rule.is_some() {
                None
            } else {
                Some(RedactionMode::Hide)
            }
        }
    }
}

/// Merges window snapshots taken immediately BEFORE (`pre`) and immediately AFTER (`post`) capture
/// so a protected window that unminimizes, launches, moves, or closes mid-capture can NEVER flash
/// unredacted on the audience stream or poison `CleanBackground`.
pub fn merge_bracketed_apps(
    pre: &[DetectedApp],
    post: &[DetectedApp],
    rules: &[ProtectionRule],
) -> BracketedApps {
    merge_bracketed_apps_with_strategy(pre, post, rules, ProtectionStrategy::Blacklist, true)
}

pub fn merge_bracketed_apps_with_strategy(
    pre: &[DetectedApp],
    post: &[DetectedApp],
    rules: &[ProtectionRule],
    strategy: ProtectionStrategy,
    hide_notifications: bool,
) -> BracketedApps {
    let is_visible_protected = |app: &DetectedApp| -> bool {
        resolve_effective_redaction_mode(app, rules, strategy, hide_notifications).is_some()
    };

    let pre_prot: Vec<(isize, WindowRect)> = pre
        .iter()
        .filter(|a| is_visible_protected(a))
        .map(|a| (a.hwnd, a.rect))
        .collect();
    let post_prot: Vec<(isize, WindowRect)> = post
        .iter()
        .filter(|a| is_visible_protected(a))
        .map(|a| (a.hwnd, a.rect))
        .collect();

    let protected_appeared_mid_capture = post_prot
        .iter()
        .any(|(hwnd, _)| !pre_prot.iter().any(|(ph, _)| ph == hwnd));
    let protected_transitioned = pre_prot != post_prot;

    // Prepend any pre-capture protected window whose rect/visibility changed ahead of `post`
    // so a protected window that was minimized/moved mid-capture can never be occluded by a
    // lower unprotected window that became topmost in `post` (zero-leak bracketed guarantee).
    let mut merged = Vec::with_capacity(pre.len() + post.len());
    for pre_app in pre.iter().filter(|a| is_visible_protected(a)) {
        let same_in_post = post_prot
            .iter()
            .any(|(hwnd, rect)| *hwnd == pre_app.hwnd && *rect == pre_app.rect);
        if !same_in_post {
            merged.push(pre_app.clone());
        }
    }
    merged.extend(post.iter().cloned());

    BracketedApps {
        apps: merged,
        protected_transitioned,
        protected_appeared_mid_capture,
    }
}

/// High-FPS native-BGRA redaction pipeline operating on an already-captured `RawDesktopFrame`.
/// Skips BGRA<->RGBA conversions, JPEG encoding, and synchronous `PrintWindow`/GDI stalls so
/// the Safe Screen mirror sustains up to 120 FPS with minimal CPU & zero 144Hz desktop lag!
pub fn redact_raw_bgra_frame(
    mut frame: RawDesktopFrame,
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
    started: Instant,
) -> Option<RedactedRawFrame> {
    // Build optional unredacted `My screen` copy BEFORE redaction (only when user views `My screen`!)
    let local_unredacted_bgra = if req.capture_unredacted_local_max_width > 0 {
        let (mut l_bgra, lw, lh) = downsample_bgra_to_bgra(
            &frame.bgra,
            frame.width,
            frame.height,
            req.capture_unredacted_local_max_width,
        );
        overlay_live_cursor_bgra(&mut l_bgra, lw, lh, frame.phys_width, frame.phys_height);
        Some((l_bgra, lw, lh))
    } else {
        None
    };

    // Use the exact slot-paired `(pre_apps, post_apps)` from DXGI double-buffering when available
    // (100% synchronized with `frame.bgra` even during rapid Alt-Tab multitasking!), or fall back
    // to immediate post-capture enumeration for the GDI path.
    let (effective_apps, protected_transitioned) = if req.live && req.audience_view {
        let bracketed = if let Some((ref pre_slot, ref post_slot)) = frame.paired_apps {
            merge_bracketed_apps_with_strategy(
                pre_slot,
                post_slot,
                req.rules,
                req.strategy,
                req.hide_notifications,
            )
        } else {
            let post_apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
            merge_bracketed_apps_with_strategy(
                req.detected_apps,
                &post_apps,
                req.rules,
                req.strategy,
                req.hide_notifications,
            )
        };
        if req.drop_if_mid_capture_appearance && bracketed.protected_appeared_mid_capture {
            return None;
        }
        (bracketed.apps, bracketed.protected_transitioned)
    } else {
        (req.detected_apps.to_vec(), false)
    };

    let sx = frame.width as f32 / frame.phys_width.max(1) as f32;
    let sy = frame.height as f32 / frame.phys_height.max(1) as f32;

    let safe_screen_scaled: Vec<WindowRect> = req
        .safe_screen_visible_rects
        .iter()
        .copied()
        .filter(WindowRect::is_valid)
        .map(|r| scale_rect(r, sx, sy))
        .filter(WindowRect::is_valid)
        .collect();

    struct ProtectedEntry {
        z_index: usize,
        mode: RedactionMode,
        visible_rects: Vec<WindowRect>,
    }

    struct UnprotectedEntry {
        z_index: usize,
        hwnd: isize,
        rect: WindowRect,
    }

    let mut upper_occluders: Vec<WindowRect> = Vec::new();
    let mut protected_entries: Vec<ProtectedEntry> = Vec::new();
    let mut unprotected_entries: Vec<UnprotectedEntry> = Vec::new();

    for (z_index, app) in effective_apps.iter().enumerate() {
        if app.is_minimized || !app.rect.is_valid() {
            continue;
        }
        let scaled = scale_rect(app.rect, sx, sy);
        if !scaled.is_valid() {
            continue;
        }

        let matched_mode =
            resolve_effective_redaction_mode(app, req.rules, req.strategy, req.hide_notifications);

        if let Some(mode) = matched_mode {
            let visible_rects = compute_visible_rects(scaled, &upper_occluders);
            if !visible_rects.is_empty() {
                protected_entries.push(ProtectedEntry {
                    z_index,
                    mode,
                    visible_rects,
                });
            }
            upper_occluders.push(scaled);
        } else {
            unprotected_entries.push(UnprotectedEntry {
                z_index,
                hwnd: app.hwnd,
                rect: scaled,
            });
            upper_occluders.push(scaled);
        }
    }

    let mut excluded_rects: Vec<WindowRect> = Vec::new();
    for entry in &protected_entries {
        excluded_rects.extend_from_slice(&entry.visible_rects);
    }
    excluded_rects.extend_from_slice(&safe_screen_scaled);
    // Throttled 4 Hz background refresh avoids copying 3.7 MB every 8.3ms frame!
    if req.audience_view && !protected_transitioned {
        clean_bg.update_outside_rects_throttled(
            &frame.bgra,
            frame.width,
            frame.height,
            &excluded_rects,
        );
    }

    for &ss_rect in &safe_screen_scaled {
        clean_bg.restore_rect(&mut frame.bgra, frame.width, frame.height, ss_rect);
    }

    let mut masked_regions = 0usize;

    if req.live && req.audience_view {
        if req.panic_blackout {
            apply_blackout(&mut frame.bgra);
            masked_regions = 1;
        } else {
            for entry in &protected_entries {
                for &vrect in &entry.visible_rects {
                    match entry.mode {
                        RedactionMode::Hide => {
                            clean_bg.restore_rect(
                                &mut frame.bgra,
                                frame.width,
                                frame.height,
                                vrect,
                            );

                            for lower in unprotected_entries
                                .iter()
                                .rev()
                                .filter(|u| u.z_index > entry.z_index)
                            {
                                composite_window_into_clip_bgra(
                                    lower.hwnd,
                                    lower.rect,
                                    vrect,
                                    &mut frame.bgra,
                                    frame.width,
                                    frame.height,
                                );
                            }
                        }
                        RedactionMode::Blur => {
                            apply_blur(&mut frame.bgra, frame.width, frame.height, vrect, 18);
                        }
                        RedactionMode::Cover => {
                            apply_cover_with_style_bgra(
                                &mut frame.bgra,
                                frame.width,
                                frame.height,
                                vrect,
                                req.cover_style,
                            );
                        }
                    }
                }
                masked_regions += 1;
            }

            if !req.taskbar_buttons.is_empty() {
                let tb_scaled = req
                    .taskbar_rect
                    .filter(WindowRect::is_valid)
                    .map(|t| scale_rect(t, sx, sy));
                let scaled_buttons: Vec<(WindowRect, bool)> = req
                    .taskbar_buttons
                    .iter()
                    .map(|btn| {
                        let hidden_by_rule = match req.strategy {
                            ProtectionStrategy::Blacklist => req.rules.iter().any(|r| {
                                taskbar_button_matches_rule_with_apps(btn, r, req.detected_apps)
                            }),
                            ProtectionStrategy::Allowlist => {
                                btn.is_app
                                    && !req.rules.iter().any(|r| {
                                        if !r.enabled || r.category != RuleCategory::App {
                                            return false;
                                        }
                                        let mut probe = r.clone();
                                        probe.mode = RedactionMode::Hide;
                                        taskbar_button_matches_rule_with_apps(
                                            btn,
                                            &probe,
                                            req.detected_apps,
                                        )
                                    })
                            }
                        };
                        let hidden = hidden_by_rule
                            || (req.hide_openscreen_taskbar && is_openscreen_taskbar_button(btn));
                        (scale_rect(btn.rect, sx, sy), hidden)
                    })
                    .collect();
                compact_taskbar_icons(
                    &mut frame.bgra,
                    frame.width,
                    frame.height,
                    &scaled_buttons,
                    tb_scaled,
                );
            }

            overlay_live_cursor_bgra(
                &mut frame.bgra,
                frame.width,
                frame.height,
                frame.phys_width,
                frame.phys_height,
            );
        }
    } else {
        overlay_live_cursor_bgra(
            &mut frame.bgra,
            frame.width,
            frame.height,
            frame.phys_width,
            frame.phys_height,
        );
    }

    let latency_ms = started.elapsed().as_secs_f32() * 1000.0;
    Some(RedactedRawFrame {
        bgra: frame.bgra,
        width: frame.width,
        height: frame.height,
        phys_width: frame.phys_width,
        phys_height: frame.phys_height,
        masked_regions,
        latency_ms,
        local_unredacted_bgra,
    })
}

/// Captures & redacts a raw native-BGRA frame (used by Freeze Screen & on-demand preview fallback).
pub fn capture_and_redact_raw(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<RedactedRawFrame> {
    let started = Instant::now();
    let work_max_w = req.max_width.clamp(480, 1280);
    let frame = capture_primary_desktop_bgra(work_max_w, Some(req.detected_apps), 0, false)?;
    redact_raw_bgra_frame(frame, req, clean_bg, started)
}

/// Captures, redacts, and encodes a JPEG `PreviewFrame` + `FrozenState` (used for Freeze Screen
/// snapshot and on-demand local/audience preview fallback when Safe Screen is closed).
pub fn capture_and_redact_with_frozen_state(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<(PreviewFrame, FrozenState)> {
    let raw = capture_and_redact_raw(req, clean_bg)?;
    let preview = encode_pixels_to_preview_scaled(
        &raw.bgra,
        raw.width,
        raw.height,
        req.max_width.clamp(480, 1280),
        true,
        raw.masked_regions,
        raw.latency_ms,
    )?;

    let frozen_state = FrozenState {
        bgra: raw.bgra,
        width: raw.width,
        height: raw.height,
        phys_width: raw.phys_width,
        phys_height: raw.phys_height,
        clock_phys_rect: req.taskbar_clock_rect,
        masked_regions: raw.masked_regions,
        last_clock_patch: Instant::now(),
        frame: preview.clone(),
    };

    Some((preview, frozen_state))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compact_taskbar_icons_closes_gap_and_recenters_centered_cluster() {
        // 60x10 frame, taskbar at y=6..10, background RGB=(24,24,24)
        let mut rgba = vec![24u8; 60 * 10 * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }

        // Centered cluster of 3 buttons (each 6px wide, 2px gap):
        // x=20..26 (Start, white), x=28..34 (Discord, purple - HIDDEN), x=36..42 (Chrome, red)
        // Cluster span: 20..42 (width 22). After hiding middle 6px button:
        // Kept width = 6 + 2 + 6 = 14 -> recentered start = 20 + (22 - 14) / 2 = 24!
        // Expected positions: Start at 24..30 (white), gap 30..32 (bg), Chrome at 32..38 (red).
        for y in 7..10 {
            for x in 20..26 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
            }
            for x in 28..34 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[88, 101, 242, 255]);
            }
            for x in 36..42 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[234, 67, 53, 255]);
            }
        }

        let taskbar = WindowRect {
            x: 0,
            y: 6,
            width: 60,
            height: 4,
        };
        let buttons = [
            (
                WindowRect {
                    x: 20,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                false,
            ),
            (
                WindowRect {
                    x: 28,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                true,
            ),
            (
                WindowRect {
                    x: 36,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                false,
            ),
        ];

        compact_taskbar_icons(&mut rgba, 60, 10, &buttons, Some(taskbar));

        // Outer margins of old cluster (x=21 and x=40) should now be clean taskbar background
        assert_eq!(
            &rgba[(8 * 60 + 21) * 4..(8 * 60 + 21) * 4 + 4],
            &[24, 24, 24, 255]
        );
        assert_eq!(
            &rgba[(8 * 60 + 40) * 4..(8 * 60 + 40) * 4 + 4],
            &[24, 24, 24, 255]
        );

        // Start shifted right to 24..30
        assert_eq!(
            &rgba[(8 * 60 + 26) * 4..(8 * 60 + 26) * 4 + 4],
            &[240, 240, 240, 255]
        );

        // 2px native gap at 30..32 (clean background, NO purple Discord pixels left!)
        assert_eq!(
            &rgba[(8 * 60 + 31) * 4..(8 * 60 + 31) * 4 + 4],
            &[24, 24, 24, 255]
        );

        // Chrome shifted left to 32..38 right next to Start — zero empty icon gap!
        assert_eq!(
            &rgba[(8 * 60 + 34) * 4..(8 * 60 + 34) * 4 + 4],
            &[234, 67, 53, 255]
        );
    }

    #[test]
    fn test_compact_taskbar_icons_slides_left_on_left_aligned_taskbar() {
        let mut rgba = vec![20u8; 60 * 10 * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }

        // Left-aligned cluster starting at x=2 (< 60/8 = 7):
        // x=2..8 (Start, white), x=10..16 (Discord, purple - HIDDEN), x=18..24 (Chrome, red)
        for y in 7..10 {
            for x in 2..8 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[240, 240, 240, 255]);
            }
            for x in 10..16 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[88, 101, 242, 255]);
            }
            for x in 18..24 {
                let idx = (y * 60 + x) * 4;
                rgba[idx..idx + 4].copy_from_slice(&[234, 67, 53, 255]);
            }
        }

        let taskbar = WindowRect {
            x: 0,
            y: 6,
            width: 60,
            height: 4,
        };
        let buttons = [
            (
                WindowRect {
                    x: 2,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                false,
            ),
            (
                WindowRect {
                    x: 10,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                true,
            ),
            (
                WindowRect {
                    x: 18,
                    y: 6,
                    width: 6,
                    height: 4,
                },
                false,
            ),
        ];

        compact_taskbar_icons(&mut rgba, 60, 10, &buttons, Some(taskbar));

        // Start stays anchored at x=2..8
        assert_eq!(
            &rgba[(8 * 60 + 4) * 4..(8 * 60 + 4) * 4 + 4],
            &[240, 240, 240, 255]
        );
        // Chrome slides directly left into Discord's old slot at x=10..16!
        assert_eq!(
            &rgba[(8 * 60 + 12) * 4..(8 * 60 + 12) * 4 + 4],
            &[234, 67, 53, 255]
        );
        // Old Chrome slot (x=18..24) is clean background
        assert_eq!(
            &rgba[(8 * 60 + 20) * 4..(8 * 60 + 20) * 4 + 4],
            &[20, 20, 20, 255]
        );
    }

    #[test]
    fn test_merge_bracketed_apps_catches_mid_capture_discord_unminimize() {
        use crate::models::{RedactionMode, RuleCategory};

        let discord_rule = ProtectionRule {
            id: "app-discord".into(),
            name: "Discord".into(),
            short_name: "Discord".into(),
            source_label: "Discord.exe".into(),
            match_process: Some("discord".into()),
            match_title_contains: Some("discord".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "discord".into(),
            enabled: true,
            mode: RedactionMode::Hide,
            pinned: false,
        };

        let pre = vec![DetectedApp {
            hwnd: 1001,
            pid: 55,
            process_name: "Discord.exe".into(),
            display_name: "Discord".into(),
            window_title: "Discord".into(),
            rect: WindowRect {
                x: -32000,
                y: -32000,
                width: 200,
                height: 30,
            },
            is_minimized: true,
            icon_key: "discord".into(),
        }];
        let post = vec![DetectedApp {
            hwnd: 1001,
            pid: 55,
            process_name: "Discord.exe".into(),
            display_name: "Discord".into(),
            window_title: "Discord".into(),
            rect: WindowRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1040,
            },
            is_minimized: false,
            icon_key: "discord".into(),
        }];

        let merged = merge_bracketed_apps(&pre, &post, std::slice::from_ref(&discord_rule));
        assert!(merged.protected_transitioned);
        assert!(merged.protected_appeared_mid_capture);
        assert!(merged
            .apps
            .iter()
            .any(|a| !a.is_minimized && discord_rule.matches_app(a)));

        // Stable frame (same rect pre & post) must NOT flag transition
        let stable = merge_bracketed_apps(&post, &post, std::slice::from_ref(&discord_rule));
        assert!(!stable.protected_transitioned);
        assert!(!stable.protected_appeared_mid_capture);

        // Disappearing mid-capture (visible in pre, minimized in post) must still include pre rect!
        let disappearing = merge_bracketed_apps(&post, &pre, std::slice::from_ref(&discord_rule));
        assert!(disappearing.protected_transitioned);
        assert!(!disappearing.protected_appeared_mid_capture);
        assert!(disappearing
            .apps
            .iter()
            .any(|a| !a.is_minimized && discord_rule.matches_app(a)));
    }

    #[test]
    fn test_merge_bracketed_apps_preserves_z_order_when_protected_minimizes_over_fullscreen_app() {
        let discord_rule = ProtectionRule {
            id: "app-discord".into(),
            name: "Discord".into(),
            short_name: "Discord".into(),
            source_label: "Discord.exe".into(),
            match_process: Some("discord".into()),
            match_title_contains: Some("discord".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "discord".into(),
            enabled: true,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        let discord_pre = DetectedApp {
            hwnd: 500,
            pid: 50,
            process_name: "Discord.exe".into(),
            display_name: "Discord".into(),
            window_title: "#general - Discord".into(),
            rect: WindowRect {
                x: 200,
                y: 120,
                width: 800,
                height: 600,
            },
            is_minimized: false,
            icon_key: "discord".into(),
        };
        let vscode_fullscreen = DetectedApp {
            hwnd: 501,
            pid: 51,
            process_name: "Code.exe".into(),
            display_name: "VS Code".into(),
            window_title: "main.rs - Visual Studio Code".into(),
            rect: WindowRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            is_minimized: false,
            icon_key: "code".into(),
        };

        let pre = vec![discord_pre.clone(), vscode_fullscreen.clone()];
        let post = vec![vscode_fullscreen.clone()];
        let bracketed = merge_bracketed_apps_with_strategy(
            &pre,
            &post,
            &[discord_rule],
            ProtectionStrategy::Blacklist,
            true,
        );

        assert!(bracketed.protected_transitioned);
        let discord_idx = bracketed
            .apps
            .iter()
            .position(|a| a.hwnd == discord_pre.hwnd)
            .expect("Discord must stay in merged list");
        let vscode_idx = bracketed
            .apps
            .iter()
            .position(|a| a.hwnd == vscode_fullscreen.hwnd)
            .expect("VS Code must stay in merged list");
        assert!(
            discord_idx < vscode_idx,
            "Changed pre-capture protected window must precede post-capture lower window so it is not occluded"
        );
    }

    #[test]
    fn test_encode_bgra_to_preview_scaled_downsamples_and_encodes_jpeg() {
        let w = 1280u32;
        let h = 720u32;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for px in bgra.as_chunks_mut::<4>().0 {
            px[0] = 30;
            px[1] = 120;
            px[2] = 200;
            px[3] = 255;
        }
        let preview = encode_bgra_to_preview_scaled(&bgra, w, h, 640, 2, 9.5)
            .expect("should encode 640px JPEG preview");
        assert_eq!(preview.width, 640);
        assert_eq!(preview.height, 360);
        assert_eq!(preview.masked_regions, 2);
        assert!(preview.data_url.starts_with("data:image/jpeg;base64,"));
    }

    #[test]
    fn test_downsample_bgra_strided_to_rgba_respects_row_pitch() {
        // 4x2 BGRA image with padded RowPitch = 24 bytes (16 bytes pixels + 8 bytes padding)
        let mut src = vec![0u8; 24 * 2];
        // Row 0: pure blue-channel=10, green=20, red=30 -> RGBA (30, 20, 10, 255)
        for x in 0..4 {
            let o = x * 4;
            src[o] = 10;
            src[o + 1] = 20;
            src[o + 2] = 30;
            src[o + 3] = 255;
        }
        // Row 1 (at offset 24): BGRA (100, 150, 200, 255) -> RGBA (200, 150, 100, 255)
        for x in 0..4 {
            let o = 24 + x * 4;
            src[o] = 100;
            src[o + 1] = 150;
            src[o + 2] = 200;
            src[o + 3] = 255;
        }

        let rgba = downsample_bgra_strided_to_rgba(&src, 4, 2, 24, 2, 2);
        assert_eq!(rgba.len(), 2 * 2 * 4);
        assert_eq!(&rgba[0..4], &[30, 20, 10, 255]);
        assert_eq!(&rgba[8..12], &[200, 150, 100, 255]);
    }

    #[test]
    fn test_downsample_rgba_to_bgra_scales_and_swaps_channels() {
        let mut rgba = vec![0u8; 8 * 4 * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[0] = 210; // R
            px[1] = 100; // G
            px[2] = 40; // B
            px[3] = 255;
        }
        let (bgra, ow, oh) = downsample_rgba_to_bgra(&rgba, 8, 4, 4);
        assert_eq!((ow, oh), (4, 2));
        assert_eq!(bgra.len(), 4 * 2 * 4);
        assert_eq!(&bgra[0..4], &[40, 100, 210, 255]);
    }

    #[test]
    fn test_copy_and_downsample_bgra_strided_preserve_channel_order() {
        // 4x2 BGRA with padded RowPitch = 24
        let mut src = vec![0u8; 24 * 2];
        for x in 0..4 {
            let o = x * 4;
            src[o..o + 4].copy_from_slice(&[10, 20, 30, 255]);
            let o2 = 24 + x * 4;
            src[o2..o2 + 4].copy_from_slice(&[100, 150, 200, 255]);
        }
        let copied = copy_bgra_strided_to_bgra(&src, 4, 2, 24);
        assert_eq!(copied.len(), 4 * 2 * 4);
        assert_eq!(&copied[0..4], &[10, 20, 30, 255]);
        assert_eq!(&copied[16..20], &[100, 150, 200, 255]);

        let down = downsample_bgra_strided_to_bgra(&src, 4, 2, 24, 2, 2);
        assert_eq!(down.len(), 2 * 2 * 4);
        assert_eq!(&down[0..4], &[10, 20, 30, 255]);
        assert_eq!(&down[8..12], &[100, 150, 200, 255]);

        let (compact, ow, oh) = downsample_bgra_to_bgra(&copied, 4, 2, 2);
        assert_eq!((ow, oh), (2, 1));
        assert_eq!(&compact[0..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn test_resolve_effective_mode_handles_allowlist_tab_priority_and_toast_shield() {
        let chrome_allowed = ProtectionRule {
            id: "app-chrome".into(),
            name: "Chrome".into(),
            short_name: "Chrome".into(),
            source_label: "chrome.exe".into(),
            match_process: Some("chrome".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "chrome".into(),
            enabled: true,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        let yt_tab_blur = ProtectionRule {
            id: "tab-youtube".into(),
            name: "YouTube".into(),
            short_name: "YouTube".into(),
            source_label: "Browser tab".into(),
            match_process: None,
            match_title_contains: Some("youtube".into()),
            match_any: false,
            category: RuleCategory::Tab,
            icon_key: "youtube".into(),
            enabled: true,
            mode: RedactionMode::Blur,
            pinned: false,
        };
        let rules = [chrome_allowed, yt_tab_blur];

        let chrome_docs = DetectedApp {
            hwnd: 1,
            pid: 10,
            process_name: "chrome.exe".into(),
            display_name: "Chrome".into(),
            window_title: "Project Plan - Google Docs - Google Chrome".into(),
            rect: WindowRect {
                x: 0,
                y: 0,
                width: 1280,
                height: 800,
            },
            is_minimized: false,
            icon_key: "chrome".into(),
        };
        let chrome_yt = DetectedApp {
            window_title: "Music - YouTube - Google Chrome".into(),
            ..chrome_docs.clone()
        };
        let random_whatsapp = DetectedApp {
            hwnd: 2,
            pid: 20,
            process_name: "WhatsApp.Root.exe".into(),
            display_name: "WhatsApp".into(),
            window_title: "WhatsApp".into(),
            rect: WindowRect {
                x: 100,
                y: 100,
                width: 900,
                height: 700,
            },
            is_minimized: false,
            icon_key: "whatsapp".into(),
        };
        let toast = DetectedApp {
            hwnd: 3,
            pid: 30,
            process_name: "ShellExperienceHost.exe".into(),
            display_name: "ShellExperienceHost".into(),
            window_title: "New notification".into(),
            rect: WindowRect {
                x: 1500,
                y: 900,
                width: 380,
                height: 140,
            },
            is_minimized: false,
            icon_key: "appWindow".into(),
        };

        assert_eq!(
            resolve_effective_redaction_mode(
                &chrome_docs,
                &rules,
                ProtectionStrategy::Allowlist,
                true
            ),
            None
        );
        assert_eq!(
            resolve_effective_redaction_mode(
                &chrome_yt,
                &rules,
                ProtectionStrategy::Allowlist,
                true
            ),
            Some(RedactionMode::Blur)
        );
        assert_eq!(
            resolve_effective_redaction_mode(
                &random_whatsapp,
                &rules,
                ProtectionStrategy::Allowlist,
                true
            ),
            Some(RedactionMode::Hide)
        );
        assert_eq!(
            resolve_effective_redaction_mode(&toast, &rules, ProtectionStrategy::Blacklist, true),
            Some(RedactionMode::Hide)
        );
        assert_eq!(
            resolve_effective_redaction_mode(&toast, &rules, ProtectionStrategy::Blacklist, false),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore]
    fn bench_pipeline_stages() {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
            for ai in 0..8u32 {
                let Ok(adapter) = factory.EnumAdapters1(ai) else {
                    break;
                };
                let desc = adapter.GetDesc1().unwrap();
                let name = String::from_utf16_lossy(
                    &desc
                        .Description
                        .iter()
                        .copied()
                        .take_while(|&c| c != 0)
                        .collect::<Vec<u16>>(),
                );
                println!(
                    "ADAPTER {ai}: {name} | vendor=0x{:04x} | luid=0x{:08x}_{:08x}",
                    desc.VendorId, desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart
                );
                for oi in 0..8u32 {
                    let Ok(out) = adapter.EnumOutputs(oi) else {
                        break;
                    };
                    let od = out.GetDesc().unwrap();
                    let c = od.DesktopCoordinates;
                    println!(
                        "  OUTPUT {oi}: attached={} coords=({},{} -> {},{})",
                        od.AttachedToDesktop.as_bool(),
                        c.left,
                        c.top,
                        c.right,
                        c.bottom
                    );
                }
            }
        }

        let t0 = Instant::now();
        let apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
        let dt_enum = t0.elapsed().as_secs_f64() * 1000.0;
        println!(
            "enumerate_detected_apps: {:.3} ms ({} apps)",
            dt_enum,
            apps.len()
        );

        let t0 = Instant::now();
        let mut wgc = unsafe { WgcDesktopCapturer::try_new() };
        println!(
            "WgcDesktopCapturer::try_new: ok={} ({:.3} ms)",
            wgc.is_some(),
            t0.elapsed().as_secs_f64() * 1000.0
        );
        if let Some(ref mut c) = wgc {
            for i in 0..8 {
                let t = Instant::now();
                let res = unsafe { c.capture_bgra(1280, None, i as u64 + 1, false) };
                let dt = t.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "WGC frame {i}: {:.3} ms | ok={} | downscaler={} | disabled={} | staging={}x{}",
                    dt,
                    matches!(res, Ok(Some(_))),
                    c.downscaler.is_some(),
                    c.downscaler_disabled,
                    c.staging_w,
                    c.staging_h
                );
            }
        }
    }
}
