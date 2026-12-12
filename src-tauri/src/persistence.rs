use crate::models::{default_rules, CoverStyle, ProtectionRule, ProtectionStrategy, RuleCategory};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

fn default_true() -> bool {
    true
}

pub fn default_freeze_shortcut() -> String {
    "Ctrl+Shift+F".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSettings {
    pub capture_bypass_enabled: bool,
    #[serde(default = "default_true")]
    pub always_on_top: bool,
    #[serde(default)]
    pub freeze_enabled: bool,
    #[serde(default = "default_freeze_shortcut")]
    pub freeze_shortcut: String,
    #[serde(default)]
    pub strategy: ProtectionStrategy,
    #[serde(default)]
    pub cover_style: CoverStyle,
    #[serde(default = "default_true")]
    pub hide_notifications: bool,
    #[serde(default)]
    pub rules: Vec<ProtectionRule>,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            capture_bypass_enabled: true,
            always_on_top: true,
            freeze_enabled: false,
            freeze_shortcut: default_freeze_shortcut(),
            strategy: ProtectionStrategy::Blacklist,
            cover_style: CoverStyle::Frosted,
            hide_notifications: true,
            rules: default_rules(),
        }
    }
}

pub fn load_settings_from_path(path: &Path) -> PersistedSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedSettings::default();
    };
    let Ok(mut parsed) = serde_json::from_str::<PersistedSettings>(&raw) else {
        return PersistedSettings::default();
    };

    // Strip obsolete OCR and system-toast rules, normalize `.root` UWP rules, and deduplicate
    parsed
        .rules
        .retain(|r| r.category != RuleCategory::Ocr && r.category != RuleCategory::System);
    let mut deduped: Vec<ProtectionRule> = Vec::with_capacity(parsed.rules.len());
    for mut rule in parsed.rules {
        rule.normalize();
        if let Some(existing) = deduped.iter_mut().find(|r| {
            r.id == rule.id || (r.match_process.is_some() && r.match_process == rule.match_process)
        }) {
            *existing = rule;
        } else {
            deduped.push(rule);
        }
    }
    parsed.rules = deduped;
    parsed
}

pub fn save_settings_to_path(path: &Path, settings: &PersistedSettings) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    let tmp_path = path.with_extension("json.tmp");
    fs::write(&tmp_path, json).map_err(|e| e.to_string())?;
    fs::rename(&tmp_path, path).or_else(|_| {
        let res = fs::copy(&tmp_path, path)
            .map(|_| ())
            .map_err(|e| e.to_string());
        let _ = fs::remove_file(&tmp_path);
        res
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::RedactionMode;

    #[test]
    fn test_settings_save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("openscreen_test_{}", std::process::id()));
        let file_path = dir.join("settings.json");

        let custom = PersistedSettings {
            capture_bypass_enabled: false,
            always_on_top: false,
            freeze_enabled: true,
            freeze_shortcut: "Alt+F9".into(),
            strategy: ProtectionStrategy::Allowlist,
            cover_style: CoverStyle::Paused,
            hide_notifications: false,
            rules: vec![ProtectionRule {
                id: "app-discord".into(),
                name: "Discord".into(),
                short_name: "Discord".into(),
                source_label: "App".into(),
                match_process: Some("discord".into()),
                match_title_contains: None,
                match_any: false,
                category: RuleCategory::App,
                icon_key: "discord".into(),
                enabled: true,
                mode: RedactionMode::Cover,
                pinned: false,
            }],
        };

        save_settings_to_path(&file_path, &custom).expect("save should succeed");
        let loaded = load_settings_from_path(&file_path);

        let _ = fs::remove_dir_all(&dir);

        assert!(!loaded.capture_bypass_enabled);
        assert!(!loaded.always_on_top);
        assert!(loaded.freeze_enabled);
        assert_eq!(loaded.freeze_shortcut, "Alt+F9");
        assert_eq!(loaded.strategy, ProtectionStrategy::Allowlist);
        assert_eq!(loaded.cover_style, CoverStyle::Paused);
        assert!(!loaded.hide_notifications);
        assert_eq!(loaded.rules.len(), 1);
        assert_eq!(loaded.rules[0].mode, RedactionMode::Cover);
    }

    #[test]
    fn test_load_strips_legacy_ocr_system_and_ignores_share_mode() {
        let dir = std::env::temp_dir().join(format!("openscreen_legacy_{}", std::process::id()));
        let file_path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &file_path,
            r#"{
                "captureBypassEnabled": true,
                "alwaysOnTop": true,
                "shareMode": "entire_screen",
                "freezeEnabled": false,
                "freezeShortcut": "Ctrl+Z",
                "rules": [
                    {
                        "id": "discord",
                        "name": "Discord",
                        "shortName": "Discord",
                        "sourceLabel": "App",
                        "matchProcess": "discord",
                        "matchTitleContains": null,
                        "matchAny": false,
                        "category": "app",
                        "iconKey": "discord",
                        "enabled": true,
                        "mode": "blur",
                        "pinned": false
                    },
                    {
                        "id": "toasts",
                        "name": "Notifications",
                        "shortName": "Toasts",
                        "sourceLabel": "Windows Shell",
                        "matchProcess": "shellexperiencehost",
                        "matchTitleContains": null,
                        "matchAny": false,
                        "category": "system",
                        "iconKey": "bellOff",
                        "enabled": true,
                        "mode": "hide",
                        "pinned": true
                    },
                    {
                        "id": "apikeys",
                        "name": "API keys",
                        "shortName": "API keys",
                        "sourceLabel": "OCR",
                        "matchProcess": null,
                        "matchTitleContains": null,
                        "matchAny": false,
                        "category": "ocr",
                        "iconKey": "key",
                        "enabled": true,
                        "mode": "blur",
                        "pinned": false
                    }
                ]
            }"#,
        )
        .unwrap();

        let loaded = load_settings_from_path(&file_path);
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(loaded.rules.len(), 1);
        assert_eq!(loaded.rules[0].id, "discord");
        assert_eq!(loaded.freeze_shortcut, "Ctrl+Z");
    }

    #[test]
    fn test_load_upgrades_legacy_whatsapp_root_rule() {
        let dir = std::env::temp_dir().join(format!("openscreen_wa_root_{}", std::process::id()));
        let file_path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &file_path,
            r#"{
                "captureBypassEnabled": false,
                "alwaysOnTop": true,
                "freezeEnabled": false,
                "freezeShortcut": "Ctrl+Z",
                "rules": [
                    {
                        "id": "app-whatsapp-root",
                        "name": "WhatsApp",
                        "shortName": "WhatsApp",
                        "sourceLabel": "WhatsApp.Root.exe",
                        "matchProcess": "whatsapp.root",
                        "matchTitleContains": null,
                        "matchAny": false,
                        "category": "app",
                        "iconKey": "whatsapp",
                        "enabled": true,
                        "mode": "hide",
                        "pinned": false
                    }
                ]
            }"#,
        )
        .unwrap();

        let loaded = load_settings_from_path(&file_path);
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(loaded.rules.len(), 1);
        assert_eq!(loaded.rules[0].id, "app-whatsapp");
        assert_eq!(loaded.rules[0].match_process.as_deref(), Some("whatsapp"));
        assert_eq!(
            loaded.rules[0].match_title_contains.as_deref(),
            Some("whatsapp")
        );
        assert!(loaded.rules[0].match_any);
    }
}
