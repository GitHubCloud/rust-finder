//! Persisted user preferences: `~/Library/Application Support/Explorer/config.json`.
//!
//! Small and forward-compatible: unknown fields are ignored, missing fields
//! take their defaults, and a corrupt file simply resets to defaults.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::i18n::Lang;
use rust_finder_core::ai::LlmConfig;

/// Whether the UI follows the system appearance or is pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceSetting {
    #[default]
    System,
    Light,
    Dark,
}

/// Whether the UI language follows the system or is pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LangSetting {
    #[default]
    System,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN")]
    ZhHans,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub appearance: AppearanceSetting,
    pub language: LangSetting,
    /// Chat endpoint for AI semantic search.
    pub llm: LlmConfig,
    /// Whether the AI toggle in the search box is on. `None` until the user
    /// first toggles it; then it defaults to on whenever a key is configured.
    pub ai_search: Option<bool>,
    /// Set once the first-run invitation has been shown (answered or skipped);
    /// it is never shown again.
    pub onboarding_done: bool,
    /// Show the debug log panel and verbose logging.
    pub debug: bool,
}

impl Config {
    /// Effective AI toggle state.
    pub fn ai_search_enabled(&self) -> bool {
        self.llm.is_configured() && self.ai_search.unwrap_or(true)
    }
}

impl Config {
    pub fn path() -> PathBuf {
        Self::app_support_dir()
            .join("RustFinder")
            .join("config.json")
    }

    /// Where the pre-rename build kept its settings; read once for migration.
    fn legacy_path() -> PathBuf {
        Self::app_support_dir().join("Explorer").join("config.json")
    }

    fn app_support_dir() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::home_dir().map(|h| h.join("Library/Application Support")))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Load the config, falling back to defaults if it is missing or broken.
    pub fn load() -> Config {
        let path = Self::path();
        if path.exists() {
            return Self::load_from(&path);
        }
        // Migrate settings (API key included) from the pre-rename app.
        let legacy = Self::load_from(&Self::legacy_path());
        if legacy != Config::default() {
            let _ = legacy.save_to(&path);
        }
        legacy
    }

    pub fn load_from(path: &Path) -> Config {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Write the config; failures are non-fatal (the next launch just uses
    /// defaults).
    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&Self::path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default())
    }

    pub fn effective_lang(&self) -> Lang {
        match self.language {
            LangSetting::System => Lang::detect(),
            LangSetting::En => Lang::En,
            LangSetting::ZhHans => Lang::ZhHans,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_missing_or_corrupt() {
        let dir = std::env::temp_dir().join(format!("explorer-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Config::load_from(&dir.join("none.json")), Config::default());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bad.json"), "{not json").unwrap();
        assert_eq!(Config::load_from(&dir.join("bad.json")), Config::default());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn roundtrip_and_unknown_fields() {
        let dir = std::env::temp_dir().join(format!("explorer-config-rt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("nested").join("config.json");
        let cfg = Config {
            appearance: AppearanceSetting::Dark,
            language: LangSetting::ZhHans,
            ..Default::default()
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), cfg);
        // A field from a newer version is ignored, known ones survive.
        fs::write(
            &path,
            r#"{"appearance":"light","language":"en","future":42}"#,
        )
        .unwrap();
        let loaded = Config::load_from(&path);
        assert_eq!(loaded.appearance, AppearanceSetting::Light);
        assert_eq!(loaded.language, LangSetting::En);
        assert_eq!(loaded.effective_lang(), Lang::En);
        fs::remove_dir_all(&dir).unwrap();
    }
}
