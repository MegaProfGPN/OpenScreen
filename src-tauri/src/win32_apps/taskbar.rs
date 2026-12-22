use crate::models::{DetectedApp, ProtectionRule, RedactionMode, WindowRect};

#[cfg(windows)]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect, IsWindowVisible};

    static CACHE: OnceLock<Mutex<(Option<Instant>, Option<WindowRect>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((None, None)));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ts) = guard.0 {
            if ts.elapsed() < Duration::from_millis(500) {
                return guard.1;
            }
        }
    }

    let fresh = unsafe {
        FindWindowW(w!("Shell_TrayWnd"), None)
            .ok()
            .filter(|h| !h.is_invalid() && IsWindowVisible(*h).as_bool())
            .and_then(|hwnd| {
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &mut rect).ok()?;
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                (w > 0 && h > 0).then_some(WindowRect {
                    x: rect.left,
                    y: rect.top,
                    width: w,
                    height: h,
                })
            })
    };

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = (Some(Instant::now()), fresh);
    fresh
}

#[cfg(not(windows))]
pub fn get_taskbar_rect() -> Option<WindowRect> {
    None
}

/// Returns the Windows taskbar clock rectangle (`TrayClockWClass` / rightmost `TrayNotifyWnd`
/// on Windows 10 & 11) in physical screen coordinates so Freeze Screen can keep ONLY the system
/// clock updating in real time while the rest of the screen and cursor stay frozen.
/// Cached for 500ms to avoid redundant Win32 shell queries at 120 FPS.
#[cfg(windows)]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::core::w;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, FindWindowW, GetWindowRect, IsWindowVisible,
    };

    static CACHE: OnceLock<Mutex<(Option<Instant>, Option<WindowRect>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((None, None)));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ts) = guard.0 {
            if ts.elapsed() < Duration::from_millis(500) {
                return guard.1;
            }
        }
    }

    let fresh = unsafe {
        (|| {
            let tray = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
            if tray.is_invalid() || !IsWindowVisible(tray).as_bool() {
                return None;
            }
            let mut tray_r = RECT::default();
            GetWindowRect(tray, &mut tray_r).ok()?;
            let tray_w = tray_r.right - tray_r.left;
            let tray_h = tray_r.bottom - tray_r.top;
            if tray_w <= 0 || tray_h <= 0 {
                return None;
            }

            if let Ok(notify) = FindWindowExW(tray, None, w!("TrayNotifyWnd"), None) {
                if !notify.is_invalid() {
                    if let Ok(clock) = FindWindowExW(notify, None, w!("TrayClockWClass"), None) {
                        if !clock.is_invalid() {
                            let mut cr = RECT::default();
                            if GetWindowRect(clock, &mut cr).is_ok() {
                                let cw = cr.right - cr.left;
                                let ch = cr.bottom - cr.top;
                                if cw >= 32 && ch >= 16 {
                                    return Some(WindowRect {
                                        x: cr.left,
                                        y: cr.top,
                                        width: cw,
                                        height: ch,
                                    });
                                }
                            }
                        }
                    }

                    // Windows 11 XAML taskbar fallback: rightmost clock + date + notification bell slice
                    let mut nr = RECT::default();
                    if GetWindowRect(notify, &mut nr).is_ok() {
                        let nw = nr.right - nr.left;
                        let nh = nr.bottom - nr.top;
                        if nw >= 40 && nh >= 16 {
                            let slice_w = nw.min(180);
                            return Some(WindowRect {
                                x: nr.right - slice_w,
                                y: nr.top,
                                width: slice_w,
                                height: nh,
                            });
                        }
                    }
                }
            }

            // Universal fallback: rightmost 180px of horizontal taskbar
            if tray_w > tray_h {
                let slice_w = tray_w.min(180);
                Some(WindowRect {
                    x: tray_r.right - slice_w,
                    y: tray_r.top,
                    width: slice_w,
                    height: tray_h,
                })
            } else {
                let slice_h = tray_h.min(96);
                Some(WindowRect {
                    x: tray_r.left,
                    y: tray_r.bottom - slice_h,
                    width: tray_w,
                    height: slice_h,
                })
            }
        })()
    };

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = (Some(Instant::now()), fresh);
    fresh
}

