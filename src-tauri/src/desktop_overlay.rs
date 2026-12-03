use crate::models::{
    DetectedApp, ProtectionRule, RedactionMode, RuleCategory, ShareMode, WindowRect,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct OverlayConfig {
    pub live: bool,
    pub share_mode: ShareMode,
    pub panic_blackout: bool,
    pub rules: Vec<ProtectionRule>,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            live: true,
            share_mode: ShareMode::SafeScreen,
            panic_blackout: false,
            rules: Vec::new(),
        }
    }
}

pub struct OverlayController {
    config: Mutex<OverlayConfig>,
    hidden_apps: Mutex<Vec<DetectedApp>>,
    shutdown: AtomicBool,
}

impl OverlayController {
    pub fn new(initial: OverlayConfig) -> Arc<Self> {
        Arc::new(Self {
            config: Mutex::new(initial),
            hidden_apps: Mutex::new(Vec::new()),
            shutdown: AtomicBool::new(false),
        })
    }

    pub fn update(&self, next: OverlayConfig) {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = next;
    }

    pub fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    /// Returns apps currently hidden via `SW_HIDE` (in `EntireScreen` mode) so they remain
    /// listed and controllable inside OpenScreen's "Detected apps on device".
    pub fn hidden_apps_snapshot(&self) -> Vec<DetectedApp> {
        self.hidden_apps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(windows)]
    fn set_hidden_apps(&self, apps: Vec<DetectedApp>) {
        *self.hidden_apps.lock().unwrap_or_else(|e| e.into_inner()) = apps;
    }

    #[cfg(windows)]
    fn snapshot(&self) -> OverlayConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(windows)]
    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }
}

/// Pure helper: checks whether an app matches an enabled non-OCR rule (even if minimized/hidden).
pub fn match_rule_for_overlay(
    app: &DetectedApp,
    rules: &[ProtectionRule],
) -> Option<(String, RedactionMode)> {
    let mut probe = app.clone();
    probe.is_minimized = false;
    probe.rect = WindowRect {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    };

    for rule in rules {
        if !rule.enabled || rule.category == RuleCategory::Ocr {
            continue;
        }
        if rule.matches_app(&probe) {
            return Some((rule.id.clone(), rule.mode));
        }
    }
    None
}

/// Pure helper: checks whether a previously `SW_HIDE`-hidden window should STAY hidden.
pub fn should_stay_hidden(rule_id: &str, config: &OverlayConfig) -> bool {
    if !config.live || config.share_mode != ShareMode::EntireScreen {
        return false;
    }
    config
        .rules
        .iter()
        .any(|r| r.id == rule_id && r.enabled && r.mode == RedactionMode::Hide)
}

/// Starts the native Win32 Direct Desktop Shield thread used ONLY when `ShareMode::EntireScreen`
/// is active (for users sharing `Screens -> Screen 1` directly in Discord/Zoom/OBS):
/// - `Blur`: captures target HWND via `PrintWindow(PW_RENDERFULLCONTENT)`, applies 3-pass Gaussian
///   blur, and paints onto an opaque click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT`, alpha 255)
///   overlay positioned immediately above the target window in native Win32 Z-order.
/// - `Cover`: paints pure solid black (`#000000`) click-through overlay above the target window.
/// - `Hide`: calls `ShowWindowAsync(hwnd, SW_HIDE)` so the app vanishes from BOTH Screen 1 AND
///   the Windows Taskbar, and automatically restores (`SW_SHOW`) when disabled, switched back to
///   `SafeScreen`, paused (`Standby`), or when OpenScreen closes.
/// - `Panic Blackout`: covers the entire virtual screen with pure black (`#000000`).
#[cfg(windows)]
pub fn start_overlay_thread(controller: Arc<OverlayController>) {
    std::thread::spawn(move || {
        win32_impl::run_overlay_loop(controller);
    });
}

#[cfg(not(windows))]
pub fn start_overlay_thread(_controller: Arc<OverlayController>) {}

