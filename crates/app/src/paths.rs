//! Where files are kept.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Paths {
    /// The standard folders of this user, or `None` without a home folder.
    pub fn of_user() -> Option<Paths> {
        Some(Paths {
            config: dirs::config_dir()?.join("debloatedstats"),
            data: dirs::data_dir()?.join("debloatedstats"),
        })
    }

    pub fn settings(&self) -> PathBuf {
        self.config.join("settings.toml")
    }

    pub fn themes(&self) -> PathBuf {
        self.config.join("themes")
    }
}
