//! Profiles: who is playing, with their own Proton prefix, save data, settings and game dump (task 1E).
//!
//! A profile's `state/` folder is what run.sh calls `$state`. Activating a profile points `source/local` at it and
//! writes `source/run.conf` from its settings, so the unchanged upstream scripts use that profile's prefix and saves.
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use crate::settings::SettingsValues;

/// `default`, or `p-` and eight lowercase hex digits (Longshot's scheme).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileId(String);

impl ProfileId {
    pub fn default_id() -> Self {
        Self("default".into())
    }

    /// Accepts only `default` or `p-xxxxxxxx`, so an id is always a safe folder name.
    pub fn parse(text: &str) -> Option<Self> {
        let ok = text == "default"
            || text.strip_prefix("p-").is_some_and(|hex| {
                hex.len() == 8
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
        ok.then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which Proton a profile runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProtonChoice {
    /// The newest launcher-managed GE-Proton, updated with it.
    LatestGe,
    /// A specific folder (a launcher-managed version, a Steam compat tool, anything with `files/bin/wine`).
    Path { path: PathBuf },
}

/// profile.json. Unknown fields are kept when the launcher rewrites the file (`extra`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    /// `#rrggbb`.
    pub colour: String,
    /// The game dump folder (holds `game_scarlett_master.exe` and `shaders.rpf`).
    pub game_dir: Option<PathBuf>,
    pub proton: ProtonChoice,
    #[serde(default)]
    pub settings: SettingsValues,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Profile {
    pub fn new(id: ProfileId, name: &str) -> Self {
        Self {
            id,
            name: name.into(),
            colour: "#ff3d9a".into(),
            game_dir: None,
            proton: ProtonChoice::LatestGe,
            settings: SettingsValues::default(),
            extra: Default::default(),
        }
    }
}

pub struct ProfileStore<'a> {
    pub paths: &'a Paths,
}

impl ProfileStore<'_> {
    /// Every readable profile, sorted by name. A damaged profile.json is skipped and logged, never rewritten.
    pub fn list(&self) -> Result<Vec<Profile>> {
        todo!("1E")
    }

    pub fn load(&self, id: &ProfileId) -> Result<Profile> {
        let _ = id;
        todo!("1E")
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        let _ = profile;
        todo!("1E")
    }

    /// A new profile with a fresh `p-` id and its empty state folders.
    pub fn create(&self, name: &str) -> Result<Profile> {
        let _ = name;
        todo!("1E")
    }

    /// Copies settings, and optionally the prefix and save data, into a new profile.
    pub fn duplicate(&self, id: &ProfileId, name: &str, with_state: bool) -> Result<Profile> {
        let _ = (id, name, with_state);
        todo!("1E")
    }

    /// Backs the profile up (backups::create, full) and checks the copy before removing the folder. The caller
    /// makes sure the profile is not in use.
    pub fn delete(&self, id: &ProfileId) -> Result<()> {
        let _ = id;
        todo!("1E")
    }

    /// Makes `id` the one the scripts use: `source/local` → its `state/` (new symlink, then rename over the old
    /// one), and `source/run.conf` = `run_conf` (the caller renders it with settings::render_run_conf). Creates the
    /// state folders. The caller makes sure no build or play is running.
    pub fn activate(&self, id: &ProfileId, run_conf: &str) -> Result<()> {
        let _ = (id, run_conf);
        todo!("1E")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(ProfileId::parse("default").is_some());
        assert!(ProfileId::parse("p-0a1b2c3d").is_some());
        for bad in ["", "p-", "p-0A1B2C3D", "p-123", "../x", "p-0a1b2c3d/.."] {
            assert!(ProfileId::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn profile_json_keeps_unknown_fields() {
        let text = r##"{"id":"default","name":"Me","colour":"#112233","game_dir":null,"proton":{"kind":"latestge"},"later":true}"##;
        let p: Profile = serde_json::from_str(text).unwrap();
        assert_eq!(p.extra.get("later"), Some(&serde_json::Value::Bool(true)));
        let back = serde_json::to_value(&p).unwrap();
        assert_eq!(back["later"], true);
    }
}