#[cfg(not(windows))]
pub fn get_taskbar_clock_rect() -> Option<WindowRect> {
    None
}

/// Finds the desktop host window (`Progman` or `WorkerW`) that owns `SHELLDLL_DefView`

#[derive(Debug, Clone)]
pub struct TaskbarAppButton {
    pub name: String,
    pub automation_id: String,
    pub rect: WindowRect,
    /// `true` for actual app icons (eligible for `Hide`), `false` for structural centered-taskbar
    /// buttons (`Start`, `Search`, `Task View`) that travel with the cluster during re-centering.
    pub is_app: bool,
}

/// Normalizes a taskbar label or process/rule keyword by lowercasing and turning punctuation
/// separators (`-`, `_`, `.`, `/`, `:`) into single spaces (e.g. `"Bitter-ai"` -> `"bitter ai"`).
fn normalize_taskbar_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Strips all non-alphanumeric separators so `"bitter-ai"`, `"Bitter AI"`, and `"BitterAI"`
/// all normalize to `"bitterai"`.
fn normalize_taskbar_compact(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn strip_taskbar_running_suffix(name: &str) -> &str {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    for suffix in [" running windows", " running window"] {
        if let Some(before_suffix) = lower.strip_suffix(suffix) {
            if let Some(dash_idx) = before_suffix.rfind(" - ") {
                let count_part = before_suffix[dash_idx + 3..].trim();
                if !count_part.is_empty() && count_part.bytes().all(|b| b.is_ascii_digit()) {
                    return trimmed[..dash_idx].trim();
                }
            }
        }
    }
    trimmed
}

fn is_generic_taskbar_stopword(s: &str) -> bool {
    matches!(
        s,
        "app"
            | "apps"
            | "pid"
            | "win"
            | "run"
            | "running"
            | "window"
            | "windows"
            | "com"
            | "microsoft"
            | "exe"
            | "client"
            | "system"
            | "host"
            | "main"
            | "home"
            | "new"
            | "tab"
            | "file"
            | "files"
            | "edit"
            | "view"
            | "help"
            | "settings"
            | "untitled"
    )
}

fn taskbar_haystack_matches_keyword_strict(
    name_spaces: &str,
    name_compact: &str,
    automation_id: &str,
    keyword: &str,
) -> bool {
    let kw_spaces = normalize_taskbar_spaces(keyword);
    if kw_spaces.chars().count() < 2 {
        return false;
    }
    // 1. Exact normalized taskbar button label (after stripping " - N running window(s)"):
    //    prevents substring leaks like "code" matching "Passcode Vault" or "Code-Private".
    if !name_spaces.is_empty() && name_spaces == kw_spaces {
        return true;
    }
    let kw_compact = normalize_taskbar_compact(keyword);
    if kw_compact.chars().count() >= 4 && !name_compact.is_empty() && name_compact == kw_compact {
        return true;
    }

    // 2. Exact executable basename match inside `Appid: ...\Foo.exe` for Win32 taskbar pins/apps
    //    whose visible label differs from the executable stem.
    let id_trimmed = automation_id.trim();
    let id_body = id_trimmed
        .strip_prefix("Appid:")
        .or_else(|| id_trimmed.strip_prefix("appid:"))
        .unwrap_or(id_trimmed)
        .trim();
    if let Some(exe_name) = id_body.rsplit(['\\', '/']).next() {
        let exe_lower = exe_name.trim().to_lowercase();
        if exe_lower.ends_with(".exe") {
            let exe_stem = stem_from_process(&exe_lower);
            if !exe_stem.is_empty()
                && (exe_stem == kw_spaces || normalize_taskbar_spaces(&exe_stem) == kw_spaces)
            {
                return true;
            }
        }
    }
    false
}

fn taskbar_haystack_matches_keyword(
    name_lower: &str,
    id_lower: &str,
    name_spaces: &str,
    id_spaces: &str,
    name_compact: &str,
    id_compact: &str,
    keyword: &str,
) -> bool {
    let kw = keyword.trim().to_lowercase();
    if kw.chars().count() < 2 {
        return false;
    }
    if name_lower.contains(kw.as_str()) || id_lower.contains(kw.as_str()) {
        return true;
    }
    let kw_spaces = normalize_taskbar_spaces(&kw);
    if kw_spaces.chars().count() >= 3
        && (name_spaces.contains(kw_spaces.as_str()) || id_spaces.contains(kw_spaces.as_str()))
    {
        return true;
    }
    let kw_compact = normalize_taskbar_compact(&kw);
    kw_compact.chars().count() >= 4
        && (name_compact.contains(kw_compact.as_str()) || id_compact.contains(kw_compact.as_str()))
}

/// Returns `true` ONLY when `button` on the Windows taskbar belongs to an app actively protected
/// under **`Hide`** mode. Apps in `Blur` or `Cover` mode keep their taskbar icon visible so only
/// `Hide` removes the app icon from the taskbar. Structural buttons (`Start`, `Search`, `Task View`)
/// and disabled rules never match.
pub fn taskbar_button_matches_rule(button: &TaskbarAppButton, rule: &ProtectionRule) -> bool {
    taskbar_button_matches_rule_with_apps(button, rule, &[])
}

/// Extended taskbar matcher that also incorporates live `detected_apps` window titles for
/// `RuleCategory::App` rules whose executable name differs from their taskbar button label
/// (e.g. `bitter-ai.exe` -> `"Bitter AI"`, `KOS-PostInstall.exe` -> `"KernelOS Toolbox"`).
fn taskbar_aliases_for_stem(stem: &str) -> &'static [&'static str] {
    match stem {
        "code" => &["visual studio code"],
        "devenv" => &["visual studio"],
        "msedge" => &["microsoft edge"],
        "chrome" => &["google chrome"],
        "explorer" => &["file explorer"],
        "firefox" => &["mozilla firefox"],
        "winword" => &["microsoft word"],
        "powerpnt" => &["powerpoint"],
        "excel" => &["excel"],
        "obs64" | "obs32" => &["obs studio"],
        "acrobat" | "acrord32" => &["adobe acrobat"],
        "soffice" => &["libreoffice"],
        "windowsterminal" => &["terminal"],
        "ms-teams" | "teams" => &["microsoft teams"],
        "zoom" | "cpthost" => &["zoom workplace", "zoom"],
        _ => &[],
    }
}