#[cfg(windows)]
mod win32_impl {
    use super::{match_rule_for_overlay, should_stay_hidden, OverlayConfig, OverlayController};
    use crate::models::{DetectedApp, RedactionMode, ShareMode, WindowRect};
    use crate::redactor::apply_blur;
    use crate::win32_apps;
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Once};
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC,
        DeleteObject, EndPaint, FillRect, GetDC, GetDIBits, InvalidateRect, ReleaseDC,
        SelectObject, SetStretchBltMode, StretchBlt, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, COLORONCOLOR, DIB_RGB_COLORS, HALFTONE, PAINTSTRUCT, SRCCOPY,
    };
    use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, IsWindow, PeekMessageW,
        RegisterClassW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        ShowWindowAsync, TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, GWL_EXSTYLE,
        GW_HWNDPREV, HWND_TOP, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SW_HIDE, SW_SHOW, WM_ERASEBKGND, WM_NCHITTEST, WM_PAINT, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const HTTRANSPARENT: isize = -1;
    static CLASS_ONCE: Once = Once::new();

    struct OverlayPaintState {
        mode: RedactionMode,
        blur_bgra: Vec<u8>,
        blur_w: i32,
        blur_h: i32,
    }

    struct ActiveOverlay {
        hwnd: HWND,
        mode: RedactionMode,
        last_rect: WindowRect,
        last_blur_capture: Instant,
        paint_ptr: *mut OverlayPaintState,
    }

    struct HiddenEntry {
        rule_id: String,
        app: DetectedApp,
    }

    fn ensure_class_registered() {
        CLASS_ONCE.call_once(|| unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinst,
                lpszClassName: w!("OpenScreenEntireShieldClass"),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
        });
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCHITTEST => LRESULT(HTTRANSPARENT),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut client = RECT::default();
                let _ = GetClientRect(hwnd, &mut client);

                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const OverlayPaintState;
                let painted_blur = if !ptr.is_null() {
                    let st = &*ptr;
                    if st.mode == RedactionMode::Blur
                        && st.blur_w > 0
                        && st.blur_h > 0
                        && !st.blur_bgra.is_empty()
                    {
                        let bmi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: st.blur_w,
                                biHeight: -st.blur_h,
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
                            0,
                            0,
                            (client.right - client.left).max(1),
                            (client.bottom - client.top).max(1),
                            0,
                            0,
                            st.blur_w,
                            st.blur_h,
                            Some(st.blur_bgra.as_ptr().cast()),
                            &bmi,
                            DIB_RGB_COLORS,
                            SRCCOPY,
                        );
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };

                if !painted_blur {
                    let black = CreateSolidBrush(COLORREF(0x0000_0000));
                    let _ = FillRect(hdc, &client, black);
                    let _ = DeleteObject(black);
                }

                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn create_overlay_window(
        mode: RedactionMode,
        rect: WindowRect,
        topmost: bool,
    ) -> Option<(HWND, *mut OverlayPaintState)> {
        ensure_class_registered();
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let mut ex_style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if topmost {
            ex_style |= WS_EX_TOPMOST;
        }

        let hwnd = CreateWindowExW(
            ex_style,
            w!("OpenScreenEntireShieldClass"),
            w!(""),
            WS_POPUP,
            rect.x,
            rect.y,
            rect.width.max(1),
            rect.height.max(1),
            None,
            None,
            hinst,
            None,
        )
        .ok()?;

        // Explicitly capturable by Discord/Zoom/OBS Screen 1 capture AND 100% opaque (alpha 255)
        let _ = win32_apps::set_window_capture_bypass(hwnd.0 as isize, false);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);

        let state = Box::new(OverlayPaintState {
            mode,
            blur_bgra: Vec::new(),
            blur_w: 0,
            blur_h: 0,
        });
        let ptr = Box::into_raw(state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        Some((hwnd, ptr))
    }

    unsafe fn destroy_overlay(ov: ActiveOverlay) {
        SetWindowLongPtrW(ov.hwnd, GWLP_USERDATA, 0);
        let _ = DestroyWindow(ov.hwnd);
        if !ov.paint_ptr.is_null() {
            drop(Box::from_raw(ov.paint_ptr));
        }
    }

    /// Captures ONLY `target_hwnd` via `PrintWindow(PW_RENDERFULLCONTENT)` (cropping invisible
    /// DWM drop-shadows), downscales to max 360px wide, and applies 3-pass Gaussian blur.
    unsafe fn capture_blurred_window(target_raw: isize) -> Option<(Vec<u8>, i32, i32)> {
        let target = HWND(target_raw as *mut core::ffi::c_void);
        if !IsWindow(target).as_bool() {
            return None;
        }

        let mut wr = RECT::default();
        GetWindowRect(target, &mut wr).ok()?;
        let raw_w = wr.right - wr.left;
        let raw_h = wr.bottom - wr.top;
        if raw_w <= 4 || raw_h <= 4 {
            return None;
        }

        let mut ext = RECT::default();
        let (crop_x, crop_y, crop_w, crop_h) = if DwmGetWindowAttribute(
            target,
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

        let ok = PrintWindow(target, src_dc, PRINT_WINDOW_FLAGS(2)).as_bool()
            || PrintWindow(target, src_dc, PRINT_WINDOW_FLAGS(0)).as_bool();

        let mut result = None;
        if ok {
            let target_w = crop_w.clamp(16, 360);
            let target_h = ((crop_h as f32) * (target_w as f32 / crop_w as f32))
                .round()
                .clamp(16.0, 360.0) as i32;

            let small_dc = CreateCompatibleDC(screen_dc);
            let small_bmp = CreateCompatibleBitmap(screen_dc, target_w, target_h);
            let old_small = SelectObject(small_dc, small_bmp);

            let _ = SetStretchBltMode(small_dc, COLORONCOLOR);
            let blt = StretchBlt(
                small_dc, 0, 0, target_w, target_h, src_dc, crop_x, crop_y, crop_w, crop_h, SRCCOPY,
            )
            .as_bool();

            if blt {
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: target_w,
                        biHeight: -target_h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bgra = vec![0u8; (target_w * target_h * 4) as usize];
                let lines = GetDIBits(
                    small_dc,
                    small_bmp,
                    0,
                    target_h as u32,
                    Some(bgra.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if lines > 0 {
                    let has_pixels = bgra.iter().step_by(32).any(|&b| b > 4);
                    if !has_pixels {
                        // Subtle dark frosted fallback for DRM/elevated windows
                        for px in bgra.as_chunks_mut::<4>().0 {
                            px[0] = 36;
                            px[1] = 30;
                            px[2] = 28;
                            px[3] = 255;
                        }
                    } else {
                        for px in bgra.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                        apply_blur(
                            &mut bgra,
                            target_w as u32,
                            target_h as u32,
                            WindowRect {
                                x: 0,
                                y: 0,
                                width: target_w,
                                height: target_h,
                            },
                            10,
                        );
                    }
                    result = Some((bgra, target_w, target_h));
                }
            }

            SelectObject(small_dc, old_small);
            let _ = DeleteObject(small_bmp);
            let _ = DeleteDC(small_dc);
        }

        SelectObject(src_dc, old_src);
        let _ = DeleteObject(src_bmp);
        let _ = DeleteDC(src_dc);
        let _ = ReleaseDC(None, screen_dc);
        result
    }

    /// Positions `overlay` immediately above `target` in native Windows Z-order (skipping
    /// our own overlays and `WS_EX_TOPMOST` windows so normal windows in front of `target`
    /// naturally occlude the overlay, while the overlay stays strictly above `target`!).
    unsafe fn position_above_target(
        overlay: HWND,
        target: HWND,
        rect: WindowRect,
        own_overlays: &HashSet<isize>,
    ) {
        let mut insert_after = HWND_TOP;
        let mut cur = target;
        for _ in 0..64 {
            let Ok(prev) = GetWindow(cur, GW_HWNDPREV) else {
                break;
            };
            if prev.is_invalid() || prev == cur {
                break;
            }
            cur = prev;
            if prev == overlay || own_overlays.contains(&(prev.0 as isize)) {
                continue;
            }
            let ex = GetWindowLongPtrW(prev, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TOPMOST.0) != 0 {
                continue;
            }
            insert_after = prev;
            break;
        }

        let _ = SetWindowPos(
            overlay,
            insert_after,
            rect.x,
            rect.y,
            rect.width.max(1),
            rect.height.max(1),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }

    unsafe fn pump_messages() {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    pub fn run_overlay_loop(controller: Arc<OverlayController>) {
        let mut overlays: HashMap<isize, ActiveOverlay> = HashMap::new();
        let mut hidden_windows: HashMap<isize, HiddenEntry> = HashMap::new();
        let mut blackout_ov: Option<ActiveOverlay> = None;

        while !controller.is_shutdown() {
            unsafe {
                pump_messages();
            }

            let cfg: OverlayConfig = controller.snapshot();
            let entire_active = cfg.live && cfg.share_mode == ShareMode::EntireScreen;

            // 1. Restore any SW_HIDE windows that should no longer stay hidden
            let mut to_restore = Vec::new();
            for (&hwnd_raw, entry) in &hidden_windows {
                let alive = unsafe { IsWindow(HWND(hwnd_raw as *mut core::ffi::c_void)).as_bool() };
                if !alive || !should_stay_hidden(&entry.rule_id, &cfg) {
                    to_restore.push(hwnd_raw);
                }
            }
            for hwnd_raw in to_restore {
                if hidden_windows.remove(&hwnd_raw).is_some() {
                    unsafe {
                        let h = HWND(hwnd_raw as *mut core::ffi::c_void);
                        if IsWindow(h).as_bool() {
                            let _ = ShowWindowAsync(h, SW_SHOW);
                        }
                    }
                }
            }

            // 2. If NOT in active Entire Screen mode, destroy all overlays and sleep lightly
            if !entire_active {
                if let Some(ov) = blackout_ov.take() {
                    unsafe { destroy_overlay(ov) };
                }
                for (_, ov) in overlays.drain() {
                    unsafe { destroy_overlay(ov) };
                }
                controller.set_hidden_apps(Vec::new());
                std::thread::sleep(Duration::from_millis(80));
                continue;
            }

            // 3. Panic Blackout covers the entire virtual screen in Entire Screen mode
            if cfg.panic_blackout {
                for (_, ov) in overlays.drain() {
                    unsafe { destroy_overlay(ov) };
                }
                unsafe {
                    let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
                    let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
                    let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920);
                    let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1080);
                    let vrect = WindowRect {
                        x: vx,
                        y: vy,
                        width: vw,
                        height: vh,
                    };
                    if blackout_ov.is_none() {
                        if let Some((hwnd, ptr)) =
                            create_overlay_window(RedactionMode::Cover, vrect, true)
                        {
                            blackout_ov = Some(ActiveOverlay {
                                hwnd,
                                mode: RedactionMode::Cover,
                                last_rect: vrect,
                                last_blur_capture: Instant::now(),
                                paint_ptr: ptr,
                            });
                        }
                    }
                    if let Some(ref ov) = blackout_ov {
                        let _ = SetWindowPos(
                            ov.hwnd,
                            HWND_TOPMOST,
                            vrect.x,
                            vrect.y,
                            vrect.width,
                            vrect.height,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                }
                controller
                    .set_hidden_apps(hidden_windows.values().map(|e| e.app.clone()).collect());
                std::thread::sleep(Duration::from_millis(50));
                continue;
            } else if let Some(ov) = blackout_ov.take() {
                unsafe { destroy_overlay(ov) };
            }

            // 4. Match active desktop windows against enabled rules
            let detected = win32_apps::enumerate_detected_apps(std::process::id());
            let mut desired_overlays: HashMap<isize, (RedactionMode, WindowRect)> = HashMap::new();

            for app in detected {
                let Some((rule_id, mode)) = match_rule_for_overlay(&app, &cfg.rules) else {
                    continue;
                };

                if mode == RedactionMode::Hide {
                    // Hide completely from BOTH Screen 1 AND Windows Taskbar via SW_HIDE
                    unsafe {
                        let target = HWND(app.hwnd as *mut core::ffi::c_void);
                        let _ = ShowWindowAsync(target, SW_HIDE);
                    }
                    hidden_windows.insert(
                        app.hwnd,
                        HiddenEntry {
                            rule_id,
                            app: app.clone(),
                        },
                    );
                } else if !app.is_minimized && app.rect.is_valid() {
                    desired_overlays.insert(app.hwnd, (mode, app.rect));
                }
            }

            controller.set_hidden_apps(hidden_windows.values().map(|e| e.app.clone()).collect());

            // 5. Remove stale overlays
            let stale_keys: Vec<isize> = overlays
                .keys()
                .copied()
                .filter(|k| !desired_overlays.contains_key(k))
                .collect();
            for k in stale_keys {
                if let Some(ov) = overlays.remove(&k) {
                    unsafe { destroy_overlay(ov) };
                }
            }

            // 6. Create or update Blur / Cover overlays
            let own_set: HashSet<isize> = overlays.values().map(|o| o.hwnd.0 as isize).collect();
            for (target_raw, (mode, rect)) in desired_overlays {
                let needs_recreate = overlays
                    .get(&target_raw)
                    .is_none_or(|existing| existing.mode != mode);

                if needs_recreate {
                    if let Some(old) = overlays.remove(&target_raw) {
                        unsafe { destroy_overlay(old) };
                    }
                    if let Some((hwnd, ptr)) = unsafe { create_overlay_window(mode, rect, false) } {
                        let mut ov = ActiveOverlay {
                            hwnd,
                            mode,
                            last_rect: rect,
                            last_blur_capture: Instant::now() - Duration::from_secs(5),
                            paint_ptr: ptr,
                        };
                        if mode == RedactionMode::Blur {
                            if let Some((bgra, bw, bh)) =
                                unsafe { capture_blurred_window(target_raw) }
                            {
                                unsafe {
                                    (*ov.paint_ptr).blur_bgra = bgra;
                                    (*ov.paint_ptr).blur_w = bw;
                                    (*ov.paint_ptr).blur_h = bh;
                                }
                                ov.last_blur_capture = Instant::now();
                            }
                        }
                        unsafe {
                            let target = HWND(target_raw as *mut core::ffi::c_void);
                            position_above_target(ov.hwnd, target, rect, &own_set);
                            let _ = InvalidateRect(ov.hwnd, None, false);
                        }
                        overlays.insert(target_raw, ov);
                    }
                } else if let Some(ov) = overlays.get_mut(&target_raw) {
                    let moved = ov.last_rect != rect;
                    if mode == RedactionMode::Blur
                        && (moved || ov.last_blur_capture.elapsed() >= Duration::from_millis(160))
                    {
                        if let Some((bgra, bw, bh)) = unsafe { capture_blurred_window(target_raw) }
                        {
                            unsafe {
                                (*ov.paint_ptr).blur_bgra = bgra;
                                (*ov.paint_ptr).blur_w = bw;
                                (*ov.paint_ptr).blur_h = bh;
                                let _ = InvalidateRect(ov.hwnd, None, false);
                            }
                            ov.last_blur_capture = Instant::now();
                        }
                    }
                    ov.last_rect = rect;
                    unsafe {
                        let target = HWND(target_raw as *mut core::ffi::c_void);
                        position_above_target(ov.hwnd, target, rect, &own_set);
                    }
                }
            }

            std::thread::sleep(Duration::from_millis(45));
        }

        // Shutdown cleanup: ALWAYS restore all SW_HIDE windows & destroy every overlay!
        for (hwnd_raw, _) in hidden_windows.drain() {
            unsafe {
                let h = HWND(hwnd_raw as *mut core::ffi::c_void);
                if IsWindow(h).as_bool() {
                    let _ = ShowWindowAsync(h, SW_SHOW);
                }
            }
        }
        if let Some(ov) = blackout_ov.take() {
            unsafe { destroy_overlay(ov) };
        }
        for (_, ov) in overlays.drain() {
            unsafe { destroy_overlay(ov) };
        }
        controller.set_hidden_apps(Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::default_rules;

    #[test]
    fn test_should_stay_hidden_respects_share_mode_and_live() {
        let mut rules = default_rules();
        rules[2].mode = RedactionMode::Hide;
        rules[2].enabled = true;

        let entire_live = OverlayConfig {
            live: true,
            share_mode: ShareMode::EntireScreen,
            panic_blackout: false,
            rules: rules.clone(),
        };
        assert!(should_stay_hidden("discord", &entire_live));

        let safe_screen_cfg = OverlayConfig {
            live: true,
            share_mode: ShareMode::SafeScreen,
            panic_blackout: false,
            rules: rules.clone(),
        };
        assert!(!should_stay_hidden("discord", &safe_screen_cfg));

        let standby_cfg = OverlayConfig {
            live: false,
            share_mode: ShareMode::EntireScreen,
            panic_blackout: false,
            rules,
        };
        assert!(!should_stay_hidden("discord", &standby_cfg));
    }
}
