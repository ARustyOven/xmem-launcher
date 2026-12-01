//! The launcher's own settings (`launcher/launcher-settings.json`). Task 1A owns migration and custom folders.
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use crate::profiles::ProfileId;

pub const UPSTREAM_URL: &str = "https://github.com/lobomfz/VIctory-xmem.git";
pub const UPSTREAM_BRANCH: &str = "main";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Nightly,
}

/// Which repository and branch the emulator follows (Settings → Source).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Upstream {
    pub url: String,
    pub branch: String,
}

impl Default for Upstream {
    fn default() -> Self {
        Self {
            url: UPSTREAM_URL.into(),
            branch: UPSTREAM_BRANCH.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// File format; a newer number than this launcher knows is read but never written back.
    pub version: u32,
    /// The launcher's own update channel.
    pub channel: Channel,
    pub active_profile: Option<ProfileId>,
    /// `en`, `es`, `pt-BR`; `None` follows the system locale.
    pub language: Option<String>,
    pub upstream: Upstream,
    /// A commit to build instead of the branch head (Settings → Source → Pin). Shared by every profile: there is one
    /// build.
    pub pin: Option<String>,
    /// Look for new commits and launcher releases when the window opens.
    pub check_on_start: bool,
    /// First run finished (the wizard is not shown again).
    pub set_up: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: 1,
            channel: Channel::Stable,
            active_profile: None,
            language: None,
            upstream: Upstream::default(),
            pin: None,
            check_on_start: true,
            set_up: false,
        }
    }
}

impl Prefs {
    /// Defaults when the file is missing.
    pub fn load(paths: &Paths) -> anyhow::Result<Self> {
        Ok(crate::fsx::read_json(&paths.prefs_file())?.unwrap_or_default())
    }

    pub fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        crate::fsx::write_json(&paths.prefs_file(), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_missing_fields() {
        let p: Prefs = serde_json::from_str(r#"{"channel":"nightly","future":1}"#).unwrap();
        assert_eq!(p.channel, Channel::Nightly);
        assert_eq!(p.upstream, Upstream::default());
        assert!(p.check_on_start);
    }
}