fn stem_from_process(proc_name: &str) -> String {
    let lower = proc_name.trim().to_lowercase();
    let stripped = lower
        .strip_suffix(".root.exe")
        .or_else(|| lower.strip_suffix(".exe"))
        .or_else(|| lower.strip_suffix(".root"))
        .unwrap_or(&lower);
    stripped.trim().to_string()
}

/// Strict taskbar matcher using rule/process/alias keywords only (no heuristic window-title
/// tails). Used in `Allowlist` mode so allowlisted apps like Notepad titled `"notes - Code"`
/// never falsely expose a pinned VS Code taskbar icon.
pub fn taskbar_button_matches_rule_strict(
    button: &TaskbarAppButton,
    rule: &ProtectionRule,
) -> bool {
    taskbar_button_matches_rule_inner(button, rule, &[], false)
}

pub fn taskbar_button_matches_rule_with_apps(
    button: &TaskbarAppButton,
    rule: &ProtectionRule,
    detected_apps: &[DetectedApp],
) -> bool {
    taskbar_button_matches_rule_inner(button, rule, detected_apps, true)
}

fn taskbar_button_matches_rule_inner(
    button: &TaskbarAppButton,
    rule: &ProtectionRule,
    detected_apps: &[DetectedApp],
    allow_title_heuristics: bool,
) -> bool {
    if !button.is_app || !rule.enabled || rule.mode != RedactionMode::Hide {
        return false;
    }

    let clean_name = strip_taskbar_running_suffix(&button.name);
    let name_lower = clean_name.to_lowercase();
    let id_lower = button.automation_id.to_lowercase();
    if name_lower.is_empty() && id_lower.is_empty() {
        return false;
    }
    let name_spaces = normalize_taskbar_spaces(clean_name);
    let id_spaces = normalize_taskbar_spaces(&button.automation_id);
    let name_compact = normalize_taskbar_compact(clean_name);
    let id_compact = normalize_taskbar_compact(&button.automation_id);

    let mut proc_keywords: Vec<String> = Vec::new();
    let mut title_keywords: Vec<String> = Vec::new();
    if let Some(ref p) = rule.match_process {
        let stem = stem_from_process(p);
        if stem.chars().count() >= 2 {
            for alias in taskbar_aliases_for_stem(&stem) {
                proc_keywords.push((*alias).into());
            }
            proc_keywords.push(stem);
        }
    }
    if let Some(ref t) = rule.match_title_contains {
        let kw = t.trim().to_lowercase();
        if kw.chars().count() >= 2 {
            proc_keywords.push(kw);
        }
    }
    let display_kw = rule.name.trim().to_lowercase();
    if display_kw.chars().count() >= 2 {
        proc_keywords.push(display_kw);
    }
    let short_kw = rule.short_name.trim().to_lowercase();
    if short_kw.chars().count() >= 2 {
        proc_keywords.push(short_kw);
    }

    // For App rules, also match against live running/minimized window titles of apps owned by
    // this rule (catches apps whose exe name differs from their taskbar label, e.g.
    // `bitter-ai.exe` -> `"Bitter AI"` or `KOS-PostInstall.exe` -> `"KernelOS Toolbox"`).
    // Title-derived keywords match `button.name` ONLY (never `automation_id` `"Appid: ..."`)
    // and skip generic stopwords so arbitrary titles can never wipe/leak all taskbar icons.
    if allow_title_heuristics && rule.category == crate::models::RuleCategory::App {
        for app in detected_apps {
            if !rule.matches_app_identity(app) {
                continue;
            }
            let title = app.window_title.trim();
            if !crate::models::is_browser_process(&app.process_name) && title.chars().count() >= 3 {
                let title_lower = title.to_lowercase();
                if !is_generic_taskbar_stopword(&title_lower) {
                    title_keywords.push(title_lower);
                }
                // Only extract the single rightmost trailing segment for non-browser apps when it
                // is not a generic stopword and cannot collide with OpenScreen or another distinct
                // app's stem, display name, window title, or known taskbar alias.
                let rightmost_tail = [" - ", " — ", " – ", " | "]
                    .iter()
                    .filter_map(|sep| {
                        title
                            .rfind(sep)
                            .map(|pos| (pos, title[pos + sep.len()..].trim()))
                    })
                    .max_by_key(|(pos, _)| *pos)
                    .map(|(_, tail)| tail);
                if let Some(tail) = rightmost_tail.filter(|t| t.chars().count() >= 3) {
                    let tail_lower = tail.to_lowercase();
                    if !is_generic_taskbar_stopword(&tail_lower) {
                        let matches_haystack = |cand: &str| {
                            let c_lower = cand.to_lowercase();
                            let c_spaces = normalize_taskbar_spaces(&c_lower);
                            let c_compact = normalize_taskbar_compact(&c_lower);
                            taskbar_haystack_matches_keyword(
                                &c_lower,
                                "",
                                &c_spaces,
                                "",
                                &c_compact,
                                "",
                                &tail_lower,
                            )
                        };
                        let collides_with_other = matches_haystack("openscreen")
                            || detected_apps.iter().any(|other| {
                                if other.hwnd == app.hwnd || rule.matches_app_identity(other) {
                                    return false;
                                }
                                let o_stem = stem_from_process(&other.process_name);
                                matches_haystack(&o_stem)
                                    || matches_haystack(other.display_name.trim())
                                    || (!crate::models::is_browser_process(&other.process_name)
                                        && matches_haystack(other.window_title.trim()))
                                    || taskbar_aliases_for_stem(&o_stem)
                                        .iter()
                                        .any(|alias| matches_haystack(alias))
                            });
                        if !collides_with_other {
                            title_keywords.push(tail_lower);
                        }
                    }
                }
            }
            let disp = app.display_name.trim();
            if disp.chars().count() >= 3 && !crate::models::is_browser_process(&app.process_name) {
                let disp_lower = disp.to_lowercase();
                if !is_generic_taskbar_stopword(&disp_lower) {
                    title_keywords.push(disp_lower);
                }
            }
        }
    }

    if !allow_title_heuristics {
        return proc_keywords.iter().any(|kw| {
            taskbar_haystack_matches_keyword_strict(
                &name_spaces,
                &name_compact,
                &button.automation_id,
                kw,
            )
        });
    }

    proc_keywords.iter().any(|kw| {
        taskbar_haystack_matches_keyword(
            &name_lower,
            &id_lower,
            &name_spaces,
            &id_spaces,
            &name_compact,
            &id_compact,
            kw,
        )
    }) || title_keywords.iter().any(|kw| {
        taskbar_haystack_matches_keyword(&name_lower, "", &name_spaces, "", &name_compact, "", kw)
    })
}

