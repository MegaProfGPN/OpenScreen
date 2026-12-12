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
    pub mode: RedactionMode,
    pub pinned: bool,
}

impl ProtectionRule {
    /// Normalizes multi-process / Microsoft Store `.root` executables (e.g. `WhatsApp.Root.exe`)
    /// so a single rule matches `.Root.exe`, `.exe`, `ApplicationFrameHost.exe` UWP frames, and web tabs.
    pub fn normalize(&mut self) {
        let mut was_root_proc = false;
        if let Some(ref mut proc_kw) = self.match_process {
            let lower = proc_kw.trim().to_ascii_lowercase();
            let stripped_exe = lower.strip_suffix(".exe").unwrap_or(&lower);
            let stripped = if let Some(base) = stripped_exe.strip_suffix(".root") {
                was_root_proc = true;
                base
            } else {
                stripped_exe
            };
            *proc_kw = stripped.to_string();
        }

        let is_store_multi = was_root_proc
            || matches!(
                self.match_process.as_deref(),
                Some("whatsapp" | "discord" | "telegram")
            )
            || matches!(self.icon_key.as_str(), "whatsapp" | "discord");

        if is_store_multi {
            if self
                .match_title_contains
                .as_ref()
                .is_none_or(|t| t.trim().is_empty())
            {
                let kw = self
                    .match_process
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| self.name.trim().to_ascii_lowercase());
                if !kw.is_empty() {
                    self.match_title_contains = Some(kw);
                }
            }
            self.match_any = true;
            if self.id.ends_with("-root") {
                self.id = self.id.trim_end_matches("-root").to_string();
            }
        }
    }

    /// Checks whether this protection rule applies to a detected desktop window.
    pub fn matches_app(&self, app: &DetectedApp) -> bool {
        if !self.enabled || self.category == RuleCategory::Ocr {
            return false;
        }
        if app.is_minimized || !app.rect.is_valid() {
            return false;
        }

        let proc_lower = app.process_name.to_ascii_lowercase();
        let title_lower = app.window_title.to_ascii_lowercase();

        let proc_match = self
            .match_process
            .as_ref()
            .filter(|p| !p.trim().is_empty())
            .map(|p| proc_lower.contains(&p.to_ascii_lowercase()));

        let title_match = self
            .match_title_contains
            .as_ref()
            .filter(|t| !t.trim().is_empty())
            .map(|t| title_lower.contains(&t.to_ascii_lowercase()));

        match (proc_match, title_match) {
            (Some(p), Some(t)) => {
                if self.match_any {
                    p || t
                } else {
                    p && t
                }
            }
            (Some(p), None) => p,
            (None, Some(t)) => t,
            (None, None) => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSnapshot {
    pub live: bool,
    pub panic_blackout: bool,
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
}
