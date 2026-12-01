//! Profile settings and `run.conf` (WORKPLAN §2.3). Task 1F owns the writer, the reader and validation.
//!
//! The catalog is data (`assets/settings.toml`). A profile stores only values that differ from the default, plus
//! the advanced `KEY=VALUE` lines. `render_run_conf` turns them, with the launcher's own keys, into the file
//! `env.sh` and `run.sh` source.
use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const CATALOG: &str = include_str!("../assets/settings.toml");

/// Keys the launcher writes itself (`GAME`, `PROTON`) or must never write (`WINEPREFIX`, `VICTORY_DATA_DIR`: env.sh
/// derives them from `source/local`, and writing them would split setup.sh's prefix from run.sh's). The advanced
/// editor refuses them and importing an old run.conf drops them.
pub const RESERVED: &[&str] = &["GAME", "PROTON", "WINEPREFIX", "VICTORY_DATA_DIR"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Game,
    Display,
    Graphics,
    Performance,
    Audio,
    Controller,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bool,
    Choice,
    Int,
    Resolution,
    Text,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Setting {
    pub key: String,
    pub group: Group,
    pub kind: Kind,
    pub default: String,
    pub label: String,
    pub help: String,
    pub source: String,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub off: Option<String>,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub choice_labels: Vec<String>,
    #[serde(default)]
    pub min: Option<i64>,
    #[serde(default)]
    pub max: Option<i64>,
    /// A `setup.sh` step this needs (e.g. `fsr4`); the builder runs it when the setting is not the default.
    #[serde(default)]
    pub needs: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Catalog {
    pub setting: Vec<Setting>,
}

impl Catalog {
    /// The catalog built into the launcher.
    pub fn builtin() -> Result<Self> {
        toml::from_str(CATALOG).context("assets/settings.toml")
    }

    pub fn get(&self, key: &str) -> Option<&Setting> {
        self.setting.iter().find(|s| s.key == key)
    }
}

/// A profile's settings, as stored in profile.json.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsValues {
    /// Catalog key → value, only where it differs from the default.
    pub curated: BTreeMap<String, String>,
    /// Advanced editor lines in order. Keys are environment variable names, never a reserved one.
    pub advanced: Vec<(String, String)>,
}

/// Why a value was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    UnknownKey,
    Reserved,
    NotAName,
    BadValue(String),
}

/// What the launcher itself adds to run.conf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherKeys<'a> {
    /// The game dump folder.
    pub game: &'a Path,
    /// The Proton folder (has `files/bin/wine`).
    pub proton: &'a Path,
}

/// Checks one value against its catalog entry (or, for an advanced line, the name and the reserved list).
pub fn validate(catalog: &Catalog, key: &str, value: &str, advanced: bool) -> Result<(), Invalid> {
    let _ = (catalog, key, value, advanced);
    todo!("1F")
}

/// The run.conf text: a header saying the launcher writes it, the launcher keys, then curated values that differ
/// from the default, then advanced lines. Every value is single-quoted for bash (`'` → `'\''`).
pub fn render_run_conf(
    catalog: &Catalog,
    keys: &LauncherKeys<'_>,
    values: &SettingsValues,
) -> String {
    let _ = (catalog, keys, values);
    todo!("1F")
}

/// Reads an existing run.conf (one written by hand for the scripts): catalog keys become curated values, other
/// `KEY=VALUE` lines advanced ones, reserved keys are returned apart (`GAME` and `PROTON` seed the profile).
pub fn import_run_conf(
    catalog: &Catalog,
    text: &str,
) -> (SettingsValues, BTreeMap<String, String>) {
    let _ = (catalog, text);
    todo!("1F")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_is_consistent() {
        let catalog = Catalog::builtin().unwrap();
        assert!(catalog.setting.len() >= 10);
        let mut keys: Vec<_> = catalog.setting.iter().map(|s| s.key.as_str()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), catalog.setting.len(), "keys are unique");
        for s in &catalog.setting {
            assert!(!RESERVED.contains(&s.key.as_str()), "{} is reserved", s.key);
            match s.kind {
                Kind::Bool => {
                    let (on, off) = (s.on.as_deref().unwrap(), s.off.as_deref().unwrap());
                    assert!(s.default == on || s.default == off, "{}", s.key);
                }
                Kind::Choice => {
                    assert_eq!(s.choices.len(), s.choice_labels.len(), "{}", s.key);
                    assert!(s.choices.contains(&s.default), "{}", s.key);
                }
                Kind::Int => assert!(s.min.is_some() && s.max.is_some(), "{}", s.key),
                Kind::Resolution | Kind::Text => {}
            }
        }
    }
}
