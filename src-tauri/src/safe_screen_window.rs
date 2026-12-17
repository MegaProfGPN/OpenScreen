use crate::models::WindowRect;
use crate::redactor::compute_visible_rects;
use crate::win32_apps;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

pub struct NativeFrameBuffer {
    pub bgra: Arc<Vec<u8>>,
    pub width: i32,
    pub height: i32,
}

/// Native Win32 `OpenScreen Safe Screen` mirror window powered by a **Direct3D 11 GPU Flip-Model
/// SwapChain (`IDXGISwapChain1` + `DXGI_SWAP_EFFECT_FLIP_DISCARD`)** with GDI fallback & `WM_PRINTCLIENT`.
///
/// Why GPU Flip-Model matters for Discord / OBS / Zoom:
/// - Standard GDI `BeginPaint` / `StretchDIBits` is clipped to an empty `0x0` region (`visrgn`)
///   whenever Discord or Chrome covers the Safe Screen window, freezing the audience stream.
/// - A Direct3D 11 `FLIP_DISCARD` SwapChain presents frames directly into a GPU surface owned by
///   DWM — NEVER clipped by overlapping windows, and every `Present()` immediately delivers a
///   fresh frame to Discord's `Windows.Graphics.Capture` (`WGC`) even while 100% occluded!
pub struct SafeScreenHandle {
    open: AtomicBool,
    minimized: AtomicBool,
    parked: AtomicBool,
    using_d3d11: AtomicBool,
    frame_pending: AtomicBool,
    hwnd: AtomicIsize,
    generation: AtomicU64,
    renderer_name: Mutex<String>,
    latest_frame: Mutex<Option<NativeFrameBuffer>>,
    open_lock: Mutex<()>,
}

impl Default for SafeScreenHandle {
    fn default() -> Self {
        Self {
            open: AtomicBool::new(false),
            minimized: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            using_d3d11: AtomicBool::new(false),
            frame_pending: AtomicBool::new(false),
            hwnd: AtomicIsize::new(0),
            generation: AtomicU64::new(0),
            renderer_name: Mutex::new("stopped".into()),
            latest_frame: Mutex::new(None),
            open_lock: Mutex::new(()),
        }
    }
}

impl SafeScreenHandle {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }

    pub fn is_minimized(&self) -> bool {
        self.open.load(Ordering::SeqCst) && self.minimized.load(Ordering::SeqCst)
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::SeqCst)
    }

    pub fn renderer_name(&self) -> String {
        self.renderer_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Returns only the unoccluded physical portions of `OpenScreen Safe Screen` that are
    /// actually visible on screen (empty when parked off-screen or buried behind another app) so
    /// Hall-of-Mirrors cleanup never touches windows in front of Safe Screen or wastes DWM RPCs.
    pub fn visible_rects_for_capture(&self) -> Vec<WindowRect> {
        let hwnd = self.hwnd();
        if hwnd == 0
            || !self.is_open()
            || self.is_minimized()
            || self.parked.load(Ordering::Relaxed)
        {
            return Vec::new();
        }
        let Some(rect) = win32_apps::get_window_physical_rect(hwnd) else {
            return Vec::new();
        };
        let above = win32_apps::get_windows_above_hwnd(hwnd, std::process::id());
        compute_visible_rects(rect, &above)
    }

    pub fn push_frame(&self, bgra: Vec<u8>, width: u32, height: u32) {
        self.push_frame_shared(Arc::new(bgra), width, height);
    }

    pub fn push_frame_shared(&self, bgra: Arc<Vec<u8>>, width: u32, height: u32) {
        if !self.is_open() {
            return;
        }
        *self.latest_frame.lock().unwrap_or_else(|e| e.into_inner()) = Some(NativeFrameBuffer {
            bgra,
            width: width as i32,
            height: height as i32,
        });
        #[cfg(windows)]
        {
            let raw = self.hwnd();
            if raw != 0 && !self.frame_pending.swap(true, Ordering::AcqRel) {
                win32_impl::notify_frame_ready(raw);
            }
        }
    }

    pub fn open(self: &Arc<Self>, app: AppHandle) -> Result<bool, String> {
        #[cfg(windows)]
        {
            win32_impl::open_or_focus(Arc::clone(self), app, false)
        }
        #[cfg(not(windows))]
        {
            let _ = app;
            Err("Native Safe Screen is only supported on Windows".into())
        }
    }

    /// Opens `OpenScreen Safe Screen` silently behind all other windows (`SW_SHOWNOACTIVATE` +
    /// `HWND_BOTTOM`) without stealing focus so Discord & screen recorders can capture it immediately.
    pub fn open_background(self: &Arc<Self>, app: AppHandle) -> Result<bool, String> {
        #[cfg(windows)]
        {
            win32_impl::open_or_focus(Arc::clone(self), app, true)
        }
        #[cfg(not(windows))]
        {
            let _ = app;
            Err("Native Safe Screen is only supported on Windows".into())
        }
    }

    pub fn close(&self, app: &AppHandle) -> Result<bool, String> {
        #[cfg(windows)]
        {
            let _guard = self.open_lock.lock().unwrap_or_else(|e| e.into_inner());
            let raw = self.hwnd();
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.open.store(false, Ordering::SeqCst);
            self.minimized.store(false, Ordering::SeqCst);
            self.parked.store(false, Ordering::SeqCst);
            self.using_d3d11.store(false, Ordering::SeqCst);
            self.frame_pending.store(false, Ordering::SeqCst);
            self.hwnd.store(0, Ordering::SeqCst);
            *self.renderer_name.lock().unwrap_or_else(|e| e.into_inner()) = "stopped".into();
            if raw != 0 {
                win32_impl::request_close(raw);
            }
            let _ = app.emit("openscreen://state-changed", ());
            Ok(false)
        }
        #[cfg(not(windows))]
        {
            let _ = app;
            Ok(false)
        }
    }
}

