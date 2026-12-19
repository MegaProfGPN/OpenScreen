use super::d3d11::D3D11Presenter;
use super::{NativeFrameBuffer, SafeScreenHandle};
use crate::win32_apps;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect,
    SetStretchBltMode, StretchDIBits, UpdateWindow, ValidateRect, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HALFTONE, HDC, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, GetClientRect, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, IsIconic, PostQuitMessage, SetWindowLongPtrW, SetWindowPos, GWLP_USERDATA,
    HWND_BOTTOM, HWND_TOP, SC_MINIMIZE, SIZE_MINIMIZED, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, WA_INACTIVE, WM_ACTIVATE,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_NCDESTROY, WM_PAINT, WM_PRINT, WM_PRINTCLIENT,
    WM_SIZE, WM_SYSCOMMAND,
};

pub(super) const WM_APP_FRAME: u32 = WM_APP + 101;
pub(super) const WM_APP_RESTORE_ON_SCREEN: u32 = WM_APP + 102;
pub(super) const WM_APP_ENSURE_ON_SCREEN_BOTTOM: u32 = WM_APP + 103;
pub(super) const WM_APP_PARK_BACKGROUND: u32 = WM_APP + 104;
const PRF_NONCLIENT: u32 = 0x0000_0002;
const PRF_CLIENT: u32 = 0x0000_0004;
const PRF_ERASEBKGND: u32 = 0x0000_0008;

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

pub(super) unsafe fn current_background_origin() -> ((i32, i32), bool) {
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

pub(super) struct WindowContext {
    pub(super) handle: Arc<SafeScreenHandle>,
    pub(super) app: AppHandle,
    pub(super) gen: u64,
    pub(super) presenter: Option<D3D11Presenter>,
    pub(super) parked: bool,
    pub(super) saved_pos: (i32, i32),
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

    let frame = {
        let guard = handle
            .latest_frame
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|f| NativeFrameBuffer {
            bgra: Arc::clone(&f.bgra),
            width: f.width,
            height: f.height,
        })
    };
    let Some(frame) = frame else {
        let black = CreateSolidBrush(COLORREF(0x0000_0000));
        let _ = FillRect(hdc, &target_rect, black);
        let _ = DeleteObject(black);
        return;
    };

    let expected_len = (frame.width.max(0) as usize)
        .checked_mul(frame.height.max(0) as usize)
        .and_then(|n| n.checked_mul(4));
    if frame.width <= 0
        || frame.height <= 0
        || expected_len.is_none_or(|len| frame.bgra.len() < len)
    {
        let black = CreateSolidBrush(COLORREF(0x0000_0000));
        let _ = FillRect(hdc, &target_rect, black);
        let _ = DeleteObject(black);
        return;
    }

    let src_aspect = frame.width as f32 / frame.height as f32;
    let dst_aspect = cw as f32 / ch as f32;
    let (dx, dy, dw, dh) = if (src_aspect - dst_aspect).abs() < 0.01 {
        (0, 0, cw, ch)
    } else if dst_aspect > src_aspect {
        let w = ((ch as f32) * src_aspect).round().clamp(1.0, cw as f32) as i32;
        ((cw - w) / 2, 0, w, ch)
    } else {
        let h = ((cw as f32) / src_aspect).round().clamp(1.0, ch as f32) as i32;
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
        let should_emit = {
            let _guard = ctx
                .handle
                .open_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                ctx.handle.using_d3d11.store(false, Ordering::SeqCst);
                *ctx.handle
                    .renderer_name
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = "gdi-fallback".into();
                true
            } else {
                false
            }
        };
        if should_emit {
            let _ = ctx.app.emit("openscreen://state-changed", ());
        }
    }
    false
}

pub(super) unsafe extern "system" fn safe_screen_wnd_proc(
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
                    if !ctx.parked && !IsIconic(hwnd).as_bool() {
                        let mut rc = RECT::default();
                        if GetWindowRect(hwnd, &mut rc).is_ok()
                            && rc.left > -16000
                            && rc.top > -16000
                        {
                            ctx.saved_pos = (rc.left, rc.top);
                        }
                    }
                    ctx.parked = is_parked;
                    let _guard = ctx
                        .handle
                        .open_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                        ctx.handle.parked.store(is_parked, Ordering::SeqCst);
                    }
                }
                let _ = SetWindowPos(hwnd, HWND_BOTTOM, px, py, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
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
                    {
                        let _guard = ctx
                            .handle
                            .open_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                            ctx.handle.parked.store(false, Ordering::SeqCst);
                        }
                    }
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
                if !ctx.parked && !IsIconic(hwnd).as_bool() {
                    let mut rc = RECT::default();
                    if GetWindowRect(hwnd, &mut rc).is_ok() && rc.left > -16000 && rc.top > -16000 {
                        ctx.saved_pos = (rc.left, rc.top);
                    }
                }
                ctx.parked = is_parked;
                let _guard = ctx
                    .handle
                    .open_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                    ctx.handle.parked.store(is_parked, Ordering::SeqCst);
                }
            }
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, px, py, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            LRESULT(0)
        }
        WM_APP_RESTORE_ON_SCREEN => {
            if !ctx_ptr.is_null() {
                let ctx = &mut *ctx_ptr;
                if ctx.parked {
                    ctx.parked = false;
                    {
                        let _guard = ctx
                            .handle
                            .open_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                            ctx.handle.parked.store(false, Ordering::SeqCst);
                        }
                    }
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
                    let should_emit = {
                        let _guard = ctx
                            .handle
                            .open_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                            ctx.handle.using_d3d11.store(false, Ordering::SeqCst);
                            *ctx.handle
                                .renderer_name
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = "gdi-zoom-compat".into();
                            true
                        } else {
                            false
                        }
                    };
                    if should_emit {
                        let _ = ctx.app.emit("openscreen://state-changed", ());
                    }
                }
                if ctx.parked {
                    // Move from far off-screen (x > virtual_w) to the hidden 2x2 taskbar corner
                    // so Zoom's Share Picker detects it while staying visually hidden from Desktop!
                    let (zx, zy) = current_zoom_parked_origin();
                    let _ =
                        SetWindowPos(hwnd, HWND_BOTTOM, zx, zy, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                }
                let _ = InvalidateRect(hwnd, None, false);
                let _ = UpdateWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if !ctx_ptr.is_null() {
                let ctx = &mut *ctx_ptr;
                let should_emit_size = {
                    let _guard = ctx
                        .handle
                        .open_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                        let is_min = wparam.0 as u32 == SIZE_MINIMIZED;
                        let prev = ctx.handle.minimized.swap(is_min, Ordering::SeqCst);
                        prev != is_min
                    } else {
                        false
                    }
                };
                if should_emit_size {
                    let _ = ctx.app.emit("openscreen://state-changed", ());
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
                let should_emit_destroy = {
                    let _guard = ctx
                        .handle
                        .open_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if ctx.handle.generation.load(Ordering::SeqCst) == ctx.gen {
                        ctx.handle.open.store(false, Ordering::SeqCst);
                        ctx.handle.minimized.store(false, Ordering::SeqCst);
                        ctx.handle.parked.store(false, Ordering::SeqCst);
                        ctx.handle.using_d3d11.store(false, Ordering::SeqCst);
                        ctx.handle.frame_pending.store(false, Ordering::SeqCst);
                        ctx.handle.hwnd.store(0, Ordering::SeqCst);
                        *ctx.handle
                            .renderer_name
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = "stopped".into();
                        true
                    } else {
                        false
                    }
                };
                if should_emit_destroy {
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