/// Returns `true` when `button` on the taskbar belongs to OpenScreen itself
/// (used when `Hide OpenScreen` is ON so OpenScreen leaves no trace on the audience taskbar).
pub fn is_openscreen_taskbar_button(button: &TaskbarAppButton) -> bool {
    if !button.is_app {
        return false;
    }
    let name_lower = button.name.to_lowercase();
    let id_lower = button.automation_id.to_lowercase();
    name_lower.contains("openscreen") || id_lower.contains("openscreen")
}

/// Queries the Windows 10/11 taskbar (`Shell_TrayWnd`) via UI Automation (`IUIAutomation`) to
/// obtain the exact physical screen bounding rectangle of each running/pinned app icon button.
/// Used to erase ONLY the taskbar button(s) of apps set to `Hide` on the audience Safe Screen,
/// leaving all other taskbar buttons, Start, Search, Tray, and Clock untouched.
#[cfg(windows)]
pub fn enumerate_taskbar_app_buttons() -> Vec<TaskbarAppButton> {
    use windows::core::{w, VARIANT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_ControlTypePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let Some(tb_rect) = get_taskbar_rect() else {
        return Vec::new();
    };

    unsafe {
        let _com_guard = ComGuard(CoInitializeEx(None, COINIT_MULTITHREADED).is_ok());

        let Ok(uia) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return Vec::new();
        };
        let Ok(tray_hwnd) = FindWindowW(w!("Shell_TrayWnd"), None) else {
            return Vec::new();
        };
        if tray_hwnd.is_invalid() {
            return Vec::new();
        }
        let Ok(tray_elem) = uia.ElementFromHandle(tray_hwnd) else {
            return Vec::new();
        };
        let Ok(cond) = uia.CreatePropertyCondition(
            UIA_ControlTypePropertyId,
            &VARIANT::from(UIA_ButtonControlTypeId.0),
        ) else {
            return Vec::new();
        };
        let Ok(elements) = tray_elem.FindAll(TreeScope_Descendants, &cond) else {
            return Vec::new();
        };
        let count = elements.Length().unwrap_or(0);
        let mut buttons = Vec::new();

        for i in 0..count {
            let Ok(elem) = elements.GetElement(i) else {
                continue;
            };
            let Ok(rc) = elem.CurrentBoundingRectangle() else {
                continue;
            };
            let w = rc.right - rc.left;
            let h = rc.bottom - rc.top;
            if w <= 12 || h <= 12 || w > 340 {
                continue;
            }
            // Must sit inside the taskbar strip
            let cx = rc.left + w / 2;
            let cy = rc.top + h / 2;
            if cx < tb_rect.x
                || cx > tb_rect.x + tb_rect.width
                || cy < tb_rect.y
                || cy > tb_rect.y + tb_rect.height
            {
                continue;
            }

            let name = elem
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let auto_id = elem
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let class_name = elem
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();

            let auto_lower = auto_id.to_ascii_lowercase();
            let name_lower = name.trim().to_ascii_lowercase();

            let is_win11_app_btn =
                auto_lower.starts_with("appid:") || class_name.contains("TaskListButton");

            // Skip far-left Widgets and far-right system tray / clock controls (only for non-app
            // shell controls so real apps like Microsoft Weather or Notification Center remain hideable).
            if name_lower.is_empty()
                || (!is_win11_app_btn
                    && (name_lower.contains("widgets")
                        || name_lower.contains("weather")
                        || name_lower.contains("show hidden icons")
                        || name_lower.contains("notification")
                        || name_lower.contains("show desktop")
                        || name_lower.contains("system clock")
                        || name_lower.contains("input indicator")
                        || auto_lower.contains("widgets")
                        || auto_lower.contains("systemtray")))
            {
                continue;
            }

            // Check `is_win11_app_btn` FIRST so real apps whose AUMID contains `"copilot"`,
            // `"start"`, or `"search"` (e.g. `Microsoft.Copilot`, `Research*`, `Start11`)
            // are NEVER misclassified as shell chrome and remain hideable!
            let is_structural_cluster_btn = !is_win11_app_btn
                && (matches!(
                    name_lower.as_str(),
                    "start" | "search" | "type here to search" | "task view" | "copilot"
                ) || matches!(
                    auto_lower.as_str(),
                    "startbutton"
                        | "searchbutton"
                        | "searchboxbutton"
                        | "taskviewbutton"
                        | "copilotbutton"
                ));

            let is_app = !is_structural_cluster_btn
                && (is_win11_app_btn
                    || (!name_lower.is_empty() && !auto_lower.ends_with("button")));

            buttons.push(TaskbarAppButton {
                name,
                automation_id: auto_id,
                rect: WindowRect {
                    x: rc.left,
                    y: rc.top,
                    width: w,
                    height: h,
                },
                is_app,
            });
        }

        deduplicate_taskbar_buttons(buttons)
    }
}