#[cfg(windows)]
mod win32_impl {
    use super::{NativeFrameBuffer, SafeScreenHandle};
    use crate::win32_apps;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Once};
    use std::time::Duration;
    use tauri::{AppHandle, Emitter};
    use windows::core::{w, Interface};
    use windows::Win32::Foundation::{
        CloseHandle, COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
        D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_WRITE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1, IDXGIFactory2,
        IDXGIFactory5, IDXGIFactory6, IDXGISwapChain1, DXGI_ADAPTER_FLAG_SOFTWARE,
        DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING, DXGI_SCALING_STRETCH,
        DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
        DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetDC,
        GetDeviceCaps, InvalidateRect, ReleaseDC, SetStretchBltMode, StretchDIBits, UpdateWindow,
        ValidateRect, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DESKTOPHORZRES, DESKTOPVERTRES,
        DIB_RGB_COLORS, HALFTONE, HDC, PAINTSTRUCT, SRCCOPY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindow, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync, TranslateMessage, CS_HREDRAW,
        CS_VREDRAW, GWLP_USERDATA, HWND_BOTTOM, HWND_TOP, IDC_ARROW, MSG, SC_MINIMIZE,
        SIZE_MINIMIZED, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE,
        WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_NCDESTROY,
        WM_PAINT, WM_PRINT, WM_PRINTCLIENT, WM_SIZE, WM_SYSCOMMAND, WNDCLASSW, WS_EX_APPWINDOW,
        WS_OVERLAPPEDWINDOW,
    };

    const WM_APP_FRAME: u32 = WM_APP + 101;
    const WM_APP_RESTORE_ON_SCREEN: u32 = WM_APP + 102;
    const WM_APP_ENSURE_ON_SCREEN_BOTTOM: u32 = WM_APP + 103;
    const WM_APP_PARK_BACKGROUND: u32 = WM_APP + 104;
    const PRF_NONCLIENT: u32 = 0x0000_0002;
    const PRF_CLIENT: u32 = 0x0000_0004;
    const PRF_ERASEBKGND: u32 = 0x0000_0008;
    static CLASS_ONCE: Once = Once::new();

    /// Computes an off-screen `(x, y)` coordinate guaranteed to sit past the right edge of the
    /// entire virtual desktop (multi-monitor safe) so "minimized" Safe Screen disappears from the
    /// user's Desktop while staying non-iconic (`IsIconic == false`) for uninterrupted Discord/OBS capture.
    pub(super) fn parked_window_origin(virtual_x: i32, virtual_w: i32) -> (i32, i32) {
        (
            virtual_x
                .saturating_add(virtual_w.max(1920))
                .saturating_add(80),
            0,
        )
    }

    /// Computes a Zoom-compatible hidden parking origin at the far bottom-right 2×2 corner of the
    /// virtual desktop (`(vx + vw - 2, vy + vh - 2)`), tucked completely behind the topmost Windows
    /// Taskbar (`HWND_BOTTOM`). Visually invisible on the user's Desktop (clicking Minimize hides
    /// the window cleanly!), while keeping `MonitorFromWindow(..., MONITOR_DEFAULTTONULL) != NULL`
    /// so Zoom's Share Screen picker & `PrintWindow`/WGC capture stay 100% live at full resolution.
    pub(super) fn zoom_parked_origin(
        virtual_x: i32,
        virtual_y: i32,
        virtual_w: i32,
        virtual_h: i32,
    ) -> (i32, i32) {
        (
            virtual_x
                .saturating_add(virtual_w.max(640))
                .saturating_sub(2),
            virtual_y
                .saturating_add(virtual_h.max(480))
                .saturating_sub(2),
        )
    }

    /// Computes the background/minimized parking origin for `OpenScreen Safe Screen`.
    /// Always sets `parked = true` so clicking Minimize hides the window cleanly from the Desktop
    /// and clicking the taskbar icon or "Show mirror" brings it right back on-screen.
    pub(super) fn background_window_origin(
        virtual_x: i32,
        virtual_y: i32,
        virtual_w: i32,
        virtual_h: i32,
        zoom_active: bool,
    ) -> ((i32, i32), bool) {
        if zoom_active {
            (
                zoom_parked_origin(virtual_x, virtual_y, virtual_w, virtual_h),
                true,
            )
        } else {
            (parked_window_origin(virtual_x, virtual_w), true)
        }
    }

    unsafe fn current_background_origin() -> ((i32, i32), bool) {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        background_window_origin(vx, vy, vw, vh, win32_apps::is_zoom_running())
    }

    unsafe fn current_zoom_parked_origin() -> (i32, i32) {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        zoom_parked_origin(vx, vy, vw, vh)
    }

    /// Sub-millisecond Windows 10/11 high-resolution waitable timer for accurate 120 FPS pacing
    /// without altering global system timer resolution (`timeBeginPeriod`).
    struct HighResSleepTimer {
        handle: Option<HANDLE>,
    }

    impl HighResSleepTimer {
        fn new() -> Self {
            const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
            let handle = unsafe {
                CreateWaitableTimerExW(
                    None,
                    None,
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS,
                )
                .ok()
                .filter(|h| !h.is_invalid())
            };
            Self { handle }
        }

        fn sleep(&self, dur: Duration) {
            if dur.is_zero() {
                return;
            }
            if let Some(h) = self.handle {
                // Negative relative due time in 100-nanosecond intervals
                let ticks = -((dur.as_nanos() / 100).max(1) as i64);
                unsafe {
                    if SetWaitableTimer(h, &ticks, 0, None, None, false).is_ok() {
                        let _ = WaitForSingleObject(h, INFINITE);
                        return;
                    }
                }
            }
            std::thread::sleep(dur);
        }
    }

    impl Drop for HighResSleepTimer {
        fn drop(&mut self) {
            if let Some(h) = self.handle.take() {
                unsafe {
                    let _ = CloseHandle(h);
                }
            }
        }
    }

    /// Selects the integrated / low-power GPU that physically drives DWM & the laptop display via
    /// `IDXGIFactory6::EnumAdapterByGpuPreference(DXGI_GPU_PREFERENCE_MINIMUM_POWER)` (falling back
    /// to primary desktop output adapter on single-GPU desktops). On NVIDIA Optimus / AMD hybrid
    /// laptops, this keeps OpenScreen 100% on the iGPU with ZERO cross-GPU PCIe copies and ZERO
    /// NVIDIA dGPU wake-ups!
    unsafe fn find_primary_desktop_adapter() -> Option<IDXGIAdapter> {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        if let Ok(factory6) = factory.cast::<IDXGIFactory6>() {
            for idx in 0..8u32 {
                let Ok(adapter) = factory6.EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                    idx,
                    DXGI_GPU_PREFERENCE_MINIMUM_POWER,
                ) else {
                    break;
                };
                if let Ok(desc) = adapter.GetDesc1() {
                    if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) == 0 {
                        if let Ok(base) = adapter.cast::<IDXGIAdapter>() {
                            return Some(base);
                        }
                    }
                }
            }
        }

        let mut fallback: Option<IDXGIAdapter> = None;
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
                if coords.right <= coords.left || coords.bottom <= coords.top {
                    continue;
                }
                if coords.left == 0 && coords.top == 0 {
                    return adapter.cast().ok();
                }
                if fallback.is_none() {
                    fallback = adapter.cast().ok();
                }
            }
        }
        fallback
    }

    /// Direct3D 11 GPU Flip-Model SwapChain presenter bound to the Safe Screen HWND.
    /// Runs on the primary desktop adapter (same GPU as DWM & DXGI capture), uses a 3-slot
    /// ring buffer of staging textures to avoid GPU pipeline stalls, and enables
    /// `DXGI_PRESENT_ALLOW_TEARING` with 3 backbuffers for silky-smooth 120 FPS delivery
    /// without stalling 120/144Hz desktop composition!
    struct D3D11Presenter {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain1,
        staging: [Option<ID3D11Texture2D>; 3],
        staging_idx: usize,
        buf_w: u32,
        buf_h: u32,
        allow_tearing: bool,
        backend_label: &'static str,
    }

    impl D3D11Presenter {
        unsafe fn create_staging_ring(
            device: &ID3D11Device,
            w: u32,
            h: u32,
        ) -> [Option<ID3D11Texture2D>; 3] {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
            };
            let mut ring: [Option<ID3D11Texture2D>; 3] = [None, None, None];
            for slot in &mut ring {
                let mut tex: Option<ID3D11Texture2D> = None;
                if device.CreateTexture2D(&desc, None, Some(&mut tex)).is_ok() {
                    *slot = tex;
                }
            }
            ring
        }

        unsafe fn new(hwnd: HWND, init_w: u32, init_h: u32) -> Option<Self> {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];

            // Prefer the exact DXGI adapter owning the primary desktop output (avoids cross-GPU
            // NVIDIA <-> AMD/Intel PCIe DWM stalls on hybrid laptops!).
            let primary_adapter = find_primary_desktop_adapter();
            let (ok, label) = if let Some(ref adapter) = primary_adapter {
                if D3D11CreateDevice(
                    Some(adapter),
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
                    (true, "d3d11-flip-igpu")
                } else {
                    (false, "none")
                }
            } else {
                (false, "none")
            };

            let (ok, label) = if ok {
                (true, label)
            } else if D3D11CreateDevice(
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
            .is_ok()
            {
                (true, "d3d11-flip-hw")
            } else if D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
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
                (true, "d3d11-flip-warp")
            } else {
                (false, "none")
            };

            if !ok {
                return None;
            }

            let device = device?;
            let context = context?;
            let dxgi_device: IDXGIDevice = device.cast().ok()?;
            let adapter = dxgi_device.GetAdapter().ok()?;
            let factory: IDXGIFactory2 = adapter.GetParent().ok()?;

            let allow_tearing = factory
                .cast::<IDXGIFactory5>()
                .ok()
                .map(|f5| {
                    let mut supported: u32 = 0;
                    f5.CheckFeatureSupport(
                        DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                        (&mut supported as *mut u32).cast(),
                        std::mem::size_of::<u32>() as u32,
                    )
                    .is_ok()
                        && supported != 0
                })
                .unwrap_or(false);

            let swap_flags = if allow_tearing {
                DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32
            } else {
                0
            };

            let buf_w = init_w.max(16);
            let buf_h = init_h.max(16);
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: buf_w,
                Height: buf_h,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: swap_flags,
            };

            let swap_chain = factory
                .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
                .ok()?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            let staging = Self::create_staging_ring(&device, buf_w, buf_h);

            Some(Self {
                device,
                context,
                swap_chain,
                staging,
                staging_idx: 0,
                buf_w,
                buf_h,
                allow_tearing,
                backend_label: label,
            })
        }

        unsafe fn present_bgra(&mut self, frame: &NativeFrameBuffer) -> bool {
            let fw = frame.width.max(0) as u32;
            let fh = frame.height.max(0) as u32;
            if fw == 0 || fh == 0 || frame.bgra.len() < (fw * fh * 4) as usize {
                return false;
            }

            if fw != self.buf_w || fh != self.buf_h {
                self.staging = [None, None, None];
                self.context.ClearState();
                self.context.Flush();
                let resize_flags = if self.allow_tearing {
                    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
                } else {
                    DXGI_SWAP_CHAIN_FLAG(0)
                };
                if self
                    .swap_chain
                    .ResizeBuffers(3, fw, fh, DXGI_FORMAT_B8G8R8A8_UNORM, resize_flags)
                    .is_err()
                {
                    return false;
                }
                self.buf_w = fw;
                self.buf_h = fh;
                self.staging_idx = 0;
                self.staging = Self::create_staging_ring(&self.device, fw, fh);
            }

            let idx = self.staging_idx;
            self.staging_idx = (idx + 1) % self.staging.len();
            let Some(ref staging) = self.staging[idx] else {
                return false;
            };
            let Ok(back_buffer) = self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
                return false;
            };

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .is_err()
                || mapped.pData.is_null()
            {
                return false;
            }

            let src_stride = (fw * 4) as usize;
            let dst_stride = mapped.RowPitch as usize;
            let dst_base = mapped.pData.cast::<u8>();
            if dst_stride == src_stride {
                std::ptr::copy_nonoverlapping(
                    frame.bgra.as_ptr(),
                    dst_base,
                    src_stride * (fh as usize),
                );
            } else {
                for y in 0..(fh as usize) {
                    std::ptr::copy_nonoverlapping(
                        frame.bgra.as_ptr().add(y * src_stride),
                        dst_base.add(y * dst_stride),
                        src_stride,
                    );
                }
            }
            self.context.Unmap(staging, 0);

            self.context.CopyResource(&back_buffer, staging);
            let present_flags = if self.allow_tearing {
                DXGI_PRESENT_ALLOW_TEARING
            } else {
                DXGI_PRESENT(0)
            };
            self.swap_chain.Present(0, present_flags).is_ok()
        }
    }

    struct WindowContext {
        handle: Arc<SafeScreenHandle>,
        app: AppHandle,
        gen: u64,
        presenter: Option<D3D11Presenter>,
        parked: bool,
        saved_pos: (i32, i32),
    }

    pub fn notify_frame_ready(hwnd_raw: isize) {
        unsafe {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let _ = PostMessageW(hwnd, WM_APP_FRAME, WPARAM(0), LPARAM(0));
        }
    }

    pub fn request_close(hwnd_raw: isize) {
        unsafe {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    pub fn open_or_focus(
        handle: Arc<SafeScreenHandle>,
        app: AppHandle,
        background: bool,
    ) -> Result<bool, String> {
        let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());

        if handle.is_open() {
            let existing = handle.hwnd();
            if existing != 0 {
                unsafe {
                    let hwnd = HWND(existing as *mut core::ffi::c_void);
                    if IsWindow(hwnd).as_bool() {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindowAsync(
                                hwnd,
                                if background {
                                    SW_SHOWNOACTIVATE
                                } else {
                                    SW_RESTORE
                                },
                            );
                            handle.minimized.store(false, Ordering::SeqCst);
                        } else if !background {
                            let _ = ShowWindowAsync(hwnd, SW_SHOW);
                        }
                        if background {
                            let _ =
                                PostMessageW(hwnd, WM_APP_PARK_BACKGROUND, WPARAM(0), LPARAM(0));
                        } else {
                            let _ =
                                PostMessageW(hwnd, WM_APP_RESTORE_ON_SCREEN, WPARAM(0), LPARAM(0));
                            let _ = SetForegroundWindow(hwnd);
                        }
                        return Ok(true);
                    }
                }
            } else {
                return Ok(true);
            }
        }

        let gen = handle.generation.fetch_add(1, Ordering::SeqCst) + 1;
        handle.frame_pending.store(false, Ordering::SeqCst);
        handle.open.store(true, Ordering::SeqCst);
        handle.minimized.store(false, Ordering::SeqCst);

        let gui_handle = Arc::clone(&handle);
        let gui_app = app.clone();
        std::thread::spawn(move || {
            run_window_thread(gui_handle, gui_app, gen, background);
        });

        let prod_handle = Arc::clone(&handle);
        let prod_app = app.clone();
        std::thread::spawn(move || {
            for _ in 0..250 {
                if !prod_handle.is_open() || prod_handle.generation.load(Ordering::SeqCst) != gen {
                    return;
                }
                if prod_handle.hwnd() != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }

            let mut last_zoom_check = std::time::Instant::now()
                .checked_sub(Duration::from_secs(2))
                .unwrap_or_else(std::time::Instant::now);
            let timer = HighResSleepTimer::new();

            while prod_handle.is_open()
                && prod_handle.hwnd() != 0
                && prod_handle.generation.load(Ordering::SeqCst) == gen
            {
                if prod_handle.is_minimized() {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                // If Zoom launches AFTER OpenScreen started while Safe Screen was using D3D11
                // Flip-Model (which Zoom's GDI PrintWindow reads as blank) or far off-screen,
                // switch smoothly to GDI redirection + taskbar-corner parking without stealing focus.
                if prod_handle.using_d3d11.load(Ordering::SeqCst)
                    && last_zoom_check.elapsed() >= Duration::from_secs(2)
                {
                    last_zoom_check = std::time::Instant::now();
                    if win32_apps::is_zoom_running() {
                        let raw = prod_handle.hwnd();
                        if raw != 0 {
                            unsafe {
                                let _ = PostMessageW(
                                    HWND(raw as *mut core::ffi::c_void),
                                    WM_APP_ENSURE_ON_SCREEN_BOTTOM,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }

                let started = std::time::Instant::now();
                let rendered =
                    if let Some((bgra, w, h)) = crate::render_native_safe_screen_frame(&prod_app) {
                        if prod_handle.generation.load(Ordering::SeqCst) == gen {
                            prod_handle.push_frame_shared(bgra, w, h);
                        }
                        true
                    } else {
                        false
                    };
                let elapsed = started.elapsed();
                // 120 FPS (8.333ms) pacing with high-res waitable timer so high-refresh monitors
                // and OBS 120fps stay silky-smooth without oversleeping Windows' 15.6ms default tick!
                let target = if rendered {
                    Duration::from_micros(8_333)
                } else {
                    Duration::from_millis(4)
                };
                if elapsed < target {
                    timer.sleep(target - elapsed);
                }
            }
        });

        let _ = app.emit("openscreen://state-changed", ());
        Ok(true)
    }

    unsafe fn initial_client_size() -> (i32, i32) {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return (1280, 720);
        }
        let pw = GetDeviceCaps(screen_dc, DESKTOPHORZRES);
        let ph = GetDeviceCaps(screen_dc, DESKTOPVERTRES);
        let _ = ReleaseDC(None, screen_dc);

        if pw > 0 && ph > 0 {
            let target_w = 1280i32.min(pw);
            let target_h = ((ph as f32) * (target_w as f32 / pw as f32))
                .round()
                .clamp(480.0, 900.0) as i32;
            (target_w, target_h)
        } else {
            (1280, 720)
        }
    }

    fn run_window_thread(
        handle: Arc<SafeScreenHandle>,
        app: AppHandle,
        gen: u64,
        background: bool,
    ) {
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class_name = w!("OpenScreenSafeScreenWin32");

            CLASS_ONCE.call_once(|| {
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(safe_screen_wnd_proc),
                    hInstance: hinst,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let _ = RegisterClassW(&wc);
            });

            // Keep standard `WS_OVERLAPPEDWINDOW` (including clickable Minimize button).
            // Clicking Minimize (`SC_MINIMIZE`) parks the window smoothly off-screen instead of
            // truly iconifying it so Discord / OBS / Bandicam capture stays live at full FPS!
            let style = WS_OVERLAPPEDWINDOW;
            let (client_w, client_h) = initial_client_size();
            let mut adj = RECT {
                left: 0,
                top: 0,
                right: client_w,
                bottom: client_h,
            };
            let _ = AdjustWindowRectEx(&mut adj, style, false, WS_EX_APPWINDOW);
            let outer_w = adj.right - adj.left;
            let outer_h = adj.bottom - adj.top;
            let ((init_x, init_y), init_parked) = if background {
                current_background_origin()
            } else {
                ((80, 60), false)
            };
            handle.parked.store(init_parked, Ordering::SeqCst);

            let hwnd = match CreateWindowExW(
                WS_EX_APPWINDOW,
                class_name,
                w!("OpenScreen Safe Screen"),
                style,
                init_x,
                init_y,
                outer_w,
                outer_h,
                None,
                None,
                hinst,
                None,
            ) {
                Ok(h) => h,
                Err(_) => {
                    if handle.generation.load(Ordering::SeqCst) == gen {
                        handle.open.store(false, Ordering::SeqCst);
                        handle.minimized.store(false, Ordering::SeqCst);
                        let _ = app.emit("openscreen://state-changed", ());
                    }
                    return;
                }
            };

            if handle.generation.load(Ordering::SeqCst) != gen {
                let _ = DestroyWindow(hwnd);
                return;
            }

            if background {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    init_x,
                    init_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                );
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }

            // Explicitly ensure Safe Screen IS capturable by Discord, Zoom, Google Meet, and OBS
            let _ = win32_apps::set_window_capture_bypass(hwnd.0 as isize, false);

            // When Zoom is running, skip DXGI Flip-Model SwapChain so DWM's GDI redirection
            // bitmap stays populated for Zoom's `PrintWindow(0)` / `PW_CLIENTONLY` capture while
            // ALSO serving `PW_RENDERFULLCONTENT` / WGC for Discord, OBS, and Zoom WGC!
            let zoom_active = win32_apps::is_zoom_running();
            let presenter = if zoom_active {
                None
            } else {
                D3D11Presenter::new(hwnd, client_w as u32, client_h as u32)
            };
            let has_d3d11 = presenter.is_some();
            let label = if zoom_active {
                "gdi-zoom-compat"
            } else {
                presenter
                    .as_ref()
                    .map(|p| p.backend_label)
                    .unwrap_or("gdi-fallback")
            };

            let ctx = Box::new(WindowContext {
                handle: Arc::clone(&handle),
                app: app.clone(),
                gen,
                presenter,
                parked: init_parked,
                saved_pos: (80, 60),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

            let should_destroy = {
                let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());
                if handle.generation.load(Ordering::SeqCst) != gen {
                    true
                } else {
                    handle.using_d3d11.store(has_d3d11, Ordering::SeqCst);
                    *handle
                        .renderer_name
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = label.to_string();
                    handle.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
                    handle.open.store(true, Ordering::SeqCst);
                    false
                }
            };
            if should_destroy {
                let _ = DestroyWindow(hwnd);
                return;
            }
            let _ = app.emit("openscreen://state-changed", ());

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            if handle.generation.load(Ordering::SeqCst) == gen {
                handle.hwnd.store(0, Ordering::SeqCst);
                handle.open.store(false, Ordering::SeqCst);
                handle.minimized.store(false, Ordering::SeqCst);
                *handle
                    .renderer_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                *handle
                    .latest_frame
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                let _ = app.emit("openscreen://state-changed", ());
            }
        }
    }

    unsafe fn paint_frame_to_hdc(hdc: HDC, client: RECT, handle: &SafeScreenHandle) {
        paint_frame_to_hdc_at(
            hdc,
            client.left,
            client.top,
            (client.right - client.left).max(1),
            (client.bottom - client.top).max(1),
            handle,
        );
    }

    unsafe fn paint_frame_to_hdc_at(
        hdc: HDC,
        ox: i32,
        oy: i32,
        cw: i32,
        ch: i32,
        handle: &SafeScreenHandle,
    ) {
        let target_rect = RECT {
            left: ox,
            top: oy,
            right: ox + cw,
            bottom: oy + ch,
        };

        let guard = handle
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(ref frame) = *guard else {
            let black = CreateSolidBrush(COLORREF(0x0000_0000));
            let _ = FillRect(hdc, &target_rect, black);
            let _ = DeleteObject(black);
            return;
        };

        if frame.width <= 0 || frame.height <= 0 || frame.bgra.is_empty() {
            return;
        }

        let src_aspect = frame.width as f32 / frame.height as f32;
        let dst_aspect = cw as f32 / ch as f32;
        let (dx, dy, dw, dh) = if (src_aspect - dst_aspect).abs() < 0.01 {
            (0, 0, cw, ch)
        } else if dst_aspect > src_aspect {
            let w = ((ch as f32) * src_aspect).round().max(1.0) as i32;
            ((cw - w) / 2, 0, w, ch)
        } else {
            let h = ((cw as f32) / src_aspect).round().max(1.0) as i32;
            (0, (ch - h) / 2, cw, h)
        };

        if dx > 0 || dy > 0 {
            let black = CreateSolidBrush(COLORREF(0x0000_0000));
            if dx > 0 {
                let left_bar = RECT {
                    left: ox,
                    top: oy,
                    right: ox + dx,
                    bottom: oy + ch,
                };
                let right_bar = RECT {
                    left: ox + dx + dw,
                    top: oy,
                    right: ox + cw,
                    bottom: oy + ch,
                };
                let _ = FillRect(hdc, &left_bar, black);
                let _ = FillRect(hdc, &right_bar, black);
            }
            if dy > 0 {
                let top_bar = RECT {
                    left: ox,
                    top: oy,
                    right: ox + cw,
                    bottom: oy + dy,
                };
                let bot_bar = RECT {
                    left: ox,
                    top: oy + dy + dh,
                    right: ox + cw,
                    bottom: oy + ch,
                };
                let _ = FillRect(hdc, &top_bar, black);
                let _ = FillRect(hdc, &bot_bar, black);
            }
            let _ = DeleteObject(black);
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: frame.width,
                biHeight: -frame.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let _ = SetStretchBltMode(hdc, HALFTONE);
        StretchDIBits(
            hdc,
            ox + dx,
            oy + dy,
            dw,
            dh,
            0,
            0,
            frame.width,
            frame.height,
            Some(frame.bgra.as_ptr().cast()),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }

    /// Presents `frame` via D3D11 if active. On `ResizeBuffers` failure or DXGI device loss,
    /// drops the broken presenter and switches cleanly to GDI fallback so Safe Screen never freezes.
    unsafe fn present_d3d11_or_fallback_gdi(
        ctx: &mut WindowContext,
        frame: &NativeFrameBuffer,
    ) -> bool {
        if let Some(ref mut presenter) = ctx.presenter {
            if presenter.present_bgra(frame) {
                return true;
            }
            ctx.presenter = None;
            ctx.handle.using_d3d11.store(false, Ordering::SeqCst);
            *ctx.handle
                .renderer_name
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = "gdi-fallback".into();
            let _ = ctx.app.emit("openscreen://state-changed", ());
        }
        false
    }

    unsafe extern "system" fn safe_screen_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_SYSCOMMAND => {
                // Smart Live-Minimize: when user clicks Minimize (`—`), hide the window smoothly
                // without truly iconifying it so Discord / Zoom / OBS capture NEVER freezes!
                // When Zoom is running, keep it on-screen behind all apps (HWND_BOTTOM) so Zoom
                // does not pause sharing due to off-screen coordinates.
                if (wparam.0 & 0xFFF0) == SC_MINIMIZE as usize {
                    let ((px, py), is_parked) = current_background_origin();
                    if !ctx_ptr.is_null() {
                        let ctx = &mut *ctx_ptr;
                        if !ctx.parked {
                            let mut rc = RECT::default();
                            if GetWindowRect(hwnd, &mut rc).is_ok() {
                                ctx.saved_pos = (rc.left, rc.top);
                            }
                        }
                        ctx.parked = is_parked;
                        ctx.handle.parked.store(is_parked, Ordering::SeqCst);
                    }
                    let _ =
                        SetWindowPos(hwnd, HWND_BOTTOM, px, py, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_ACTIVATE => {
                // Clicking the Safe Screen taskbar icon or Alt+Tab brings a parked window back on-screen
                let active_kind = (wparam.0 & 0xFFFF) as u32;
                if active_kind != WA_INACTIVE && !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if ctx.parked {
                        ctx.parked = false;
                        ctx.handle.parked.store(false, Ordering::SeqCst);
                        let (sx, sy) = ctx.saved_pos;
                        let _ = SetWindowPos(hwnd, HWND_TOP, sx, sy, 0, 0, SWP_NOSIZE);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_APP_PARK_BACKGROUND => {
                let ((px, py), is_parked) = current_background_origin();
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if !ctx.parked {
                        let mut rc = RECT::default();
                        if GetWindowRect(hwnd, &mut rc).is_ok() {
                            ctx.saved_pos = (rc.left, rc.top);
                        }
                    }
                    ctx.parked = is_parked;
                    ctx.handle.parked.store(is_parked, Ordering::SeqCst);
                }
                let _ = SetWindowPos(hwnd, HWND_BOTTOM, px, py, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                LRESULT(0)
            }
            WM_APP_RESTORE_ON_SCREEN => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if ctx.parked {
                        ctx.parked = false;
                        ctx.handle.parked.store(false, Ordering::SeqCst);
                        let (sx, sy) = ctx.saved_pos;
                        let _ = SetWindowPos(hwnd, HWND_TOP, sx, sy, 0, 0, SWP_NOSIZE);
                    }
                }
                LRESULT(0)
            }
            WM_APP_ENSURE_ON_SCREEN_BOTTOM => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if ctx.presenter.is_some() {
                        ctx.presenter = None;
                        ctx.handle.using_d3d11.store(false, Ordering::SeqCst);
                        *ctx.handle
                            .renderer_name
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = "gdi-zoom-compat".into();
                        let _ = ctx.app.emit("openscreen://state-changed", ());
                    }
                    if ctx.parked {
                        // Move from far off-screen (x > virtual_w) to the hidden 2x2 taskbar corner
                        // so Zoom's Share Picker detects it while staying visually hidden from Desktop!
                        let (zx, zy) = current_zoom_parked_origin();
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_BOTTOM,
                            zx,
                            zy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = UpdateWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                        let is_min = wparam.0 as u32 == SIZE_MINIMIZED;
                        let prev = ctx.handle.minimized.swap(is_min, Ordering::SeqCst);
                        if prev != is_min {
                            let _ = ctx.app.emit("openscreen://state-changed", ());
                        }
                    }
                    // Immediately re-present on resize when using GPU SwapChain (never hold mutex across Present)
                    if ctx.presenter.is_some() {
                        let frame_opt = {
                            let guard = ctx
                                .handle
                                .latest_frame
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard.as_ref().map(|f| NativeFrameBuffer {
                                bgra: Arc::clone(&f.bgra),
                                width: f.width,
                                height: f.height,
                            })
                        };
                        if let Some(ref frame) = frame_opt {
                            if !present_d3d11_or_fallback_gdi(ctx, frame) {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_APP_FRAME => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    ctx.handle.frame_pending.store(false, Ordering::Release);
                    if ctx.presenter.is_some() {
                        // Clone the Arc cheaply under lock so mutex is never held across GPU Map/Present
                        let frame_opt = {
                            let guard = ctx
                                .handle
                                .latest_frame
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard.as_ref().map(|f| NativeFrameBuffer {
                                bgra: Arc::clone(&f.bgra),
                                width: f.width,
                                height: f.height,
                            })
                        };
                        if let Some(ref frame) = frame_opt {
                            if present_d3d11_or_fallback_gdi(ctx, frame) {
                                return LRESULT(0);
                            }
                        }
                    }
                    // GDI DWM-redirected path (Zoom-compatible + WGC-compatible): flush immediately
                    // via InvalidateRect + UpdateWindow so occluded PrintWindow/WGC stays live!
                    let _ = InvalidateRect(hwnd, None, false);
                    let _ = UpdateWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if ctx.presenter.is_some() {
                        let frame_opt = {
                            let guard = ctx
                                .handle
                                .latest_frame
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard.as_ref().map(|f| NativeFrameBuffer {
                                bgra: Arc::clone(&f.bgra),
                                width: f.width,
                                height: f.height,
                            })
                        };
                        let ok = match frame_opt {
                            Some(ref frame) => present_d3d11_or_fallback_gdi(ctx, frame),
                            None => true,
                        };
                        if ok && ctx.presenter.is_some() {
                            // Never mix GDI BeginPaint onto an active DXGI Flip-Model SwapChain HWND!
                            let _ = ValidateRect(hwnd, None);
                            return LRESULT(0);
                        }
                    }
                }

                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                if !ctx_ptr.is_null() && !hdc.is_invalid() {
                    let ctx = &*ctx_ptr;
                    let mut client = RECT::default();
                    if GetClientRect(hwnd, &mut client).is_ok() {
                        paint_frame_to_hdc(hdc, client, &ctx.handle);
                    }
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_PRINT => {
                // Serves Zoom & legacy GDI `PrintWindow(hwnd, hdc, 0)` capturers with real frames
                // instead of a blank D3D11 surface by painting the frame directly into the caller's HDC.
                let target_hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let flags = lparam.0 as u32;
                if (flags & PRF_NONCLIENT) != 0 {
                    let nc_only = flags & !(PRF_CLIENT | PRF_ERASEBKGND);
                    let _ = DefWindowProcW(hwnd, msg, wparam, LPARAM(nc_only as isize));
                }
                if !ctx_ptr.is_null()
                    && !target_hdc.is_invalid()
                    && (flags == 0 || (flags & PRF_CLIENT) != 0)
                {
                    let ctx = &*ctx_ptr;
                    let mut client = RECT::default();
                    let mut win_rect = RECT::default();
                    if GetClientRect(hwnd, &mut client).is_ok()
                        && GetWindowRect(hwnd, &mut win_rect).is_ok()
                    {
                        let mut pt = POINT { x: 0, y: 0 };
                        let _ = ClientToScreen(hwnd, &mut pt);
                        let ox = (pt.x - win_rect.left).max(0);
                        let oy = (pt.y - win_rect.top).max(0);
                        paint_frame_to_hdc_at(
                            target_hdc,
                            ox,
                            oy,
                            (client.right - client.left).max(1),
                            (client.bottom - client.top).max(1),
                            &ctx.handle,
                        );
                    }
                }
                LRESULT(0)
            }
            WM_PRINTCLIENT => {
                // Serves legacy GDI `PrintWindow` capturers by painting into the caller's HDC
                let target_hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                if !ctx_ptr.is_null() && !target_hdc.is_invalid() {
                    let ctx = &*ctx_ptr;
                    let mut client = RECT::default();
                    if GetClientRect(hwnd, &mut client).is_ok() {
                        paint_frame_to_hdc(target_hdc, client, &ctx.handle);
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    // Drop D3D11 SwapChain cleanly before window destruction completes
                    ctx.presenter = None;
                    if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                        ctx.handle.open.store(false, Ordering::SeqCst);
                        ctx.handle.minimized.store(false, Ordering::SeqCst);
                        ctx.handle.frame_pending.store(false, Ordering::SeqCst);
                        ctx.handle.hwnd.store(0, Ordering::SeqCst);
                        *ctx.handle
                            .renderer_name
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                        let _ = ctx.app.emit("openscreen://state-changed", ());
                    }
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                if !ctx_ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(ctx_ptr));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
        D3D11_MAP_WRITE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
        D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn test_d3d11_staging_copy_to_gpu_texture_preserves_pixels() {
        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let levels = [D3D_FEATURE_LEVEL_11_0];

            let created = D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .or_else(|_| {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_WARP,
                    None,
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            });
            assert!(created.is_ok(), "D3D11 device creation must succeed");
            let device = device.unwrap();
            let context = context.unwrap();

            let (w, h) = (32u32, 32u32);
            let make_desc = |usage, bind, cpu| D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: usage,
                BindFlags: bind,
                CPUAccessFlags: cpu,
                MiscFlags: 0,
            };

            let mut upload: Option<ID3D11Texture2D> = None;
            let mut gpu_target: Option<ID3D11Texture2D> = None;
            let mut readback: Option<ID3D11Texture2D> = None;

            device
                .CreateTexture2D(
                    &make_desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_WRITE.0 as u32),
                    None,
                    Some(&mut upload),
                )
                .unwrap();
            device
                .CreateTexture2D(
                    &make_desc(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0),
                    None,
                    Some(&mut gpu_target),
                )
                .unwrap();
            device
                .CreateTexture2D(
                    &make_desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32),
                    None,
                    Some(&mut readback),
                )
                .unwrap();

            let upload = upload.unwrap();
            let gpu_target = gpu_target.unwrap();
            let readback = readback.unwrap();

            // Write recognizable BGRA pixel [10, 200, 50, 255] via Map + RowPitch
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&upload, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .unwrap();
            for y in 0..(h as usize) {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                for x in 0..(w as usize) {
                    let px = std::slice::from_raw_parts_mut(row.add(x * 4), 4);
                    px.copy_from_slice(&[10, 200, 50, 255]);
                }
            }
            context.Unmap(&upload, 0);

            context.CopyResource(&gpu_target, &upload);
            context.CopyResource(&readback, &gpu_target);

            let mut read_mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&readback, 0, D3D11_MAP_READ, 0, Some(&mut read_mapped))
                .unwrap();
            let check = std::slice::from_raw_parts(read_mapped.pData.cast::<u8>(), 4);
            assert_eq!(check, &[10, 200, 50, 255]);
            context.Unmap(&readback, 0);
        }
    }

    #[test]
    fn test_parked_window_origin_is_outside_virtual_desktop() {
        let (x1, y1) = super::win32_impl::parked_window_origin(0, 1920);
        assert!(x1 >= 2000);
        assert_eq!(y1, 0);

        // Multi-monitor spanning left (-1920..1920 => width 3840)
        let (x2, y2) = super::win32_impl::parked_window_origin(-1920, 3840);
        assert!(x2 >= 2000);
        assert_eq!(y2, 0);
    }

    #[test]
    fn test_background_window_origin_stays_on_screen_when_zoom_active() {
        // Zoom active: tucked behind bottom-right 2x2 taskbar corner (parked = true so hidden
        // from Desktop & clickable Minimize works, yet still intersects primary monitor!)
        let ((zx, zy), z_parked) =
            super::win32_impl::background_window_origin(0, 0, 1920, 1200, true);
        assert!(z_parked);
        assert_eq!((zx, zy), (1918, 1198));
        assert!((0..1920).contains(&zx));
        assert!((0..1200).contains(&zy));

        // Zoom inactive: parked completely off-screen for Discord/OBS
        let ((dx, dy), d_parked) =
            super::win32_impl::background_window_origin(0, 0, 1920, 1200, false);
        assert!(d_parked);
        assert!(dx >= 2000);
        assert_eq!(dy, 0);
    }
}
