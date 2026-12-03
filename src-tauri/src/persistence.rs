use crate::models::{default_rules, ProtectionRule, ShareMode};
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
    pub share_mode: ShareMode,
    #[serde(default)]
    pub freeze_enabled: bool,
    #[serde(default = "default_freeze_shortcut")]
    pub freeze_shortcut: String,
    pub rules: Vec<ProtectionRule>,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            capture_bypass_enabled: true,
            always_on_top: true,
            share_mode: ShareMode::SafeScreen,
            freeze_enabled: false,
            freeze_shortcut: default_freeze_shortcut(),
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

    // Upgrade built-in rule matching metadata (e.g. WhatsApp/Discord Web & Store UWP OR matching)
    // while preserving the user's chosen `enabled` and `mode` preferences.
    let defaults = default_rules();
    for def in &defaults {
        if let Some(existing) = parsed.rules.iter_mut().find(|r| r.id == def.id) {
            if matches!(def.id.as_str(), "whatsapp" | "discord" | "toasts") {
                existing.match_process = def.match_process.clone();
                existing.match_title_contains = def.match_title_contains.clone();
                existing.match_any = def.match_any;
                existing.source_label = def.source_label.clone();
            }
        } else {
            parsed.rules.push(def.clone());
        }
    }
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

        let mut custom = PersistedSettings {
            capture_bypass_enabled: false,
            always_on_top: false,
            share_mode: ShareMode::EntireScreen,
            freeze_enabled: true,
            freeze_shortcut: "Alt+F9".into(),
            rules: default_rules(),
        };
        custom.rules[0].mode = RedactionMode::Cover;

        save_settings_to_path(&file_path, &custom).expect("save should succeed");
        let loaded = load_settings_from_path(&file_path);

        let _ = fs::remove_dir_all(&dir);

        assert!(!loaded.capture_bypass_enabled);
        assert!(!loaded.always_on_top);
        assert_eq!(loaded.share_mode, ShareMode::EntireScreen);
        assert!(loaded.freeze_enabled);
        assert_eq!(loaded.freeze_shortcut, "Alt+F9");
        assert_eq!(loaded.rules[0].mode, RedactionMode::Cover);
    }
}
