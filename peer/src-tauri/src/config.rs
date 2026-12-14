use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::warn;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub username: Option<String>,
    pub downloads_folder: PathBuf,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            username: None,
            downloads_folder: default_downloads_folder(),
        }
    }
}

impl AppConfig {
    pub fn load_from(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }
        let Ok(raw) = fs::read_to_string(path) else {
            warn!("Failed to read config at {}, using defaults", path.display());
            return Self::default();
        };
        toml::from_str(&raw).unwrap_or_else(|e| {
            warn!(
                "Failed to parse config at {}: {}; using defaults",
                path.display(),
                e
            );
            Self::default()
        })
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }
}

pub fn default_config_path() -> PathBuf {
    let base = std::env::var("HERMES_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")));
    base.join("hermes").join("config.toml")
}

pub fn default_downloads_folder() -> PathBuf {
    dirs::download_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hermes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn load_returns_default_when_missing() {
        let tmp = tempdir().unwrap();
        let cfg = AppConfig::load_from(&tmp.path().join("missing.toml"));
        assert_eq!(cfg, AppConfig::default());
    }

    #[test]
    fn save_and_load_roundtrip() -> Result<()> {
        let tmp = tempdir()?;
        let path = tmp.path().join("nested").join("config.toml");
        let cfg = AppConfig {
            username: Some("dhanvith".to_string()),
            downloads_folder: tmp.path().join("dl"),
        };
        cfg.save_to(&path)?;
        assert_eq!(AppConfig::load_from(&path), cfg);
        Ok(())
    }

    #[test]
    fn load_uses_defaults_for_partial_and_invalid_toml() {
        let tmp = tempdir().unwrap();

        let partial = tmp.path().join("partial.toml");
        fs::write(&partial, "username = \"alice\"\n").unwrap();
        let cfg = AppConfig::load_from(&partial);
        assert_eq!(cfg.username.as_deref(), Some("alice"));
        assert_eq!(cfg.downloads_folder, default_downloads_folder());

        let invalid = tmp.path().join("invalid.toml");
        fs::write(&invalid, "not = [valid toml").unwrap();
        assert_eq!(AppConfig::load_from(&invalid), AppConfig::default());
    }
}