/// Deduplicates nested/overlapping UIA taskbar child buttons in 2D (both X and Y) so vertical
/// and multi-row horizontal taskbars never collapse distinct buttons into duplicates.
pub(crate) fn deduplicate_taskbar_buttons(
    mut buttons: Vec<TaskbarAppButton>,
) -> Vec<TaskbarAppButton> {
    // Sort by explicit `Appid:` priority, then largest area first, so inner UIA child badges
    // never overwrite the outer real `TaskListButton` even if positioned 1-2px higher.
    buttons.sort_by_key(|b| {
        let has_appid = b.automation_id.to_ascii_lowercase().starts_with("appid:");
        (
            !has_appid,
            !b.is_app,
            -(b.rect.width.saturating_mul(b.rect.height)),
            b.rect.y,
            b.rect.x,
        )
    });
    let mut deduped: Vec<TaskbarAppButton> = Vec::with_capacity(buttons.len());
    for btn in buttons {
        let mut merged = false;
        for prev in &mut deduped {
            let overlap_x = (prev.rect.x + prev.rect.width).min(btn.rect.x + btn.rect.width)
                - prev.rect.x.max(btn.rect.x);
            let overlap_y = (prev.rect.y + prev.rect.height).min(btn.rect.y + btn.rect.height)
                - prev.rect.y.max(btn.rect.y);
            let min_w = prev.rect.width.min(btn.rect.width).max(1);
            let min_h = prev.rect.height.min(btn.rect.height).max(1);
            if overlap_x > 0 && overlap_y > 0 && overlap_x * 2 > min_w && overlap_y * 2 > min_h {
                let prev_has_appid = prev
                    .automation_id
                    .to_ascii_lowercase()
                    .starts_with("appid:");
                let btn_has_appid = btn.automation_id.to_ascii_lowercase().starts_with("appid:");
                if (btn_has_appid && !prev_has_appid) || (btn.is_app && !prev.is_app) {
                    *prev = btn.clone();
                }
                merged = true;
                break;
            }
        }
        if !merged {
            deduped.push(btn);
        }
    }
    deduped.sort_by_key(|b| (b.rect.y, b.rect.x));
    deduped
}

#[cfg(not(windows))]
pub fn enumerate_taskbar_app_buttons() -> Vec<TaskbarAppButton> {
    Vec::new()
}
