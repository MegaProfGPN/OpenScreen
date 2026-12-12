use crate::models::{
    CoverStyle, DetectedApp, PreviewFrame, ProtectionRule, ProtectionStrategy, RedactionMode,
    RuleCategory, WindowRect,
};
use crate::redactor::{
    apply_blackout, apply_blur, apply_cover_with_style, compute_visible_rects, CleanBackground,
};
use crate::win32_apps::{
    is_openscreen_taskbar_button, is_windows_notification_toast, taskbar_button_matches_rule,
    TaskbarAppButton,
};
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use std::time::{Duration, Instant};

pub struct RawDesktopFrame {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    /// When captured via double-buffered DXGI staging ring, carries the exact `(pre_apps, post_apps)`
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

/// Holds the frozen audience framebuffer (with locked screen + locked cursor) so that ONLY
/// the Windows taskbar clock region can be live-patched in real time while everything else stays frozen.
pub struct FrozenState {
    pub rgba: Vec<u8>,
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

#[cfg(windows)]
struct DxgiDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    dupl: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    /// Double-buffered staging ring: `CopyResource` writes into `staging[write_idx]` while CPU
    /// maps the ALREADY-FINISHED `staging[1 - write_idx]`, eliminating synchronous GPU DMA stalls.
    /// Each slot also stores its exact `(pre_apps, post_apps)` taken around its `CopyResource` so
    /// multitasking between Discord / Antigravity / Brave never has a 1-frame mask desync!
    staging: [Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>; 2],
    staging_ready: [bool; 2],
    slot_apps: [(Vec<DetectedApp>, Vec<DetectedApp>); 2],
    write_idx: usize,
    phys_w: u32,
    phys_h: u32,
    last_rgba: Vec<u8>,
    last_paired_apps: (Vec<DetectedApp>, Vec<DetectedApp>),
    last_out_w: u32,
    last_out_h: u32,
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

        // Scan every DXGI adapter/output so this works cleanly on both single-GPU and
        // Intel + NVIDIA/AMD Optimus hybrid laptops (preferring primary monitor at (0,0)).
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
                                    return Some(Self {
                                        device,
                                        context,
                                        dupl,
                                        staging: [None, None],
                                        staging_ready: [false, false],
                                        slot_apps: [
                                            (Vec::new(), Vec::new()),
                                            (Vec::new(), Vec::new()),
                                        ],
                                        write_idx: 0,
                                        phys_w: w,
                                        phys_h: h,
                                        last_rgba: Vec::new(),
                                        last_paired_apps: (Vec::new(), Vec::new()),
                                        last_out_w: 0,
                                        last_out_h: 0,
                                        has_frame: false,
                                    });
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
            return Some(Self {
                device,
                context,
                dupl,
                staging: [None, None],
                staging_ready: [false, false],
                slot_apps: [(Vec::new(), Vec::new()), (Vec::new(), Vec::new())],
                write_idx: 0,
                phys_w: w,
                phys_h: h,
                last_rgba: Vec::new(),
                last_paired_apps: (Vec::new(), Vec::new()),
                last_out_w: 0,
                last_out_h: 0,
                has_frame: false,
            });
        }

