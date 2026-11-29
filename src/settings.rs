use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub workers: usize,
    pub ascii: bool,
    pub resource_saver: bool,
    /// Delete cleanup/duplicate files for good instead of moving them to the system trash.
    pub delete_permanently: bool,
    /// Ask GitHub once at startup whether a newer release exists (no data is sent).
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            workers: crate::scanner::available_parallelism(),
            ascii: false,
            resource_saver: false,
            delete_permanently: false,
            check_updates: true,
        }
    }
}

impl Settings {
    pub fn path() -> Result<PathBuf> {
        Ok(crate::store::Store::data_dir()?.join("settings.toml"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read settings from {}", path.display()))?;
        let settings: Self = toml::from_str(&text)
            .with_context(|| format!("invalid settings in {}", path.display()))?;
        if settings.workers == 0 || settings.workers > 64 {
            anyhow::bail!("settings workers must be between 1 and 64");
        }
        Ok(settings)
    }

    pub fn save(&self) -> Result<()> {
        if self.workers == 0 || self.workers > 64 {
            anyhow::bail!("settings workers must be between 1 and 64");
        }
        let path = Self::path()?;
        let parent = path.parent().context("settings path has no parent")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
        let text = toml::to_string_pretty(self)?;
        std::fs::write(&path, text)
            .with_context(|| format!("cannot write settings to {}", path.display()))?;
        Ok(())
    }
}
