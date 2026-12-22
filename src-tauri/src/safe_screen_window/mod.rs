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
    pending_foreground: AtomicBool,
    hwnd: AtomicIsize,
    pub(crate) generation: AtomicU64,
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
            pending_foreground: AtomicBool::new(false),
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
                lifecycle::notify_frame_ready(raw);
            }
        }
    }

    pub fn open(self: &Arc<Self>, app: AppHandle) -> Result<bool, String> {
        #[cfg(windows)]
        {
            lifecycle::open_or_focus(Arc::clone(self), app, false)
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
            lifecycle::open_or_focus(Arc::clone(self), app, true)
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
            {
                let _guard = self.open_lock.lock().unwrap_or_else(|e| e.into_inner());
                let raw = self.hwnd();
                self.generation.fetch_add(1, Ordering::SeqCst);
                self.open.store(false, Ordering::SeqCst);
                self.minimized.store(false, Ordering::SeqCst);
                self.parked.store(false, Ordering::SeqCst);
                self.using_d3d11.store(false, Ordering::SeqCst);
                self.frame_pending.store(false, Ordering::SeqCst);
                self.pending_foreground.store(false, Ordering::SeqCst);
                self.hwnd.store(0, Ordering::SeqCst);
                *self.renderer_name.lock().unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                *self.latest_frame.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if raw != 0 {
                    lifecycle::request_close(raw);
                }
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
mod d3d11;
#[cfg(windows)]
mod lifecycle;
#[cfg(windows)]
mod wndproc;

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
        let (x1, y1) = super::wndproc::parked_window_origin(0, 1920);
        assert!(x1 >= 2000);
        assert_eq!(y1, 0);

        // Multi-monitor spanning left (-1920..1920 => width 3840)
        let (x2, y2) = super::wndproc::parked_window_origin(-1920, 3840);
        assert!(x2 >= 2000);
        assert_eq!(y2, 0);
    }

    #[test]
    fn review_zoom_parking_intersects_a_monitor_on_uneven_layout() {
        let monitors = [(0, 0, 1920, 1080), (1920, 0, 3200, 720)];
        let ((x, y), _) = super::wndproc::background_window_origin(0, 3200, Some((1920, 1080)));
        assert!(
            monitors.iter().any(|&(left, top, right, bottom)| x < right
                && y < bottom
                && x + 1280 > left
                && y + 720 > top),
            "no monitor at ({x}, {y})"
        );
    }

    #[test]
    fn test_background_window_origin_stays_on_screen_when_zoom_active() {
        // Zoom active: tucked behind bottom-right 2x2 taskbar corner (parked = true so hidden
        // from Desktop & clickable Minimize works, yet still intersects primary monitor!)
        let ((zx, zy), z_parked) =
            super::wndproc::background_window_origin(0, 1920, Some((1920, 1200)));
        assert!(z_parked);
        assert_eq!((zx, zy), (1918, 1198));
        assert!((0..1920).contains(&zx));
        assert!((0..1200).contains(&zy));

        // Zoom inactive: parked completely off-screen for Discord/OBS
        let ((dx, dy), d_parked) = super::wndproc::background_window_origin(0, 1920, None);
        assert!(d_parked);
        assert!(dx >= 2000);
        assert_eq!(dy, 0);
    }

    #[test]
    fn test_initial_client_size_stays_compact_on_laptop_displays() {
        assert_eq!(
            super::lifecycle::compute_initial_client_size(1920, 1200),
            (1280, 800)
        );
        assert_eq!(
            super::lifecycle::compute_initial_client_size(1920, 1080),
            (1280, 720)
        );
        let (sw, sh) = super::lifecycle::compute_initial_client_size(1366, 768);
        assert!(
            sw < 1000 && sh < 600,
            "small laptop must stay compact: {sw}x{sh}"
        );
        assert_eq!(
            super::lifecycle::compute_initial_client_size(3840, 2160),
            (1280, 720)
        );
    }
}
