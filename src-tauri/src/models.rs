use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RedactionMode {
    Blur,
    Cover,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareMode {
    #[default]
    SafeScreen,
    EntireScreen,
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
    pub share_mode: ShareMode,
    pub panic_blackout: bool,
    pub freeze_enabled: bool,
    pub screen_frozen: bool,
    pub freeze_shortcut: String,
    pub capture_bypass_enabled: bool,
    pub always_on_top: bool,
    pub safe_screen_open: bool,
    pub safe_screen_minimized: bool,
    pub safe_screen_renderer: String,
    pub fps: f32,
    pub ocr_latency_ms: f32,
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
    pub ocr_hits: usize,
    pub latency_ms: f32,
}

pub fn default_rules() -> Vec<ProtectionRule> {
    vec![
        ProtectionRule {
            id: "whatsapp".into(),
            name: "WhatsApp".into(),
            short_name: "WhatsApp".into(),
            source_label: "App & Web".into(),
            match_process: Some("whatsapp".into()),
            match_title_contains: Some("whatsapp".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "whatsapp".into(),
            enabled: true,
            mode: RedactionMode::Blur,
            pinned: true,
        },
        ProtectionRule {
            id: "youtube".into(),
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
            pinned: true,
        },
        ProtectionRule {
            id: "discord".into(),
            name: "Discord".into(),
            short_name: "Discord".into(),
            source_label: "App & Web".into(),
            match_process: Some("discord".into()),
            match_title_contains: Some("discord".into()),
            match_any: true,
            category: RuleCategory::App,
            icon_key: "discord".into(),
            enabled: true,
            mode: RedactionMode::Hide,
            pinned: true,
        },
        ProtectionRule {
            id: "toasts".into(),
            name: "Notifications".into(),
            short_name: "Toasts".into(),
            source_label: "Windows Shell".into(),
            match_process: Some("shellexperiencehost".into()),
            match_title_contains: Some("notification".into()),
            match_any: true,
            category: RuleCategory::System,
            icon_key: "bellOff".into(),
            enabled: true,
            mode: RedactionMode::Cover,
            pinned: true,
        },
        ProtectionRule {
            id: "apikeys".into(),
            name: "API keys & tokens".into(),
            short_name: "API keys".into(),
            source_label: "Local OCR · Regex".into(),
            match_process: None,
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::Ocr,
            icon_key: "key".into(),
            enabled: true,
            mode: RedactionMode::Blur,
            pinned: false,
        },
        ProtectionRule {
            id: "balances".into(),
            name: "Currency balances".into(),
            short_name: "Balances".into(),
            source_label: "Local OCR · Regex".into(),
            match_process: None,
            match_title_contains: None,
            match_any: false,
            category: RuleCategory::Ocr,
            icon_key: "clockShield".into(),
            enabled: false,
            mode: RedactionMode::Blur,
            pinned: false,
        },
    ]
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
        let rules = default_rules();
        let wa_rule = &rules[0];
        let yt_rule = &rules[1];
        let dc_rule = &rules[2];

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
}
