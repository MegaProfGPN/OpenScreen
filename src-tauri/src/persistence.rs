use crate::models::{default_rules, CoverStyle, ProtectionRule, ProtectionStrategy, RuleCategory};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static SAVE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

fn default_true() -> bool {
    true
}

pub fn default_freeze_shortcut() -> String {
    "Ctrl+Shift+F".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedSettings {
    #[serde(default = "default_true")]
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
            cover_style: CoverStyle::Solid,
            hide_notifications: true,
            rules: default_rules(),
        }
    }
}

pub fn load_settings_from_path(path: &Path) -> PersistedSettings {
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedSettings::default();
    };
    let mut parsed = match serde_json::from_str::<PersistedSettings>(&raw) {
        Ok(p) => p,
        Err(err) => {
            eprintln!(
                "[OpenScreen] Failed to parse settings at {}: {err}. Backing up corrupt file.",
                path.display()
            );
            let backup_path = path.with_extension("json.corrupt");
            let _ = fs::copy(path, &backup_path);
            return PersistedSettings::default();
        }
    };

    // Migrate legacy `Paused` cover style (with pause icon) to pure solid black (`Solid`)
    if parsed.cover_style == CoverStyle::Paused {
        parsed.cover_style = CoverStyle::Solid;
    }

    // Strip obsolete OCR and system-toast rules, normalize `.root` UWP rules, and deduplicate
    parsed
        .rules
        .retain(|r| r.category != RuleCategory::Ocr && r.category != RuleCategory::System);
    let mut deduped: Vec<ProtectionRule> = Vec::with_capacity(parsed.rules.len());
    for mut rule in parsed.rules {
        rule.normalize();
        if let Some(existing) = deduped.iter_mut().find(|r| {
            r.id == rule.id
                || (r.category == RuleCategory::Tab
                    && rule.category == RuleCategory::Tab
                    && r.match_title_contains == rule.match_title_contains
                    && r.match_process == rule.match_process)
                || (r.match_process.is_some()
                    && r.match_process == rule.match_process
                    && r.category == rule.category
                    && r.match_title_contains == rule.match_title_contains)
        }) {
            // Merge conservatively when deduplicating legacy/migrated entries so neither
            // Blacklist protection nor Allowlist visibility is silently lost on restart.
            let merged_enabled = existing.enabled || rule.enabled;
            let merged_allowlisted = existing.allowlisted || rule.allowlisted;
            let merged_pinned = existing.pinned || rule.pinned;
            *existing = rule;
            existing.enabled = merged_enabled;
            existing.allowlisted = merged_allowlisted;
            existing.pinned = merged_pinned;
        } else {
            deduped.push(rule);
        }
    }
    parsed.rules = deduped;
    parsed
}

pub fn save_settings_with_lock<F>(path: &Path, build_settings: F) -> Result<(), String>
where
    F: FnOnce() -> PersistedSettings,
{
    let _guard = SAVE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let settings = build_settings();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("settings.json"),
        std::process::id(),
        seq
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, json).map_err(|e| e.to_string())?;

    // Retry atomic rename briefly in case AV/indexer holds a transient lock on Windows
    let mut last_err = None;
    for attempt in 0..3 {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(last_err
        .map(|e| e.to_string())
        .unwrap_or_else(|| "Failed to atomically replace settings file".into()))
}

pub fn save_settings_to_path(path: &Path, settings: &PersistedSettings) -> Result<(), String> {
    save_settings_with_lock(path, || settings.clone())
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
                allowlisted: false,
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
        assert_eq!(loaded.cover_style, CoverStyle::Solid);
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

    #[test]
    fn test_load_preserves_distinct_rules_sharing_match_process_and_defaults_bypass() {
        let dir = std::env::temp_dir().join(format!("openscreen_dedup_{}", std::process::id()));
        let file_path = dir.join("settings.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &file_path,
            r#"{
                "alwaysOnTop": true,
                "rules": [
                    {
                        "id": "app-chrome",
                        "name": "Chrome",
                        "shortName": "Chrome",
                        "sourceLabel": "chrome.exe",
                        "matchProcess": "chrome",
                        "matchTitleContains": null,
                        "matchAny": false,
                        "category": "app",
                        "iconKey": "chrome",
                        "enabled": true,
                        "mode": "hide",
                        "pinned": false
                    },
                    {
                        "id": "tab-youtube",
                        "name": "YouTube",
                        "shortName": "YouTube",
                        "sourceLabel": "Browser tab",
                        "matchProcess": "chrome",
                        "matchTitleContains": "youtube",
                        "matchAny": false,
                        "category": "tab",
                        "iconKey": "youtube",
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

        assert!(loaded.capture_bypass_enabled);
        assert_eq!(loaded.rules.len(), 2);
    }

    #[test]
    fn test_load_backs_up_corrupt_settings_file() {
        let dir = std::env::temp_dir().join(format!("openscreen_corrupt_{}", std::process::id()));
        let file_path = dir.join("settings.json");
        let backup_path = dir.join("settings.json.corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&file_path, "{ invalid json").unwrap();

        let loaded = load_settings_from_path(&file_path);
        assert!(loaded.capture_bypass_enabled);
        assert!(backup_path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
