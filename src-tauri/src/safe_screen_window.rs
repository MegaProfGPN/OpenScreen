use crate::models::WindowRect;
use crate::redactor::compute_visible_rects;
use crate::win32_apps;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

pub struct NativeFrameBuffer {
    pub bgra: Vec<u8>,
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
    /// actually visible on screen (empty when buried behind Discord/Antigravity) so
    /// Hall-of-Mirrors cleanup never touches windows in front of Safe Screen.
    pub fn visible_rects_for_capture(&self) -> Vec<WindowRect> {
        let hwnd = self.hwnd();
        if hwnd == 0 || !self.is_open() || self.is_minimized() {
            return Vec::new();
        }
        let Some(rect) = win32_apps::get_window_physical_rect(hwnd) else {
            return Vec::new();
        };
        let above = win32_apps::get_windows_above_hwnd(hwnd, std::process::id());
        compute_visible_rects(rect, &above)
    }

    pub fn push_frame(&self, bgra: Vec<u8>, width: u32, height: u32) {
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
            if raw != 0 {
                win32_impl::notify_frame_ready(raw);
            }
        }
    }

    pub fn open(self: &Arc<Self>, app: AppHandle) -> Result<bool, String> {
        #[cfg(windows)]
        {
            win32_impl::open_or_focus(Arc::clone(self), app)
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
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Direct3D::{
        D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIFactory2, IDXGISwapChain1, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
        DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
        DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetDC, GetDeviceCaps,
        InvalidateRect, ReleaseDC, SetStretchBltMode, StretchDIBits, ValidateRect, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DESKTOPHORZRES, DESKTOPVERTRES, DIB_RGB_COLORS, HALFTONE, HDC,
        PAINTSTRUCT, SRCCOPY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetClientRect, GetMessageW, GetWindowLongPtrW, IsIconic, IsWindow, LoadCursorW,
        PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
        ShowWindowAsync, TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA,
        IDC_ARROW, MSG, SIZE_MINIMIZED, SW_RESTORE, SW_SHOW, WM_APP, WM_CLOSE, WM_DESTROY,
        WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT, WM_PRINTCLIENT, WM_SIZE, WNDCLASSW, WS_EX_APPWINDOW,
        WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    const WM_APP_FRAME: u32 = WM_APP + 101;
    static CLASS_ONCE: Once = Once::new();

    /// Direct3D 11 GPU Flip-Model SwapChain presenter bound to the Safe Screen HWND.
    /// Presents raw `BGRA` pixels directly onto the DWM-composited GPU backbuffer so Discord,
    /// OBS, Zoom, and Google Meet WGC receive every frame smoothly even when 100% occluded.
    struct D3D11Presenter {
        _device: ID3D11Device,
        context: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain1,
        buf_w: u32,
        buf_h: u32,
        backend_label: &'static str,
    }

    impl D3D11Presenter {
        unsafe fn new(hwnd: HWND, init_w: u32, init_h: u32) -> Option<Self> {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];

            let (ok, label) = if D3D11CreateDevice(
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
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };

            let swap_chain = factory
                .CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)
                .ok()?;
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);

            Some(Self {
                _device: device,
                context,
                swap_chain,
                buf_w,
                buf_h,
                backend_label: label,
            })
        }

        unsafe fn present_bgra(&mut self, frame: &NativeFrameBuffer) -> bool {
            let fw = frame.width.max(0) as u32;
            let fh = frame.height.max(0) as u32;
            if fw == 0 || fh == 0 || frame.bgra.len() < (fw * fh * 4) as usize {
                return false;
            }

            // Keep SwapChain backbuffer dimensions matched 1:1 with the incoming frame so
            // UpdateSubresource uploads directly onto the GPU backbuffer with zero shader overhead.
            if fw != self.buf_w || fh != self.buf_h {
                self.context.ClearState();
                self.context.Flush();
                if self
                    .swap_chain
                    .ResizeBuffers(
                        2,
                        fw,
                        fh,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_SWAP_CHAIN_FLAG(0),
                    )
                    .is_err()
                {
                    return false;
                }
                self.buf_w = fw;
                self.buf_h = fh;
            }

            let Ok(back_buffer) = self.swap_chain.GetBuffer::<ID3D11Texture2D>(0) else {
                return false;
            };

            self.context.UpdateSubresource(
                &back_buffer,
                0,
                None,
                frame.bgra.as_ptr().cast(),
                fw * 4,
                0,
            );

            self.swap_chain.Present(0, DXGI_PRESENT(0)).is_ok()
        }
    }

    struct WindowContext {
        handle: Arc<SafeScreenHandle>,
        app: AppHandle,
        gen: u64,
        presenter: Option<D3D11Presenter>,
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

    pub fn open_or_focus(handle: Arc<SafeScreenHandle>, app: AppHandle) -> Result<bool, String> {
        let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());

        if handle.is_open() {
            let existing = handle.hwnd();
            if existing != 0 {
                unsafe {
                    let hwnd = HWND(existing as *mut core::ffi::c_void);
                    if IsWindow(hwnd).as_bool() {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                            handle.minimized.store(false, Ordering::SeqCst);
                        } else {
                            let _ = ShowWindowAsync(hwnd, SW_SHOW);
                        }
                        let _ = SetForegroundWindow(hwnd);
                        return Ok(true);
                    }
                }
            } else {
                return Ok(true);
            }
        }

        let gen = handle.generation.fetch_add(1, Ordering::SeqCst) + 1;
        handle.open.store(true, Ordering::SeqCst);
        handle.minimized.store(false, Ordering::SeqCst);

        let gui_handle = Arc::clone(&handle);
        let gui_app = app.clone();
        std::thread::spawn(move || {
            run_window_thread(gui_handle, gui_app, gen);
        });

        let prod_handle = Arc::clone(&handle);
        let prod_app = app.clone();
        std::thread::spawn(move || {
            for _ in 0..60 {
                if !prod_handle.is_open() || prod_handle.generation.load(Ordering::SeqCst) != gen {
                    return;
                }
                if prod_handle.hwnd() != 0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }

            while prod_handle.is_open()
                && prod_handle.hwnd() != 0
                && prod_handle.generation.load(Ordering::SeqCst) == gen
            {
                if prod_handle.is_minimized() {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }

                let started = std::time::Instant::now();
                if let Some((bgra, w, h)) = crate::render_native_safe_screen_frame(&prod_app) {
                    if prod_handle.generation.load(Ordering::SeqCst) == gen {
                        prod_handle.push_frame(bgra, w, h);
                    }
                }
                let elapsed = started.elapsed();
                let target = Duration::from_millis(62); // ~16 FPS smooth mirror
                if elapsed < target {
                    std::thread::sleep(target - elapsed);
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

    fn run_window_thread(handle: Arc<SafeScreenHandle>, app: AppHandle, gen: u64) {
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

            // Match the primary monitor's exact aspect ratio (e.g. 1280x800 on 16:10, 1280x720 on 16:9)
            let (client_w, client_h) = initial_client_size();
            let mut adj = RECT {
                left: 0,
                top: 0,
                right: client_w,
                bottom: client_h,
            };
            let _ = AdjustWindowRectEx(&mut adj, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW);
            let outer_w = adj.right - adj.left;
            let outer_h = adj.bottom - adj.top;

            let hwnd = match CreateWindowExW(
                WS_EX_APPWINDOW,
                class_name,
                w!("OpenScreen Safe Screen"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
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

            // Explicitly ensure Safe Screen IS capturable by Discord, Zoom, Google Meet, and OBS
            let _ = win32_apps::set_window_capture_bypass(hwnd.0 as isize, false);

            let presenter = D3D11Presenter::new(hwnd, client_w as u32, client_h as u32);
            let label = presenter
                .as_ref()
                .map(|p| p.backend_label)
                .unwrap_or("gdi-fallback");

            *handle
                .renderer_name
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = label.to_string();

            let ctx = Box::new(WindowContext {
                handle: Arc::clone(&handle),
                app: app.clone(),
                gen,
                presenter,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

            if handle.generation.load(Ordering::SeqCst) == gen {
                handle.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
                handle.open.store(true, Ordering::SeqCst);
                let _ = app.emit("openscreen://state-changed", ());
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).into() {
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
        let cw = (client.right - client.left).max(1);
        let ch = (client.bottom - client.top).max(1);

        let guard = handle
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(ref frame) = *guard else {
            let black = CreateSolidBrush(COLORREF(0x0000_0000));
            let _ = FillRect(hdc, &client, black);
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
                    left: 0,
                    top: 0,
                    right: dx,
                    bottom: ch,
                };
                let right_bar = RECT {
                    left: dx + dw,
                    top: 0,
                    right: cw,
                    bottom: ch,
                };
                let _ = FillRect(hdc, &left_bar, black);
                let _ = FillRect(hdc, &right_bar, black);
            }
            if dy > 0 {
                let top_bar = RECT {
                    left: 0,
                    top: 0,
                    right: cw,
                    bottom: dy,
                };
                let bot_bar = RECT {
                    left: 0,
                    top: dy + dh,
                    right: cw,
                    bottom: ch,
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
            dx,
            dy,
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

    unsafe extern "system" fn safe_screen_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;

        match msg {
            WM_ERASEBKGND => LRESULT(1),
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
                    // Immediately re-present on resize when using GPU SwapChain
                    if let Some(ref mut presenter) = ctx.presenter {
                        let guard = ctx
                            .handle
                            .latest_frame
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Some(ref frame) = *guard {
                            let _ = presenter.present_bgra(frame);
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_APP_FRAME => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if let Some(ref mut presenter) = ctx.presenter {
                        let presented = {
                            let guard = ctx
                                .handle
                                .latest_frame
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            guard.as_ref().is_some_and(|f| presenter.present_bgra(f))
                        };
                        if presented {
                            return LRESULT(0);
                        }
                    }
                    // Fallback only if D3D11 SwapChain was unavailable
                    let _ = InvalidateRect(hwnd, None, false);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                if !ctx_ptr.is_null() {
                    let ctx = &mut *ctx_ptr;
                    if let Some(ref mut presenter) = ctx.presenter {
                        // Never mix GDI BeginPaint onto a DXGI Flip-Model SwapChain HWND!
                        let _ = ValidateRect(hwnd, None);
                        let guard = ctx
                            .handle
                            .latest_frame
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Some(ref frame) = *guard {
                            let _ = presenter.present_bgra(frame);
                        }
                        return LRESULT(0);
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
