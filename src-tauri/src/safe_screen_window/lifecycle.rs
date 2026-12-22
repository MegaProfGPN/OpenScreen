use super::d3d11::D3D11Presenter;
use super::wndproc::{
    current_background_origin, safe_screen_wnd_proc, WindowContext, WM_APP_ENSURE_ON_SCREEN_BOTTOM,
    WM_APP_FRAME, WM_APP_PARK_BACKGROUND, WM_APP_RESTORE_ON_SCREEN,
};
use super::SafeScreenHandle;
use crate::win32_apps;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Once};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetDeviceCaps, ReleaseDC, DESKTOPHORZRES, DESKTOPVERTRES,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, IsIconic, IsWindow, LoadCursorW, PostMessageW, RegisterClassW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_BOTTOM, HWND_TOP, IDC_ARROW, MSG,
    SWP_NOACTIVATE, SWP_NOSIZE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WM_CLOSE, WNDCLASSW,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

static CLASS_ONCE: Once = Once::new();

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
    let (gen, focus_target) = {
        let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());

        if handle.is_open() {
            let existing = handle.hwnd();
            if existing != 0 {
                let current_gen = handle.generation.load(Ordering::SeqCst);
                let live_window = unsafe {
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
                            return Ok(true);
                        }
                        let _ = PostMessageW(hwnd, WM_APP_RESTORE_ON_SCREEN, WPARAM(0), LPARAM(0));
                        true
                    } else {
                        false
                    }
                };
                if live_window {
                    (current_gen, Some(existing))
                } else {
                    let g = handle.generation.fetch_add(1, Ordering::SeqCst) + 1;
                    handle.hwnd.store(0, Ordering::SeqCst);
                    handle.parked.store(false, Ordering::SeqCst);
                    handle.using_d3d11.store(false, Ordering::SeqCst);
                    handle.frame_pending.store(false, Ordering::SeqCst);
                    handle.pending_foreground.store(false, Ordering::SeqCst);
                    handle.open.store(true, Ordering::SeqCst);
                    handle.minimized.store(false, Ordering::SeqCst);
                    (g, None)
                }
            } else {
                // Window thread is still starting up: remember foreground request so it shows
                // visibly once created instead of silently dropping it.
                if !background {
                    handle.pending_foreground.store(true, Ordering::SeqCst);
                }
                return Ok(true);
            }
        } else {
            let g = handle.generation.fetch_add(1, Ordering::SeqCst) + 1;
            handle.hwnd.store(0, Ordering::SeqCst);
            handle.parked.store(false, Ordering::SeqCst);
            handle.using_d3d11.store(false, Ordering::SeqCst);
            handle.frame_pending.store(false, Ordering::SeqCst);
            handle.pending_foreground.store(false, Ordering::SeqCst);
            handle.open.store(true, Ordering::SeqCst);
            handle.minimized.store(false, Ordering::SeqCst);
            (g, None)
        }
    };

    if let Some(raw_hwnd) = focus_target {
        // Call `SetForegroundWindow` strictly outside `open_lock` to avoid latent AB-BA
        // deadlocks when input queues are attached via IME/accessibility hooks, and guard
        // against a concurrent `close()` destroying the HWND before we focus it.
        if handle.is_open() && handle.generation.load(Ordering::SeqCst) == gen {
            unsafe {
                let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
                if IsWindow(hwnd).as_bool() {
                    let _ = SetForegroundWindow(hwnd);
                }
            }
        }
        return Ok(true);
    }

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
            // `render_native_safe_screen_frame` pushes directly under `publish_lock`
            // so in-flight frames can never overwrite a concurrent Panic Blackout!
            let rendered = crate::render_native_safe_screen_frame(&prod_app, gen).is_some();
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

pub(super) fn compute_initial_client_size(phys_w: i32, phys_h: i32) -> (i32, i32) {
    if phys_w <= 0 || phys_h <= 0 {
        return (1120, 630);
    }
    // Keep the initial Safe Screen window compact (~67% of the display, max 1280px wide) so it
    // never fills the laptop screen, while D3D11 SwapChain & capture remain sharp Full HD 1920px.
    let target_w = (((phys_w as f32) * 0.67).round() as i32)
        .clamp(640, 1280)
        .min(phys_w);
    let target_h = ((phys_h as f32) * (target_w as f32 / phys_w as f32))
        .round()
        .clamp(360.0, 900.0) as i32;
    (target_w, target_h)
}

