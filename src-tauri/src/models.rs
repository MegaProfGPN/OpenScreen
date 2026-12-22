use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RedactionMode {
    Blur,
    Cover,
    Hide,
}

/// Controls whether selected app rules are hidden (`Blacklist` / "Hide selected") or whether
/// ONLY selected apps remain visible while everything else is auto-hidden (`Allowlist` / "Show only").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtectionStrategy {
    #[default]
    Blacklist,
    Allowlist,
}

/// Visual style rendered over windows in `Cover` mode (`Solid` pure black by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverStyle {
    #[default]
    Solid,
    Paused,
    Frosted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleCategory {
    App,
    Tab,
    System,
    Ocr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl WindowRect {
    pub fn is_valid(&self) -> bool {
        self.width > 0 && self.height > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedApp {
    pub hwnd: isize,
    pub pid: u32,
    pub process_name: String,
    pub display_name: String,
    pub window_title: String,
    pub rect: WindowRect,
    pub is_minimized: bool,
    pub icon_key: String,
    /// `true` when the window uses `WS_EX_LAYERED` + `LWA_ALPHA` with partial opacity, a color key, or unknown attributes.
    /// Semi-transparent unprotected windows must NOT be treated as opaque occluders
    /// (otherwise they would punch unredacted holes through protected windows beneath them).
    #[serde(default)]
    pub is_semi_transparent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionRule {
    pub id: String,
    pub name: String,
    pub short_name: String,
    pub source_label: String,
    pub match_process: Option<String>,
    pub match_title_contains: Option<String>,
    /// When `true`, matches if EITHER `match_process` OR `match_title_contains` matches
    /// (essential for apps that run as native `.exe`, Microsoft Store UWP `ApplicationFrameHost.exe`,
    /// or web tabs like WhatsApp Web / Discord Web).
    #[serde(default)]
    pub match_any: bool,
    pub category: RuleCategory,
    pub icon_key: String,
    pub enabled: bool,
    /// Separate explicit opt-in for `Show only` (`Allowlist`) mode so switching from `Hide`
    /// (`Blacklist`) never exposes apps that were previously hidden or auto-registered.
    #[serde(default)]
    pub allowlisted: bool,
    pub mode: RedactionMode,
    pub pinned: bool,
}

fn fnv1a_32(input: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in input.as_bytes() {
        hash ^= *b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

pub(crate) fn slugify_id(input: &str) -> String {
    let input_trimmed = input.trim();
    let lower = input_trimmed.to_lowercase();
    let mut slug = String::with_capacity(lower.len());
    let mut prev_dash = false;
    let mut had_non_ascii = false;
    for c in lower.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
            prev_dash = false;
        } else {
            if !c.is_ascii() {
                had_non_ascii = true;
            }
            if !prev_dash && !slug.is_empty() {
                slug.push('-');
                prev_dash = true;
            }
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        format!("u-{:08x}", fnv1a_32(&lower))
    } else if had_non_ascii {
        format!("{trimmed}-{:08x}", fnv1a_32(&lower))
    } else {
        trimmed.to_string()
    }
}

/// Preserve simple legacy IDs. Encode every byte of lossy names instead of
/// collapsing punctuation. '~' is outside the legacy slug alphabet.
pub(crate) fn app_rule_id(stem: &str) -> String {
    let key = stem.trim().to_lowercase();
    if !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return format!("app-{key}");
    }
    let mut id = String::from("app-~");
    use std::fmt::Write;
    for byte in key.bytes() {
        let _ = write!(id, "{byte:02x}");
    }
    id
}

pub(crate) fn normalized_title(value: &str) -> String {
    value
        .replace('\u{200b}', "")
        .replace('\u{feff}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(crate) fn unresolved_host(app: &DetectedApp) -> bool {
    let process = app.process_name.trim();
    process.is_empty()
        || process.eq_ignore_ascii_case("unknown.exe")
        || (process.eq_ignore_ascii_case("applicationframehost.exe")
            && app
                .display_name
                .eq_ignore_ascii_case("applicationframehost"))
}

pub(crate) fn process_matches_keyword(proc_lower: &str, kw_lower: &str) -> bool {
    fn strip_suffixes(s: &str) -> &str {
        let t = s.trim();
        let no_exe = t.strip_suffix(".exe").unwrap_or(t);
        no_exe.strip_suffix(".root").unwrap_or(no_exe)
    }
    let stem = strip_suffixes(proc_lower);
    let kw = strip_suffixes(kw_lower);
    if stem.is_empty() || kw.is_empty() {
        return false;
    }
    if kw == "zoom" {
        return stem == "zoom"
            || stem == "cpthost"
            || stem.starts_with("zoom.")
            || stem.starts_with("zoom_")
            || stem.starts_with("zoom-");
    }
    stem == kw
        || stem.starts_with(&format!("{kw}."))
        || stem.starts_with(&format!("{kw}_"))
        || stem.starts_with(&format!("{kw}-"))
        || stem.starts_with(&format!("{kw} "))
}

pub fn is_browser_process(process_name: &str) -> bool {
    let lower = process_name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    matches!(
        stem,
        "chrome"
            | "msedge"
            | "brave"
            | "firefox"
            | "opera"
            | "vivaldi"
            | "arc"
            | "zen"
            | "waterfox"
            | "librewolf"
            | "floorp"
            | "chromium"
            | "thorium"
            | "yandex"
            | "whale"
            | "iexplore"
    )
}

fn exact_process_target(process_lower: &str, target: Option<&str>) -> bool {
    let stem = process_lower.strip_suffix(".exe").unwrap_or(process_lower);
    let stem = stem.strip_suffix(".root").unwrap_or(stem);
    let identity = if stem == "cpthost" { "zoom" } else { stem };
    target == Some(identity)
}

impl ProtectionRule {
    /// Normalizes multi-process / Microsoft Store `.root` executables (e.g. `WhatsApp.Root.exe`)
    /// so a single rule matches `.Root.exe`, `.exe`, `ApplicationFrameHost.exe` UWP frames, and web tabs.
    pub fn normalize(&mut self) {
        let mut was_root_proc = false;
        let mut was_zoom_helper = false;
        if let Some(proc_kw) = self.match_process.take() {
            let lower = proc_kw.trim().to_lowercase();
            let stripped_exe = lower.strip_suffix(".exe").unwrap_or(&lower);
            let stripped = if let Some(base) = stripped_exe.strip_suffix(".root") {
                was_root_proc = true;
                base
            } else if stripped_exe == "cpthost" {
                was_zoom_helper = true;
                "zoom"
            } else {
                stripped_exe
            };
            let cleaned = stripped.trim();
            if !cleaned.is_empty() {
                self.match_process = Some(cleaned.to_string());
            }
        }

        if let Some(title_kw) = self.match_title_contains.take() {
            let cleaned = normalized_title(&title_kw);
            if !cleaned.is_empty() {
                self.match_title_contains = Some(cleaned);
            }
        }

        if was_zoom_helper && self.id == "app-cpthost" {
            self.id = "app-zoom".into();
            self.name = "Zoom".into();
            self.short_name = "Zoom".into();
            self.icon_key = "zoom".into();
        }

        let is_uwp_or_unscoped = self.match_process.is_none()
            || self.match_process.as_deref() == Some("applicationframehost");
        let icon_lower = self.icon_key.to_ascii_lowercase();
        let is_store_multi = self.category == RuleCategory::App
            && (was_root_proc
                || was_zoom_helper
                || matches!(
                    self.match_process.as_deref(),
                    Some("whatsapp" | "discord" | "telegram" | "zoom")
                )
                || (is_uwp_or_unscoped
                    && (matches!(
                        icon_lower.as_str(),
                        "whatsapp" | "discord" | "telegram" | "zoom"
                    ) || matches!(
                        self.match_title_contains.as_deref(),
                        Some("whatsapp" | "discord" | "telegram" | "zoom")
                    ))));

        if is_store_multi {
            let icon_kw = matches!(
                icon_lower.as_str(),
                "whatsapp" | "discord" | "telegram" | "zoom"
            )
            .then(|| icon_lower.clone());
            let title_kw = self
                .match_title_contains
                .as_deref()
                .filter(|t| matches!(*t, "whatsapp" | "discord" | "telegram" | "zoom"))
                .map(str::to_string);
            if is_uwp_or_unscoped {
                if let Some(proc_kw) = icon_kw.clone().or(title_kw) {
                    self.match_process = Some(proc_kw);
                }
            }
            if self.match_title_contains.is_none() {
                let proc_kw = self
                    .match_process
                    .clone()
                    .filter(|s| !s.is_empty() && s != "applicationframehost");
                let kw = proc_kw
                    .or(icon_kw)
                    .unwrap_or_else(|| self.name.trim().to_lowercase());
                if !kw.is_empty() {
                    self.match_title_contains = Some(kw);
                }
            }
            self.match_any = true;
            if let Some(stripped) = self.id.strip_suffix("-root") {
                self.id = stripped.to_string();
            }
        } else if self.category == RuleCategory::App
            && self.match_process.as_deref() == Some("applicationframehost")
            && self.match_any
        {
            // Repair legacy generic UWP rules that previously set match_any=true
            self.match_any = false;
        }
        // Migrate generated process IDs without rewriting user-supplied IDs.
        if self.category == RuleCategory::App {
            if let Some(proc) = &self.match_process {
                if self.id == format!("app-{}", slugify_id(proc)) {
                    self.id = app_rule_id(proc);
                }
            }
        }
    }

    pub(crate) fn same_target(&self, other: &Self) -> bool {
        self.category == other.category
            && self.match_process == other.match_process
            && self.match_title_contains == other.match_title_contains
    }

    pub(crate) fn ensure_unique_id(&mut self, rules: &[Self]) {
        if rules.iter().any(|r| r.id == self.id) {
            let base = self.id.clone();
            for suffix in 2u64.. {
                self.id = format!("{base}~{suffix}");
                if !rules.iter().any(|r| r.id == self.id) {
                    break;
                }
            }
        }
    }

    pub(crate) fn initialize_inactive_mode(&mut self, strategy: ProtectionStrategy) {
        if self.category != RuleCategory::App {
            return;
        }
        match strategy {
            ProtectionStrategy::Blacklist => self.allowlisted = false,
            ProtectionStrategy::Allowlist => {
                self.enabled = true;
                self.mode = RedactionMode::Hide;
            }
        }
    }

    /// Checks whether this rule identifies `app` regardless of `enabled` or `is_minimized`
    /// (used to detect whether an app already has an explicit enabled or opted-out rule).
    pub fn matches_app_identity(&self, app: &DetectedApp) -> bool {
        if self.category == RuleCategory::Ocr || self.category == RuleCategory::System {
            return false;
        }
        let proc_lower = app.process_name.trim().to_lowercase();
        if unresolved_host(app) {
            return false;
        }

        let proc_match = self
            .match_process
            .as_ref()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .map(|p| process_matches_keyword(&proc_lower, &p.to_lowercase()));

        // Per-tab browser rules without an explicit process must only match browser processes,
        // never non-browser desktop apps (even if `match_process` was whitespace-only).
        if self.category == RuleCategory::Tab
            && proc_match.is_none()
            && !is_browser_process(&proc_lower)
        {
            return false;
        }

        let title_match = self
            .match_title_contains
            .as_ref()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .map(|t| normalized_title(&app.window_title).contains(&normalized_title(t)));

        match (proc_match, title_match) {
            (Some(p), Some(t)) => {
                if self.match_any {
                    // For `match_any` App rules (WhatsApp, Discord, Telegram, Zoom, UWP), only
                    // allow the window-title fallback on browser tabs or UWP ApplicationFrameHost
                    // so unrelated desktop apps (e.g., VS Code editing `discord-bot.ts`) never match.
                    let allow_title_fallback = self.category != RuleCategory::App
                        || proc_lower == "applicationframehost.exe"
                        || is_browser_process(&proc_lower);
                    p || (allow_title_fallback && t)
                } else {
                    p && t
                }
            }
            (Some(p), None) => p,
            (None, Some(t)) => {
                // Enforce the same browser/UWP title-fallback guard for unscoped `App` rules
                // so unrelated desktop apps editing files named e.g. `telegram-bot.ts` never match.
                let allow_title_fallback = self.category != RuleCategory::App
                    || proc_lower == "applicationframehost.exe"
                    || is_browser_process(&proc_lower);
                allow_title_fallback && t
            }
            (None, None) => false,
        }
    }

    /// Builds a normalized enabled protection rule for a newly detected desktop application.
    pub fn from_detected_app(app: &DetectedApp, mode: RedactionMode) -> Self {
        let proc_lower = app.process_name.trim().to_lowercase();
        let is_uwp_host = proc_lower == "applicationframehost.exe";
        let stem = proc_lower
            .strip_suffix(".root.exe")
            .or_else(|| proc_lower.strip_suffix(".exe"))
            .unwrap_or(&proc_lower);
        let (rule_name, rule_icon) = if is_uwp_host {
            (app.display_name.clone(), app.icon_key.clone())
        } else {
            crate::win32_apps::classify_process(&app.process_name, "")
        };
        let slug_base = if is_uwp_host {
            rule_name.trim().to_lowercase()
        } else {
            stem.to_string()
        };
        let id = if is_uwp_host
            && !matches!(
                rule_icon.as_str(),
                "telegram" | "whatsapp" | "discord" | "zoom"
            ) {
            format!("uwp-{}", app_rule_id(&slug_base))
        } else {
            app_rule_id(&slug_base)
        };
        let display_kw = rule_name.trim().to_lowercase();

        // Generic UWP apps (e.g. Settings, Calculator, Photos) MUST use `match_any: false`
        // scoped strictly to `ApplicationFrameHost.exe` so they never match browser tabs like
        // `"AWS Account Settings - Google Chrome"`. Only explicit multi-surface apps
        // (whatsapp, discord, telegram, zoom) are promoted to `match_any: true` by `normalize()`.
        let mut rule = Self {
            id,
            name: rule_name.clone(),
            short_name: rule_name,
            source_label: app.process_name.clone(),
            match_process: if is_uwp_host {
                Some("applicationframehost".to_string())
            } else {
                (!stem.is_empty()).then_some(stem.to_string())
            },
            match_title_contains: if is_uwp_host && !display_kw.is_empty() {
                Some(display_kw)
            } else {
                None
            },
            match_any: false,
            category: RuleCategory::App,
            icon_key: rule_icon,
            enabled: true,
            allowlisted: false,
            mode,
            pinned: false,
        };
        rule.normalize();
        rule
    }

    /// Checks whether this protection rule applies to a detected desktop window in `Blacklist` mode.
    pub fn matches_app(&self, app: &DetectedApp) -> bool {
        if !self.enabled || self.category == RuleCategory::Ocr {
            return false;
        }
        if app.is_minimized || !app.rect.is_valid() {
            return false;
        }
        self.matches_app_identity(app)
    }

    /// Checks whether this protection rule explicitly allows `app` to be shown in `Allowlist` (`Show only`) mode.
    pub fn matches_allowlisted_app(&self, app: &DetectedApp) -> bool {
        if !self.allowlisted || self.category != RuleCategory::App {
            return false;
        }
        if app.is_minimized || !app.rect.is_valid() {
            return false;
        }
        // Broad process prefixes may trigger redaction, never grant visibility.
        let proc = app.process_name.trim().to_lowercase();
        if proc == "applicationframehost.exe" {
            if unresolved_host(app)
                || self.match_title_contains.as_deref()
                    != Some(normalized_title(&app.display_name).as_str())
            {
                return false;
            }
        } else if !exact_process_target(&proc, self.match_process.as_deref()) {
            return false;
        }
        self.matches_app_identity(app)
    }
}

/// Automatically registers & enables (`enabled = true`) a `Hide` rule for any newly opened
/// desktop application that does not yet have an explicit rule (enabled or manually toggled OFF).
/// Runs ONLY in `Blacklist` mode so `Show only` (Allowlist) never accidentally exposes new apps!
pub fn auto_register_new_apps(
    rules: &mut Vec<ProtectionRule>,
    detected: &[DetectedApp],
    strategy: ProtectionStrategy,
) -> bool {
    if strategy != ProtectionStrategy::Blacklist {
        return false;
    }

    let mut changed = false;
    for app in detected {
        if crate::win32_apps::is_windows_notification_toast(app) {
            continue;
        }
        if unresolved_host(app) {
            continue;
        }
        let proc_lower = app.process_name.trim().to_lowercase();
        let is_uwp_host = proc_lower == "applicationframehost.exe";
        let already_known = rules.iter().any(|r| {
            if r.category != RuleCategory::App {
                return false;
            }
            if is_uwp_host {
                r.matches_app_identity(app)
            } else if !r.enabled {
                // An opt-out must not suppress registration of another executable.
                exact_process_target(&proc_lower, r.match_process.as_deref())
                    && r.matches_app_identity(app)
            } else {
                r.match_process
                    .as_deref()
                    .map(str::trim)
                    .filter(|kw| !kw.is_empty())
                    .is_some_and(|kw| process_matches_keyword(&proc_lower, &kw.to_lowercase()))
            }
        });
        if !already_known {
            let mut candidate = ProtectionRule::from_detected_app(app, RedactionMode::Hide);
            // Guard against UWP windows whose display_name does not appear in window_title
            // (which would otherwise fail to match and re-append duplicates at 60 FPS).
            if candidate.matches_app_identity(app) {
                candidate.ensure_unique_id(rules);
                rules.push(candidate);
                changed = true;
            }
        }
    }
    changed
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSnapshot {
    pub live: bool,
    pub panic_blackout: bool,
    #[serde(default)]
    pub panic_shortcut_registered: bool,
    #[serde(default)]
    pub bypass_shortcut_registered: bool,
    pub freeze_enabled: bool,
    pub screen_frozen: bool,
    pub freeze_shortcut: String,
    pub capture_bypass_enabled: bool,
    pub always_on_top: bool,
    pub strategy: ProtectionStrategy,
    pub cover_style: CoverStyle,
    pub hide_notifications: bool,
    pub safe_screen_open: bool,
    pub safe_screen_minimized: bool,
    pub safe_screen_renderer: String,
    pub fps: f32,
    pub latency_ms: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persist_error: Option<String>,
    pub rules: Vec<ProtectionRule>,
    pub detected_apps: Vec<DetectedApp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFrame {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub masked_regions: usize,
    pub latency_ms: f32,
}

/// No hardcoded app presets: OpenScreen automatically lists every open desktop app live,
/// and saves user-toggled protection rules into `settings.json`.
pub fn default_rules() -> Vec<ProtectionRule> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_app(process: &str, title: &str, minimized: bool) -> DetectedApp {
        DetectedApp {
            hwnd: 101,
            pid: 4200,
            process_name: process.into(),
            display_name: "Sample".into(),
            window_title: title.into(),
            rect: WindowRect {
                x: 100,
                y: 80,
                width: 800,
                height: 600,
            },
            is_minimized: minimized,
            icon_key: "appWindow".into(),
            is_semi_transparent: false,
        }
    }

    #[test]
    fn test_matches_app_process_and_title() {
        let wa_rule = ProtectionRule {
            id: "app-whatsapp".into(),
            name: "WhatsApp".into(),
            short_name: "WhatsApp".into(),
            source_label: "App".into(),
            match_process: Some("whatsapp".into()),
            match_title_contains: Some("whatsapp".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "whatsapp".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Blur,
            pinned: false,
        };
        let yt_rule = ProtectionRule {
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
            allowlisted: false,
            mode: RedactionMode::Cover,
            pinned: false,
        };
        let dc_rule = ProtectionRule {
            id: "app-discord".into(),
            name: "Discord".into(),
            short_name: "Discord".into(),
            source_label: "App".into(),
            match_process: Some("discord".into()),
            match_title_contains: Some("discord".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "discord".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };

        let wa_app = sample_app("WhatsApp.exe", "WhatsApp", false);
        let wa_uwp = sample_app("ApplicationFrameHost.exe", "WhatsApp", false);
        let wa_web = sample_app("chrome.exe", "(2) WhatsApp - Google Chrome", false);
        let yt_app = sample_app(
            "chrome.exe",
            "Lofi Hip Hop - YouTube - Google Chrome",
            false,
        );
        let dc_web = sample_app("msedge.exe", "#general | Discord - Microsoft Edge", false);
        let minimized_wa = sample_app("WhatsApp.exe", "WhatsApp", true);

        assert!(wa_rule.matches_app(&wa_app));
        assert!(wa_rule.matches_app(&wa_uwp));
        assert!(wa_rule.matches_app(&wa_web));
        assert!(!wa_rule.matches_app(&minimized_wa));
        assert!(yt_rule.matches_app(&yt_app));
        assert!(dc_rule.matches_app(&dc_web));
        assert!(!yt_rule.matches_app(&wa_app));
    }

    #[test]
    fn test_redaction_mode_serde_roundtrip() {
        let json = serde_json::to_string(&RedactionMode::Hide).unwrap();
        assert_eq!(json, "\"hide\"");
        let parsed: RedactionMode = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, RedactionMode::Hide);
    }

    #[test]
    fn test_normalize_whatsapp_root_matches_all_whatsapp_variants() {
        let mut rule = ProtectionRule {
            id: "app-whatsapp-root".into(),
            name: "WhatsApp".into(),
            short_name: "WhatsApp".into(),
            source_label: "WhatsApp.Root.exe".into(),
            match_process: Some("whatsapp.root".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "whatsapp".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        rule.normalize();

        assert_eq!(rule.match_process.as_deref(), Some("whatsapp"));
        assert_eq!(rule.match_title_contains.as_deref(), Some("whatsapp"));
        assert!(rule.match_any);

        assert!(rule.matches_app(&sample_app("WhatsApp.Root.exe", "WhatsApp", false)));
        assert!(rule.matches_app(&sample_app("WhatsApp.exe", "WhatsApp", false)));
        assert!(rule.matches_app(&sample_app("ApplicationFrameHost.exe", "WhatsApp", false)));
        assert!(rule.matches_app(&sample_app(
            "chrome.exe",
            "(3) WhatsApp - Google Chrome",
            false
        )));
        assert!(!rule.matches_app(&sample_app("Discord.exe", "Discord", false)));
    }

    #[test]
    fn test_normalize_zoom_matches_zoom_cpthost_and_web_tabs() {
        let mut rule = ProtectionRule::from_detected_app(
            &sample_app("CptHost.exe", "Zoom Meeting", false),
            RedactionMode::Hide,
        );
        rule.normalize();

        assert_eq!(rule.id, "app-zoom");
        assert_eq!(rule.match_process.as_deref(), Some("zoom"));
        assert_eq!(rule.match_title_contains.as_deref(), Some("zoom"));
        assert!(rule.match_any);

        assert!(rule.matches_app(&sample_app("Zoom.exe", "Zoom Workplace", false)));
        assert!(rule.matches_app(&sample_app("Zoom.exe", "", false)));
        assert!(rule.matches_app(&sample_app("CptHost.exe", "", false)));
        assert!(rule.matches_app(&sample_app(
            "chrome.exe",
            "Zoom Meeting - Google Chrome",
            false
        )));
        assert!(!rule.matches_app(&sample_app("Discord.exe", "Discord", false)));
    }

    #[test]
    fn test_auto_register_new_apps_enables_new_app_and_respects_manual_opt_out() {
        let mut rules: Vec<ProtectionRule> = Vec::new();
        let telegram = sample_app("Telegram.exe", "Telegram", false);
        let toast = DetectedApp {
            process_name: "ShellExperienceHost.exe".into(),
            display_name: "ShellExperienceHost".into(),
            window_title: "New notification".into(),
            rect: WindowRect {
                x: 1500,
                y: 900,
                width: 380,
                height: 140,
            },
            ..sample_app("ShellExperienceHost.exe", "New notification", false)
        };

        // New multitasking app auto-enables immediately; Windows toast is ignored
        assert!(auto_register_new_apps(
            &mut rules,
            &[telegram.clone(), toast],
            ProtectionStrategy::Blacklist
        ));
        assert_eq!(rules.len(), 1);
        assert!(rules[0].enabled);
        assert_eq!(rules[0].mode, RedactionMode::Hide);

        // Next frame: already known -> no change / no duplicate
        assert!(!auto_register_new_apps(
            &mut rules,
            std::slice::from_ref(&telegram),
            ProtectionStrategy::Blacklist
        ));
        assert_eq!(rules.len(), 1);

        // User manually toggles Telegram OFF -> must stay OFF on subsequent frames!
        rules[0].enabled = false;
        assert!(!auto_register_new_apps(
            &mut rules,
            std::slice::from_ref(&telegram),
            ProtectionStrategy::Blacklist
        ));
        assert!(!rules[0].enabled);

        // In Allowlist ("Show only") mode, newly opened apps must NOT auto-enable!
        let spotify = sample_app("Spotify.exe", "Spotify", false);
        assert!(!auto_register_new_apps(
            &mut rules,
            &[spotify],
            ProtectionStrategy::Allowlist
        ));
        assert_eq!(rules.len(), 1);
    }

    #[test]
    fn test_matches_app_identity_avoids_short_substring_false_positives() {
        let code_rule = ProtectionRule {
            id: "app-code".into(),
            name: "VS Code".into(),
            short_name: "VS Code".into(),
            source_label: "Code.exe".into(),
            match_process: Some("code".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "code".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        let ai_rule = ProtectionRule {
            id: "app-ai".into(),
            name: "AI".into(),
            short_name: "AI".into(),
            source_label: "ai.exe".into(),
            match_process: Some("ai".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "appWindow".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };

        assert!(code_rule.matches_app(&sample_app("Code.exe", "main.rs", false)));
        assert!(!code_rule.matches_app(&sample_app("codec.exe", "Video Codec", false)));
        assert!(!ai_rule.matches_app(&sample_app("paint.exe", "Untitled - Paint", false)));
        assert!(!ai_rule.matches_app(&sample_app("mail.exe", "Inbox", false)));
        assert!(ai_rule.matches_app(&sample_app("ai.exe", "AI", false)));
    }

    #[test]
    fn test_from_detected_app_non_ascii_uwp_ids_do_not_collide() {
        let mut jp = sample_app("ApplicationFrameHost.exe", "メモ帳", false);
        jp.display_name = "メモ帳".into();
        let mut kr = sample_app("ApplicationFrameHost.exe", "메모장", false);
        kr.display_name = "메모장".into();

        let r_jp = ProtectionRule::from_detected_app(&jp, RedactionMode::Hide);
        let r_kr = ProtectionRule::from_detected_app(&kr, RedactionMode::Hide);
        assert_ne!(r_jp.id, "app-");
        assert_ne!(r_kr.id, "app-");
        assert_ne!(r_jp.id, r_kr.id);
    }

    #[test]
    fn test_process_matches_keyword_strips_bare_root_and_browser_normalize_does_not_contaminate() {
        assert!(process_matches_keyword(
            "whatsapp.root.exe",
            "whatsapp.root"
        ));
        assert!(process_matches_keyword("whatsapp.exe", "whatsapp.root"));

        let mut chrome_rule = ProtectionRule {
            id: "app-chrome".into(),
            name: "Chrome".into(),
            short_name: "Chrome".into(),
            source_label: "chrome.exe".into(),
            match_process: Some("chrome".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "whatsapp".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        chrome_rule.normalize();
        assert!(!chrome_rule.match_any);
        assert!(chrome_rule.match_title_contains.is_none());

        // Non-browser app (e.g. VS Code editing whatsapp-bot.ts) must NOT cross-contaminate
        let mut vscode_app = sample_app("Code.exe", "whatsapp-bot.ts - Visual Studio Code", false);
        vscode_app.display_name = "WhatsApp".into();
        vscode_app.icon_key = "whatsapp".into();
        let vscode_rule = ProtectionRule::from_detected_app(&vscode_app, RedactionMode::Hide);
        assert_eq!(vscode_rule.id, "app-code");
        assert_eq!(vscode_rule.name, "VS Code");
        assert_eq!(vscode_rule.icon_key, "code");
        assert!(!vscode_rule.match_any);
        assert!(vscode_rule.match_title_contains.is_none());
    }

    #[test]
    fn test_tab_rule_only_matches_browser_processes() {
        let tab_rule = ProtectionRule {
            id: "tab-release-notes-deadbeef".into(),
            name: "Release Notes".into(),
            short_name: "Release Notes".into(),
            source_label: "Browser tab".into(),
            match_process: None,
            match_title_contains: Some("release notes".into()),
            match_any: false,
            category: RuleCategory::Tab,
            icon_key: "chrome".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Blur,
            pinned: false,
        };

        let chrome_tab = sample_app("chrome.exe", "Release Notes - Google Chrome", false);
        let edge_tab = sample_app("msedge.exe", "Release Notes - Microsoft Edge", false);
        let vscode_doc = sample_app("Code.exe", "Release Notes.md - Visual Studio Code", false);
        let notepad_doc = sample_app("notepad.exe", "Release Notes - Notepad", false);

        assert!(tab_rule.matches_app(&chrome_tab));
        assert!(tab_rule.matches_app(&edge_tab));
        assert!(!tab_rule.matches_app(&vscode_doc));
        assert!(!tab_rule.matches_app(&notepad_doc));
    }

    #[test]
    fn test_allowlisted_flag_is_isolated_from_blacklist_enabled() {
        let discord = sample_app("Discord.exe", "Discord", false);
        let auto_rule = ProtectionRule::from_detected_app(&discord, RedactionMode::Hide);
        assert!(auto_rule.enabled);
        assert!(!auto_rule.allowlisted);
        assert!(auto_rule.matches_app(&discord));
        assert!(!auto_rule.matches_allowlisted_app(&discord));
    }

    #[test]
    fn test_unicode_case_folding_matches_non_ascii_tabs_and_uwp() {
        let mut tab = ProtectionRule {
            id: "tab-cafe".into(),
            name: "CAFÉ".into(),
            short_name: "CAFÉ".into(),
            source_label: "Browser tab".into(),
            match_process: None,
            match_title_contains: Some("café".into()),
            match_any: false,
            category: RuleCategory::Tab,
            icon_key: "chrome".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Blur,
            pinned: false,
        };
        tab.normalize();
        assert!(tab.matches_app(&sample_app(
            "chrome.exe",
            "CAFÉ Menu - Google Chrome",
            false
        )));
    }

    #[test]
    fn test_match_any_app_rule_does_not_leak_into_unrelated_desktop_apps() {
        let discord = sample_app("Discord.exe", "Discord", false);
        let mut rule = ProtectionRule::from_detected_app(&discord, RedactionMode::Hide);
        rule.allowlisted = true;

        // Native and UWP Discord are permitted. Browser access is a separate grant.
        assert!(rule.matches_allowlisted_app(&discord));
        let mut hosted = sample_app("ApplicationFrameHost.exe", "Discord", false);
        hosted.display_name = "Discord".into();
        assert!(rule.matches_allowlisted_app(&hosted));
        let web = sample_app("chrome.exe", "#general | Discord - Google Chrome", false);
        assert!(rule.matches_app(&web)); // Hide still supports cross-surface matching.
        assert!(!rule.matches_allowlisted_app(&web));
        let mut explicit = ProtectionRule::from_detected_app(&web, RedactionMode::Hide);
        explicit.allowlisted = true;
        assert!(explicit.matches_allowlisted_app(&web));
        // Must NEVER match unrelated desktop apps (VS Code / Notepad) whose title mentions Discord!
        assert!(!rule.matches_allowlisted_app(&sample_app(
            "Code.exe",
            "discord_secrets.env - Visual Studio Code",
            false
        )));
        assert!(!rule.matches_allowlisted_app(&sample_app(
            "notepad.exe",
            "Discord API Key.txt - Notepad",
            false
        )));
    }

    #[test]
    fn test_whitespace_match_process_cannot_bypass_tab_browser_guard() {
        let mut tab = ProtectionRule {
            id: "tab-secret".into(),
            name: "Secret".into(),
            short_name: "Secret".into(),
            source_label: "Browser tab".into(),
            match_process: Some("   ".into()),
            match_title_contains: Some("secret".into()),
            match_any: false,
            category: RuleCategory::Tab,
            icon_key: "chrome".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Blur,
            pinned: false,
        };
        assert!(!tab.matches_app(&sample_app("notepad.exe", "secret.txt - Notepad", false)));
        tab.normalize();
        assert!(tab.match_process.is_none());
        assert!(!tab.matches_app(&sample_app("notepad.exe", "secret.txt - Notepad", false)));
        assert!(tab.matches_app(&sample_app(
            "chrome.exe",
            "Secret Doc - Google Chrome",
            false
        )));
    }

    #[test]
    fn test_auto_register_does_not_loop_on_unmatched_uwp_window() {
        let mut rules = Vec::new();
        let mut uwp_photos = sample_app("ApplicationFrameHost.exe", "IMG_001.jpg", false);
        uwp_photos.display_name = "Photos".into();

        // Must NOT infinitely append unmatched UWP rules across frames
        assert!(!auto_register_new_apps(
            &mut rules,
            std::slice::from_ref(&uwp_photos),
            ProtectionStrategy::Blacklist
        ));
        assert!(rules.is_empty());
    }

    #[test]
    fn test_generic_uwp_rule_does_not_match_browser_tabs() {
        let mut settings = sample_app("ApplicationFrameHost.exe", "Settings", false);
        settings.display_name = "Settings".into();
        let mut rule = ProtectionRule::from_detected_app(&settings, RedactionMode::Hide);
        rule.allowlisted = true;

        assert_eq!(rule.match_process.as_deref(), Some("applicationframehost"));
        assert!(!rule.match_any);
        assert!(rule.matches_allowlisted_app(&settings));
        // Must NEVER allowlist or hide Chrome tabs like "AWS Account Settings - Google Chrome"
        assert!(!rule.matches_allowlisted_app(&sample_app(
            "chrome.exe",
            "AWS Account Settings - Google Chrome",
            false
        )));
    }

    #[test]
    fn test_unicode_process_name_matching_and_mixed_slugify() {
        let app = sample_app("Блокнот.exe", "Заметка", false);
        let rule = ProtectionRule::from_detected_app(&app, RedactionMode::Hide);
        assert!(rule.matches_app(&app));

        let mut jp = sample_app("ApplicationFrameHost.exe", "メモ帳 2", false);
        jp.display_name = "メモ帳 2".into();
        let mut kr = sample_app("ApplicationFrameHost.exe", "메모장 2", false);
        kr.display_name = "메모장 2".into();
        let r_jp = ProtectionRule::from_detected_app(&jp, RedactionMode::Hide);
        let r_kr = ProtectionRule::from_detected_app(&kr, RedactionMode::Hide);
        assert_ne!(r_jp.id, "app-2");
        assert_ne!(r_kr.id, "app-2");
        assert_ne!(r_jp.id, r_kr.id);
    }

    #[test]
    fn test_normalize_promotes_telegram_uwp_and_repairs_legacy_generic_uwp() {
        let mut tg = sample_app("ApplicationFrameHost.exe", "Telegram", false);
        tg.display_name = "Telegram".into();
        tg.icon_key = "telegram".into();
        let tg_rule = ProtectionRule::from_detected_app(&tg, RedactionMode::Hide);
        assert!(tg_rule.match_any);
        assert_eq!(tg_rule.match_title_contains.as_deref(), Some("telegram"));

        let mut legacy_calc = ProtectionRule {
            id: "app-calculator".into(),
            name: "Calculator".into(),
            short_name: "Calculator".into(),
            source_label: "ApplicationFrameHost.exe".into(),
            match_process: Some("applicationframehost".into()),
            match_title_contains: Some("calculator".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "appWindow".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        legacy_calc.normalize();
        assert!(!legacy_calc.match_any);
    }

    #[test]
    fn test_uwp_backfill_uses_icon_not_applicationframehost_and_unscoped_app_guards_titles() {
        let mut rule = ProtectionRule {
            id: "app-telegram".into(),
            name: "Telegram".into(),
            short_name: "Telegram".into(),
            source_label: "ApplicationFrameHost.exe".into(),
            match_process: Some("applicationframehost".into()),
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::App,
            icon_key: "Telegram".into(),
            enabled: true,
            allowlisted: false,
            mode: RedactionMode::Hide,
            pinned: false,
        };
        rule.normalize();
        assert!(rule.match_any);
        assert_eq!(rule.match_title_contains.as_deref(), Some("telegram"));

        // Unscoped `App` rule `(None, Some("telegram"))` must NOT match VS Code editing a file
        let unscoped = ProtectionRule {
            match_process: None,
            ..rule
        };
        assert!(!unscoped.matches_app_identity(&sample_app(
            "Code.exe",
            "telegram-bot.ts - Visual Studio Code",
            false
        )));
        assert!(unscoped.matches_app_identity(&sample_app(
            "chrome.exe",
            "Telegram Web - Google Chrome",
            false
        )));

        // Calling normalize() on unscoped multi-surface App rule backfills `match_process`
        // so native `Telegram.exe` remains matched and never goes permanently unredacted.
        let mut normalized_unscoped = unscoped;
        normalized_unscoped.normalize();
        assert_eq!(
            normalized_unscoped.match_process.as_deref(),
            Some("telegram")
        );
        assert!(normalized_unscoped.matches_app_identity(&sample_app(
            "Telegram.exe",
            "Telegram",
            false
        )));
        assert!(!normalized_unscoped.matches_app_identity(&sample_app(
            "Code.exe",
            "telegram-bot.ts - Visual Studio Code",
            false
        )));
    }
}