        None
    }

    unsafe fn ensure_staging_pair(
        &mut self,
        desc: &windows::Win32::Graphics::Direct3D11::D3D11_TEXTURE2D_DESC,
    ) -> bool {
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        };

        if let (Some(ref s0), Some(_)) = (&self.staging[0], &self.staging[1]) {
            let mut cur = D3D11_TEXTURE2D_DESC::default();
            s0.GetDesc(&mut cur);
            if cur.Width == desc.Width && cur.Height == desc.Height && cur.Format == desc.Format {
                return true;
            }
        }

        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: desc.SampleDesc,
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
        self.write_idx = 0;
        self.staging[0].is_some() && self.staging[1].is_some()
    }

    /// Captures one hardware desktop frame via double-buffered DXGI Desktop Duplication.
    /// `CopyResource` queues an async GPU DMA into `staging[write_idx]` paired with its exact
    /// `(pre_apps, post_apps)` window snapshot, while CPU maps the already-completed
    /// `staging[read_idx]` and returns its matching `(pre_apps, post_apps)` — zero GPU stall AND
    /// 100% pixel-to-window sync during rapid multitasking!
    unsafe fn capture(
        &mut self,
        max_width: u32,
        pre_apps: &[DetectedApp],
    ) -> Result<Option<RawDesktopFrame>, bool> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
        };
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
        let timeout_ms = if self.has_frame { 0 } else { 30 };

        match self
            .dupl
            .AcquireNextFrame(timeout_ms, &mut frame_info, &mut desktop_res)
        {
            Ok(()) => {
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

                if !self.ensure_staging_pair(&desc) {
                    let _ = self.dupl.ReleaseFrame();
                    return Ok(None);
                }

                let w_idx = self.write_idx;
                let r_idx = 1 - w_idx;
                if let Some(ref write_tex) = self.staging[w_idx] {
                    self.context.CopyResource(write_tex, &tex);
                    self.staging_ready[w_idx] = true;
                }
                let _ = self.dupl.ReleaseFrame();

                // Record post-capture window snapshot right after CopyResource for THIS slot
                let post_apps = crate::win32_apps::enumerate_detected_apps(std::process::id());
                self.slot_apps[w_idx] = (pre_apps.to_vec(), post_apps);

                let map_idx = if self.staging_ready[r_idx] {
                    r_idx
                } else {
                    w_idx
                };
                self.write_idx = r_idx;

                let Some(ref read_tex) = self.staging[map_idx] else {
                    return Ok(None);
                };

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                if self
                    .context
                    .Map(read_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .is_err()
                {
                    return Ok(None);
                }

                let row_pitch = mapped.RowPitch as usize;
                let total_bytes = row_pitch.saturating_mul(desc.Height as usize);
                let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
                let rgba = downsample_bgra_strided_to_rgba(
                    slice,
                    desc.Width,
                    desc.Height,
                    row_pitch,
                    out_w,
                    out_h,
                );
                self.context.Unmap(read_tex, 0);

                let paired = self.slot_apps[map_idx].clone();
                self.last_rgba = rgba.clone();
                self.last_paired_apps = paired.clone();
                self.last_out_w = out_w;
                self.last_out_h = out_h;
                self.has_frame = true;

                Ok(Some(RawDesktopFrame {
                    rgba,
                    width: out_w,
                    height: out_h,
                    phys_width: desc.Width,
                    phys_height: desc.Height,
                    paired_apps: Some(paired),
                }))
            }
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if self.has_frame && self.last_out_w == out_w && self.last_out_h == out_h {
                    Ok(Some(RawDesktopFrame {
                        rgba: self.last_rgba.clone(),
                        width: out_w,
                        height: out_h,
                        phys_width: self.phys_w,
                        phys_height: self.phys_h,
                        paired_apps: Some(self.last_paired_apps.clone()),
                    }))
                } else {
                    Ok(None)
                }
            }
            Err(err) if err.code() == DXGI_ERROR_ACCESS_LOST => Err(true),
            Err(_) => Err(false),
        }
    }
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
    pre_apps: &[DetectedApp],
) -> Option<RawDesktopFrame> {
    DXGI_CAPTURER.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.capturer.is_none() {
            if let Some(until) = st.retry_after {
                if Instant::now() < until {
                    return None;
                }
            }
            st.capturer = unsafe { DxgiDesktopCapturer::try_new() };
            if st.capturer.is_none() {
                st.retry_after = Some(Instant::now() + Duration::from_secs(3));
                return None;
            }
        }

        let res = unsafe { st.capturer.as_mut()?.capture(max_width, pre_apps) };
        match res {
            Ok(Some(frame)) => Some(frame),
            Ok(None) => None,
            Err(_lost) => {
                st.capturer = None;
                st.retry_after = Some(Instant::now() + Duration::from_millis(500));
                None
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

/// Captures the primary Windows desktop monitor via hardware **DXGI Desktop Duplication**
/// (`IDXGIOutputDuplication`, 2-8 ms / up to 60 FPS with zero DWM stall!), automatically
/// falling back to the reusable GDI `DIBSection` path if DXGI is unavailable (e.g. RDP).
#[cfg(windows)]
pub fn capture_primary_desktop_scaled(
    max_width: u32,
    pre_apps: &[DetectedApp],
) -> Option<RawDesktopFrame> {
    if let Some(frame) = capture_primary_desktop_dxgi(max_width, pre_apps) {
        return Some(frame);
    }
    capture_primary_desktop_gdi(max_width)
}

#[cfg(windows)]
fn capture_primary_desktop_gdi(max_width: u32) -> Option<RawDesktopFrame> {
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

        let rgba = CAPTURE_SURFACE.with(|cell| {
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
            let mut dst = Vec::with_capacity(byte_len);
            // Single-pass BGRA -> RGBA copy directly from DIBSection memory
            for px in src.as_chunks::<4>().0 {
                dst.push(px[2]);
                dst.push(px[1]);
                dst.push(px[0]);
                dst.push(255);
            }
            Some(dst)
        });

        let _ = ReleaseDC(None, screen_dc);
        let rgba = rgba?;

        Some(RawDesktopFrame {
            rgba,
            width: out_w as u32,
            height: out_h as u32,
            phys_width: full_w as u32,
            phys_height: full_h as u32,
            paired_apps: None,
        })
    }
}

#[cfg(not(windows))]
pub fn capture_primary_desktop_scaled(
    _max_width: u32,
    _pre_apps: &[DetectedApp],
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
                for py in 0..(dh as usize) {
                    for px in 0..(dw as usize) {
                        let s_idx = (py * dw as usize + px) * 4;
                        let d_idx = ((dy0 as usize + py) * stride + (dx0 as usize + px)) * 4;
                        frozen.rgba[d_idx] = bgra[s_idx + 2];
                        frozen.rgba[d_idx + 1] = bgra[s_idx + 1];
                        frozen.rgba[d_idx + 2] = bgra[s_idx];
                        frozen.rgba[d_idx + 3] = 255;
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
            if let Some(updated) = encode_rgba_to_preview(
                &frozen.rgba,
                frozen.width,
                frozen.height,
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

/// Captures a single lower-Z-order non-protected window via `PrintWindow(PW_RENDERFULLCONTENT)`
/// and composites ONLY the pixels that intersect `clip_rect` into `dst_rgba`.
/// This allows `Hide` mode on Safe Screen to reveal real windows sitting behind the hidden app
/// without ever touching or hiding the app on the user's own monitor.
#[cfg(windows)]
fn composite_window_into_clip(
    hwnd_raw: isize,
    win_scaled_rect: WindowRect,
    clip_rect: WindowRect,
    dst_rgba: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        ReleaseDC, SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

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

    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 0 || raw_h <= 0 {
            return;
        }

        // Crop out the invisible Windows 10/11 drop-shadow border so PrintWindow aligns 1:1
        // with `DWMWA_EXTENDED_FRAME_BOUNDS` used in `win_scaled_rect`.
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
            return;
        }

        let src_dc = CreateCompatibleDC(screen_dc);
        let src_bmp = CreateCompatibleBitmap(screen_dc, raw_w, raw_h);
        let old_src = SelectObject(src_dc, src_bmp);

        let ok = PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(hwnd, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        if ok {
            let tw = win_scaled_rect.width;
            let th = win_scaled_rect.height;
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

                let has_content = lines > 0 && bgra.iter().step_by(64).any(|&b| b > 4);

                if has_content {
                    let dst_stride = dst_w as usize;
                    let src_stride = tw as usize;
                    for y in iy0..iy1 {
                        let sy = (y - win_scaled_rect.y) as usize;
                        for x in ix0..ix1 {
                            let sx = (x - win_scaled_rect.x) as usize;
                            let s_idx = (sy * src_stride + sx) * 4;
                            let d_idx = (y as usize * dst_stride + x as usize) * 4;
                            dst_rgba[d_idx] = bgra[s_idx + 2];
                            dst_rgba[d_idx + 1] = bgra[s_idx + 1];
                            dst_rgba[d_idx + 2] = bgra[s_idx];
                            dst_rgba[d_idx + 3] = 255;
                        }
                    }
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
    }
}

#[cfg(not(windows))]
fn composite_window_into_clip(
    _hwnd_raw: isize,
    _win_scaled_rect: WindowRect,
    _clip_rect: WindowRect,
    _dst_rgba: &mut [u8],
    _dst_w: u32,
    _dst_h: u32,
) {
}

/// Composites the live Windows mouse cursor directly onto `rgba` (in a tiny patch around the cursor)
/// AFTER redaction so the cursor stays crisp in Safe Screen and freezes cleanly on Freeze Screen.
#[cfg(windows)]
fn overlay_live_cursor(rgba: &mut [u8], width: u32, height: u32, phys_w: u32, phys_h: u32) {
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
        GetDeviceCaps, ReleaseDC, SelectObject, SetDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
        DIB_RGB_COLORS, HORZRES, VERTRES,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, HICON,
        ICONINFO,
    };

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

        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }

        let log_w = GetDeviceCaps(screen_dc, HORZRES);
        let log_h = GetDeviceCaps(screen_dc, VERTRES);
        let denom_w = if log_w > 0 {
            log_w as f32
        } else {
            phys_w as f32
        };
        let denom_h = if log_h > 0 {
            log_h as f32
        } else {
            phys_h as f32
        };

        let hicon = HICON(ci.hCursor.0);
        let mut icon_info = ICONINFO::default();
        let (hot_x, hot_y) = if GetIconInfo(hicon, &mut icon_info).is_ok() {
            if !icon_info.hbmMask.is_invalid() {
                let _ = DeleteObject(icon_info.hbmMask);
            }
            if !icon_info.hbmColor.is_invalid() {
                let _ = DeleteObject(icon_info.hbmColor);
            }
            (icon_info.xHotspot as f32, icon_info.yHotspot as f32)
        } else {
            (0.0, 0.0)
        };

        let scale_x = width as f32 / denom_w;
        let scale_y = height as f32 / denom_h;
        let icon_scale = (width as f32 / phys_w as f32).clamp(0.5, 1.5);
        let cursor_dim = (32.0 * icon_scale).round().clamp(16.0, 48.0) as i32;

        let draw_x = (ci.ptScreenPos.x as f32 * scale_x - hot_x * icon_scale).round() as i32;
        let draw_y = (ci.ptScreenPos.y as f32 * scale_y - hot_y * icon_scale).round() as i32;

        let patch_x0 = draw_x.max(0);
        let patch_y0 = draw_y.max(0);
        let patch_x1 = (draw_x + cursor_dim + 16).min(width as i32);
        let patch_y1 = (draw_y + cursor_dim + 16).min(height as i32);

        let pw = patch_x1 - patch_x0;
        let ph = patch_y1 - patch_y0;
        if pw <= 0 || ph <= 0 {
            let _ = ReleaseDC(None, screen_dc);
            return;
        }

        let mut patch_bgra = vec![0u8; (pw * ph * 4) as usize];
        let stride = width as usize;
        for py in 0..(ph as usize) {
            for px in 0..(pw as usize) {
                let src_idx = ((patch_y0 as usize + py) * stride + (patch_x0 as usize + px)) * 4;
                let dst_idx = (py * pw as usize + px) * 4;
                patch_bgra[dst_idx] = rgba[src_idx + 2];
                patch_bgra[dst_idx + 1] = rgba[src_idx + 1];
                patch_bgra[dst_idx + 2] = rgba[src_idx];
                patch_bgra[dst_idx + 3] = 255;
            }
        }

        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmp = CreateCompatibleBitmap(screen_dc, pw, ph);
        let old = SelectObject(mem_dc, bmp);

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: pw,
                biHeight: -ph,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let _ = SetDIBits(
            mem_dc,
            bmp,
            0,
            ph as u32,
            patch_bgra.as_ptr().cast(),
            &bmi,
            DIB_RGB_COLORS,
        );

        let _ = DrawIconEx(
            mem_dc,
            draw_x - patch_x0,
            draw_y - patch_y0,
            hicon,
            cursor_dim,
            cursor_dim,
            0,
            None,
            DI_NORMAL,
        );

        GetDIBits(
            mem_dc,
            bmp,
            0,
            ph as u32,
            Some(patch_bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        for py in 0..(ph as usize) {
            for px in 0..(pw as usize) {
                let src_idx = (py * pw as usize + px) * 4;
                let dst_idx = ((patch_y0 as usize + py) * stride + (patch_x0 as usize + px)) * 4;
                rgba[dst_idx] = patch_bgra[src_idx + 2];
                rgba[dst_idx + 1] = patch_bgra[src_idx + 1];
                rgba[dst_idx + 2] = patch_bgra[src_idx];
                rgba[dst_idx + 3] = 255;
            }
        }

        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

#[cfg(not(windows))]
fn overlay_live_cursor(_rgba: &mut [u8], _width: u32, _height: u32, _phys_w: u32, _phys_h: u32) {}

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

fn encode_pixels_to_preview_scaled(
    pixels: &[u8],
    width: u32,
    height: u32,
    max_width: u32,
    is_bgra: bool,
    masked_regions: usize,
    latency_ms: f32,
) -> Option<PreviewFrame> {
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

    let mut rgb = Vec::with_capacity((out_w as usize) * (out_h as usize) * 3);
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
        for dy in 0..oh {
            let sy = (dy * sh / oh).min(sh - 1);
            let row = sy * sw;
            for dx in 0..ow {
                let sx = (dx * sw / ow).min(sw - 1);
                let idx = (row + sx) * 4;
                if is_bgra {
                    rgb.push(pixels[idx + 2]);
                    rgb.push(pixels[idx + 1]);
                    rgb.push(pixels[idx]);
                } else {
                    rgb.push(pixels[idx]);
                    rgb.push(pixels[idx + 1]);
                    rgb.push(pixels[idx + 2]);
                }
            }
        }
    }

    let mut jpeg_bytes = Vec::with_capacity(24_000);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 68);
    encoder
        .encode(&rgb, out_w, out_h, image::ExtendedColorType::Rgb8)
        .ok()?;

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
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub phys_width: u32,
    pub phys_height: u32,
    pub masked_regions: usize,
    pub latency_ms: f32,
    /// Optional unredacted 560px BGRA copy (with live cursor) produced ONLY while the user is
    /// actively viewing the `My screen` preview tab — giving `My screen` the exact same 30-60 FPS
    /// DXGI smoothness with zero extra desktop capture!
    pub local_unredacted_bgra: Option<(Vec<u8>, u32, u32)>,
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

    let mut merged = post.to_vec();
    for pre_app in pre.iter().filter(|a| is_visible_protected(a)) {
        let same_in_post = post_prot
            .iter()
            .any(|(hwnd, rect)| *hwnd == pre_app.hwnd && *rect == pre_app.rect);
        if !same_in_post {
            merged.push(pre_app.clone());
        }
    }

    BracketedApps {
        apps: merged,
        protected_transitioned,
        protected_appeared_mid_capture,
    }
}

/// High-FPS raw capture & redaction pipeline (skips JPEG encoding so the native D3D11 Safe Screen
/// loop runs at maximum framerate with zero base64/JPEG CPU overhead).
pub fn capture_and_redact_raw(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<RedactedRawFrame> {
    let started = Instant::now();
    let work_max_w = req.max_width.clamp(480, 1280);
    let mut frame = capture_primary_desktop_scaled(work_max_w, req.detected_apps)?;

    // Build optional unredacted `My screen` copy BEFORE redaction (only when user views `My screen`!)
    let local_unredacted_bgra = if req.capture_unredacted_local_max_width > 0 {
        let (mut l_rgba, lw, lh) = {
            let (mut bgra_tmp, lw, lh) = downsample_rgba_to_bgra(
                &frame.rgba,
                frame.width,
                frame.height,
                req.capture_unredacted_local_max_width,
            );
            // Draw live mouse cursor on the unredacted local preview (expects RGBA channel order)
            rgba_to_bgra_in_place(&mut bgra_tmp);
            (bgra_tmp, lw, lh)
        };
        overlay_live_cursor(&mut l_rgba, lw, lh, frame.phys_width, frame.phys_height);
        rgba_to_bgra_in_place(&mut l_rgba);
        Some((l_rgba, lw, lh))
    } else {
        None
    };

    // Use the exact slot-paired `(pre_apps, post_apps)` from DXGI double-buffering when available
    // (100% synchronized with `frame.rgba` even during rapid Alt-Tab multitasking!), or fall back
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
    // Only update `clean_bg` from the full-resolution audience pipeline so switching to
    // the 560px "My screen" preview tab NEVER resets `clean_bg`'s dimensions or icons!
    if req.audience_view && !protected_transitioned {
        clean_bg.update_outside_rects(&frame.rgba, frame.width, frame.height, &excluded_rects);
    }

    for &ss_rect in &safe_screen_scaled {
        clean_bg.restore_rect(&mut frame.rgba, frame.width, frame.height, ss_rect);
    }

    let mut masked_regions = 0usize;

    if req.live && req.audience_view {
        if req.panic_blackout {
            apply_blackout(&mut frame.rgba);
            masked_regions = 1;
        } else {
            for entry in &protected_entries {
                for &vrect in &entry.visible_rects {
                    match entry.mode {
                        RedactionMode::Hide => {
                            clean_bg.restore_rect(
                                &mut frame.rgba,
                                frame.width,
                                frame.height,
                                vrect,
                            );

                            for lower in unprotected_entries
                                .iter()
                                .rev()
                                .filter(|u| u.z_index > entry.z_index)
                            {
                                composite_window_into_clip(
                                    lower.hwnd,
                                    lower.rect,
                                    vrect,
                                    &mut frame.rgba,
                                    frame.width,
                                    frame.height,
                                );
                            }
                        }
                        RedactionMode::Blur => {
                            apply_blur(&mut frame.rgba, frame.width, frame.height, vrect, 18);
                        }
                        RedactionMode::Cover => {
                            apply_cover_with_style(
                                &mut frame.rgba,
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

            // Compact & re-center the Windows taskbar icon strip for ALL active rules (Blur,
            // Cover, and Hide) plus OpenScreen itself when `Hide OpenScreen` is ON — removing
            // protected app icons cleanly without blurring the taskbar!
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
                            ProtectionStrategy::Blacklist => req
                                .rules
                                .iter()
                                .any(|r| taskbar_button_matches_rule(btn, r)),
                            ProtectionStrategy::Allowlist => {
                                // In Focus / Show-only mode, hide taskbar icons of unselected apps
                                btn.is_app
                                    && !req.rules.iter().any(|r| {
                                        if !r.enabled || r.category != RuleCategory::App {
                                            return false;
                                        }
                                        let mut probe = r.clone();
                                        probe.mode = RedactionMode::Hide;
                                        taskbar_button_matches_rule(btn, &probe)
                                    })
                            }
                        };
                        let hidden = hidden_by_rule
                            || (req.hide_openscreen_taskbar && is_openscreen_taskbar_button(btn));
                        (scale_rect(btn.rect, sx, sy), hidden)
                    })
                    .collect();
                compact_taskbar_icons(
                    &mut frame.rgba,
                    frame.width,
                    frame.height,
                    &scaled_buttons,
                    tb_scaled,
                );
            }

            // Composite live mouse cursor on top of redacted audience feed (skipped on blackout)
            overlay_live_cursor(
                &mut frame.rgba,
                frame.width,
                frame.height,
                frame.phys_width,
                frame.phys_height,
            );
        }
    } else {
        overlay_live_cursor(
            &mut frame.rgba,
            frame.width,
            frame.height,
            frame.phys_width,
            frame.phys_height,
        );
    }

    let latency_ms = started.elapsed().as_secs_f32() * 1000.0;
    Some(RedactedRawFrame {
        rgba: frame.rgba,
        width: frame.width,
        height: frame.height,
        phys_width: frame.phys_width,
        phys_height: frame.phys_height,
        masked_regions,
        latency_ms,
        local_unredacted_bgra,
    })
}

/// Captures, redacts, and encodes a JPEG `PreviewFrame` + `FrozenState` (used for Freeze Screen
/// snapshot and on-demand local/audience preview fallback when Safe Screen is closed).
pub fn capture_and_redact_with_frozen_state(
    req: &CaptureRequest<'_>,
    clean_bg: &mut CleanBackground,
) -> Option<(PreviewFrame, FrozenState)> {
    let raw = capture_and_redact_raw(req, clean_bg)?;
    let preview = encode_pixels_to_preview_scaled(
        &raw.rgba,
        raw.width,
        raw.height,
        req.max_width.clamp(480, 1280),
        false,
        raw.masked_regions,
        raw.latency_ms,
    )?;

    let frozen_state = FrozenState {
        rgba: raw.rgba,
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
}