unsafe fn initial_client_size() -> (i32, i32) {
    let screen_dc = GetDC(None);
    if screen_dc.is_invalid() {
        return (1120, 630);
    }
    let pw = GetDeviceCaps(screen_dc, DESKTOPHORZRES);
    let ph = GetDeviceCaps(screen_dc, DESKTOPVERTRES);
    let _ = ReleaseDC(None, screen_dc);

    compute_initial_client_size(pw, ph)
}

fn run_window_thread(handle: Arc<SafeScreenHandle>, app: AppHandle, gen: u64, background: bool) {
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
                let should_emit = {
                    let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if handle.generation.load(Ordering::SeqCst) == gen {
                        handle.open.store(false, Ordering::SeqCst);
                        handle.minimized.store(false, Ordering::SeqCst);
                        handle.parked.store(false, Ordering::SeqCst);
                        handle.using_d3d11.store(false, Ordering::SeqCst);
                        handle.frame_pending.store(false, Ordering::SeqCst);
                        handle.pending_foreground.store(false, Ordering::SeqCst);
                        handle.hwnd.store(0, Ordering::SeqCst);
                        *handle
                            .renderer_name
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                        *handle
                            .latest_frame
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        true
                    } else {
                        false
                    }
                };
                if should_emit {
                    let _ = app.emit("openscreen://state-changed", ());
                }
                return;
            }
        };

        if handle.generation.load(Ordering::SeqCst) != gen {
            let _ = DestroyWindow(hwnd);
            return;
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

        let open_foreground =
            !background || handle.pending_foreground.swap(false, Ordering::SeqCst);
        let initial_parked = init_parked && !open_foreground;

        // Attach WindowContext BEFORE ShowWindow so the very first synchronous WM_PAINT
        // cleanly fills solid black with zero white flash!
        let ctx = Box::new(WindowContext {
            handle: Arc::clone(&handle),
            app: app.clone(),
            gen,
            presenter,
            parked: initial_parked,
            saved_pos: (80, 60),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

        if open_foreground {
            if background {
                // Move explicitly on-screen even if Windows foreground lock denies SetForegroundWindow
                let _ = SetWindowPos(hwnd, HWND_TOP, 80, 60, 0, 0, SWP_NOSIZE);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        } else {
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
        }

        // Read live `ctx.parked` on the window thread so a synchronous `WM_ACTIVATE` during
        // `ShowWindow`/`SetWindowPos` that unparked the window is never clobbered back to `true`.
        let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;
        let ctx_parked = if !ctx_ptr.is_null() {
            (*ctx_ptr).parked
        } else {
            initial_parked
        };

        let (should_destroy, late_foreground) = {
            let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());
            if handle.generation.load(Ordering::SeqCst) != gen {
                (true, false)
            } else {
                // Re-check `pending_foreground` inside `open_lock` so an `open()` arriving
                // between initial `ShowWindow` and `hwnd` publish is never lost.
                let late_fg =
                    !open_foreground && handle.pending_foreground.swap(false, Ordering::SeqCst);
                handle
                    .parked
                    .store(ctx_parked && !late_fg, Ordering::SeqCst);
                handle.using_d3d11.store(has_d3d11, Ordering::SeqCst);
                *handle
                    .renderer_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = label.to_string();
                handle.hwnd.store(hwnd.0 as isize, Ordering::SeqCst);
                handle.open.store(true, Ordering::SeqCst);
                (false, late_fg)
            }
        };
        if should_destroy {
            let _ = DestroyWindow(hwnd);
            return;
        }
        if late_foreground && handle.generation.load(Ordering::SeqCst) == gen {
            if !ctx_ptr.is_null() {
                (*ctx_ptr).parked = false;
            }
            let _ = SetWindowPos(hwnd, HWND_TOP, 80, 60, 0, 0, SWP_NOSIZE);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        let _ = app.emit("openscreen://state-changed", ());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let should_emit_closed = {
            let _guard = handle.open_lock.lock().unwrap_or_else(|e| e.into_inner());
            if handle.generation.load(Ordering::SeqCst) == gen {
                handle.hwnd.store(0, Ordering::SeqCst);
                handle.open.store(false, Ordering::SeqCst);
                handle.minimized.store(false, Ordering::SeqCst);
                handle.using_d3d11.store(false, Ordering::SeqCst);
                *handle
                    .renderer_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                *handle
                    .latest_frame
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                true
            } else {
                false
            }
        };
        if should_emit_closed {
            let _ = app.emit("openscreen://state-changed", ());
        }
    }
}
