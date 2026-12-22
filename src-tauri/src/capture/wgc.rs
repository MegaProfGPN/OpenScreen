use super::gpu_downscaler::GpuVideoDownscaler;
use super::{
    copy_bgra_strided_to_bgra, current_cursor_signature, downsample_bgra_strided_to_bgra,
    RawDesktopFrame,
};
use crate::models::DetectedApp;
use std::time::{Duration, Instant};

///   `ID3D11VideoProcessor` downscaling in VRAM (`1920x1080` -> `1280x720`) before staging readback.
#[cfg(windows)]
pub(super) struct WgcDesktopCapturer {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    winrt_device: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    _item: windows::Graphics::Capture::GraphicsCaptureItem,
    frame_pool: windows::Graphics::Capture::Direct3D11CaptureFramePool,
    session: windows::Graphics::Capture::GraphicsCaptureSession,
    pool_size: windows::Graphics::SizeInt32,
    frame_signal: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    pub(super) downscaler: Option<GpuVideoDownscaler>,
    pub(super) downscaler_disabled: bool,
    staging: [Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>; 2],
    staging_ready: [bool; 2],
    pub(super) staging_w: u32,
    pub(super) staging_h: u32,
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
    last_poll_at: Option<Instant>,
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

    pub(super) unsafe fn try_new() -> Option<Self> {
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
            last_poll_at: None,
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

    pub(super) unsafe fn capture_bgra(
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
        let now = Instant::now();
        let stale_gap = super::is_stale_capture_gap(self.last_poll_at, now);
        self.last_poll_at = Some(now);
        if stale_gap {
            // Discard any GPU frames queued while capture was paused (e.g. Panic Blackout,
            // Screen Freeze, or Safe Screen minimize) so a private app opened and closed during
            // the gap can NEVER be popped from the 2-buffer WGC pool without matching bounds.
            while self.frame_pool.TryGetNextFrame().is_ok() {}
            if let Ok(mut ready) = self.frame_signal.0.lock() {
                *ready = false;
            }
            self.pending_flush_slot = None;
            self.staging_ready = [false; 2];
            self.has_frame = false;
            self.last_bgra.clear();
            let resume_pre = pre_apps_hint
                .map(<[DetectedApp]>::to_vec)
                .unwrap_or_else(|| crate::win32_apps::enumerate_detected_apps(std::process::id()));
            self.last_post_apps = resume_pre;
            self.last_post_at = Some(now);
            if self
                .frame_pool
                .Recreate(
                    &self.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    self.pool_size,
                )
                .is_err()
            {
                return Err(());
            }
        }
        if !skip_if_unchanged {
            self.pending_flush_slot = None;
            self.staging_ready = [false; 2];
        }
        let wait_ms = if self.pending_flush_slot.is_some() {
            1
        } else if !self.has_frame {
            60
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
                // Never overwrite `last_paired_apps.1` without a new GPU frame; keep `post` intact
                // so Z-order/rects/titles owned by `last_bgra` cannot invert or leak, and merge
                // new/changed windows from `latest` into `pre`.
                let latest = crate::win32_apps::enumerate_detected_apps(std::process::id());
                super::pipeline::merge_heartbeat_paired_apps(&self.last_paired_apps, latest)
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
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8X8_UNORM,
        };
        if !matches!(
            desc.Format,
            DXGI_FORMAT_B8G8R8A8_UNORM
                | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB
                | DXGI_FORMAT_B8G8R8X8_UNORM
        ) {
            return Err(());
        }
        if (self.phys_w, self.phys_h) != (desc.Width, desc.Height) {
            self.pending_flush_slot = None;
            self.staging_ready = [false; 2];
            self.has_frame = false;
        }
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
        } else if self.last_post_at.is_some() {
            // Always reuse the previous post-capture window snapshot as `pre_apps` even after
            // >45ms idle so closing/minimizing a protected window never leaks 1 frame!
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

        self.write_idx = r_idx;
        let Some(map_idx) =
            super::queue_readback(&mut self.pending_flush_slot, w_idx, skip_if_unchanged)
        else {
            return Ok(None);
        };
        debug_assert!(self.staging_ready[map_idx]);
        Ok(self.read_staging_slot(map_idx, out_w, out_h, scene_gen, work_started))
    }
}

#[cfg(windows)]
struct WinRtThreadGuard(bool);

#[cfg(windows)]
impl Drop for WinRtThreadGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::System::WinRT::RoUninitialize() };
        }
    }
}

#[cfg(windows)]
struct ThreadWgcState {
    // IMPORTANT: `capturer` MUST be declared BEFORE `winrt_guard`!
    // Rust drops struct fields top-to-bottom, guaranteeing all WinRT/COM objects inside
    // `WgcDesktopCapturer` are released BEFORE `RoUninitialize()` is invoked.
    capturer: Option<WgcDesktopCapturer>,
    retry_after: Option<Instant>,
    winrt_guard: Option<WinRtThreadGuard>,
}

#[cfg(windows)]
thread_local! {
    static WGC_CAPTURER: std::cell::RefCell<ThreadWgcState> = const {
        std::cell::RefCell::new(ThreadWgcState {
            capturer: None,
            retry_after: None,
            winrt_guard: None,
        })
    };
}

#[cfg(windows)]
pub(super) fn capture_primary_desktop_wgc(
    max_width: u32,
    pre_apps_hint: Option<&[DetectedApp]>,
    scene_gen: u64,
    skip_if_unchanged: bool,
) -> (Option<RawDesktopFrame>, bool) {
    WGC_CAPTURER.with(|cell| {
        let mut st = cell.borrow_mut();
        if st.winrt_guard.is_none() {
            let ok = unsafe {
                windows::Win32::System::WinRT::RoInitialize(
                    windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
                )
                .is_ok()
            };
            st.winrt_guard = Some(WinRtThreadGuard(ok));
        }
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
