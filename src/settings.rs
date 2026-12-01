//! Profile settings and `run.conf`: the writer, the reader and validation.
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
    /// `choices` are suggestions: any valid value may be typed instead (the launcher offers Custom…).
    #[serde(default)]
    pub custom: bool,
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

/// Result of importing a hand-written `run.conf`. Invalid curated values are reported and skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub values: SettingsValues,
    pub launcher: BTreeMap<String, String>,
    pub dropped: Vec<(String, String)>,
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
    if advanced {
        let mut chars = key.chars();
        let valid_start = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        if !valid_start || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(Invalid::NotAName);
        }
        if RESERVED.contains(&key) {
            return Err(Invalid::Reserved);
        }
        if catalog.get(key).is_some() {
            return Err(Invalid::BadValue(
                "Use this setting in the curated controls.".into(),
            ));
        }
        if value.contains(['\0', '\r', '\n']) {
            return Err(Invalid::BadValue(
                "Value cannot contain NUL or a line break.".into(),
            ));
        }
        return Ok(());
    }

    let setting = catalog.get(key).ok_or(Invalid::UnknownKey)?;
    let bad = |reason: &str| Invalid::BadValue(reason.to_owned());
    match setting.kind {
        Kind::Bool => {
            if value != setting.on.as_deref().unwrap_or("on")
                && value != setting.off.as_deref().unwrap_or("off")
            {
                return Err(bad("Choose on or off."));
            }
        }
        Kind::Choice => {
            if !setting.choices.iter().any(|choice| choice == value) {
                return Err(bad("Choose one of the listed options."));
            }
        }
        Kind::Int => {
            let parsed = value.parse::<i64>().ok();
            if parsed.is_none_or(|n| {
                n < setting.min.unwrap_or(i64::MIN) || n > setting.max.unwrap_or(i64::MAX)
            }) {
                return Err(bad("Enter a whole number within the allowed range."));
            }
        }
        Kind::Resolution => {
            if value.is_empty() && setting.default.is_empty() {
                return Ok(());
            }
            let normalized = normalise(value);
            // A listed size (VICTORY_OUTPUT: the title's own modes; anything else is ignored upstream).
            if !setting.choices.is_empty() && !setting.custom {
                if !setting.choices.contains(&normalized) {
                    return Err(bad("Choose one of the listed options."));
                }
                return Ok(());
            }
            let Some((width, height)) = normalized.split_once('x') else {
                return Err(bad("Enter a size as WIDTHxHEIGHT."));
            };
            let valid_dimension =
                |part: &str| part.parse::<u32>().is_ok_and(|n| (1..=16384).contains(&n));
            if !valid_dimension(width) || !valid_dimension(height) || height.contains('x') {
                return Err(bad("Width and height must be from 1 to 16384."));
            }
        }
        Kind::Text => {
            if value.chars().any(char::is_control) {
                return Err(bad("Text cannot contain control characters."));
            }
        }
    }
    Ok(())
}

/// Accept the multiplication sign in resolution fields and write the shell-friendly `x` form.
pub fn normalise(value: &str) -> String {
    value.replace('×', "x")
}

/// The run.conf text: a header saying the launcher writes it, the launcher keys, then curated values that differ
/// from the default, then advanced lines. Every value is single-quoted for bash (`'` → `'\''`).
pub fn render_run_conf(
    catalog: &Catalog,
    keys: &LauncherKeys<'_>,
    values: &SettingsValues,
) -> String {
    let mut output = String::from(
        "# Written by xmem Launcher. Edit in the launcher: changes here are replaced.\n",
    );
    output.push_str(&format!(
        "GAME={}\n",
        shell_quote(&keys.game.to_string_lossy())
    ));
    output.push_str(&format!(
        "PROTON={}\n",
        shell_quote(&keys.proton.to_string_lossy())
    ));
    for setting in &catalog.setting {
        let Some(value) = values.curated.get(&setting.key) else {
            continue;
        };
        if value == &setting.default || validate(catalog, &setting.key, value, false).is_err() {
            continue;
        }
        let value = if setting.kind == Kind::Resolution {
            normalise(value)
        } else {
            value.clone()
        };
        output.push_str(&format!("{}={}\n", setting.key, shell_quote(&value)));
    }
    for (key, value) in &values.advanced {
        if RESERVED.contains(&key.as_str())
            || catalog.get(key).is_some()
            || validate(catalog, key, value, true).is_err()
        {
            continue;
        }
        output.push_str(&format!("{}={}\n", key, shell_quote(value)));
    }
    output
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Imports assignments without executing shell code or expanding variables.
pub fn import_run_conf_report(catalog: &Catalog, text: &str) -> ImportReport {
    let mut report = ImportReport {
        values: SettingsValues::default(),
        launcher: BTreeMap::new(),
        dropped: Vec::new(),
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let assignment = trimmed.strip_prefix("export ").unwrap_or(trimmed);
        let Some((key, raw_value)) = assignment.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if validate_name(key).is_err() {
            continue;
        }
        let Some(value) = parse_value(raw_value.trim()) else {
            continue;
        };
        if RESERVED.contains(&key) {
            report.launcher.insert(key.to_owned(), value);
        } else if let Some(setting) = catalog.get(key) {
            if validate(catalog, key, &value, false).is_err() {
                report.dropped.push((key.to_owned(), value));
            } else if value != setting.default {
                let value = if setting.kind == Kind::Resolution {
                    normalise(&value)
                } else {
                    value
                };
                report.values.curated.insert(key.to_owned(), value);
            }
        } else if validate(catalog, key, &value, true).is_ok() {
            report.values.advanced.retain(|(old_key, _)| old_key != key);
            report.values.advanced.push((key.to_owned(), value));
        }
    }
    report
}

fn validate_name(key: &str) -> Result<(), Invalid> {
    let mut chars = key.chars();
    if !chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(Invalid::NotAName);
    }
    Ok(())
}

fn parse_value(raw: &str) -> Option<String> {
    if let Some(rest) = raw.strip_prefix('\'') {
        let mut value = String::new();
        let mut chars = rest.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if c == '\'' {
                let tail = &rest[i + 1..];
                if tail.starts_with("\\''") {
                    value.push('\'');
                    for _ in 0..3 {
                        chars.next();
                    }
                } else {
                    return tail_ok(tail).then_some(value);
                }
            } else {
                value.push(c);
            }
        }
        return None;
    }
    if let Some(rest) = raw.strip_prefix('"') {
        let mut value = String::new();
        let mut escaped = false;
        for (i, c) in rest.char_indices() {
            if escaped {
                if c == '"' || c == '\\' {
                    value.push(c);
                } else {
                    value.push('\\');
                    value.push(c);
                }
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                return tail_ok(&rest[i + 1..]).then_some(value);
            } else {
                value.push(c);
            }
        }
        return None;
    }
    let bare = raw
        .split_once(" #")
        .map_or(raw, |(value, _)| value)
        .trim_end();
    Some(bare.to_owned())
}

fn tail_ok(tail: &str) -> bool {
    let tail = tail.trim_start();
    tail.is_empty() || tail.starts_with('#')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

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

    #[test]
    fn validates_each_setting_kind_and_advanced_names() {
        let c = Catalog::builtin().unwrap();
        assert_eq!(
            validate(&c, "NO_SUCH_SETTING", "x", false),
            Err(Invalid::UnknownKey)
        );
        assert!(validate(&c, "VICTORY_FULLSCREEN", "1", false).is_ok());
        assert!(validate(&c, "VICTORY_FULLSCREEN", "yes", false).is_err());
        assert!(validate(&c, "CONSOLE", "series-s", false).is_ok());
        assert!(validate(&c, "CONSOLE", "series-y", false).is_err());
        assert!(validate(&c, "KEEP_FREE", "65536", false).is_ok());
        assert!(validate(&c, "KEEP_FREE", "65537", false).is_err());
        // Only the title's own modes, or native: upstream ignores any other size.
        assert!(validate(&c, "VICTORY_OUTPUT", "1920×1080", false).is_ok());
        assert!(validate(&c, "VICTORY_OUTPUT", "native", false).is_ok());
        assert!(validate(&c, "VICTORY_OUTPUT", "16384×1", false).is_err());
        assert!(validate(&c, "VICTORY_OUTPUT", "3840x2", false).is_err());
        assert_eq!(normalise("1920×1080"), "1920x1080");
        assert!(validate(&c, "VICTORY_OUTPUT", "0x1080", false).is_err());
        assert!(validate(&c, "VICTORY_FULLSCREEN_RES", "", false).is_ok());
        assert!(validate(&c, "VICTORY_OUTPUT", "", false).is_err());
        assert!(validate(&c, "VICTORY_PAD_FOCUS", "0", false).is_ok());
        let text_catalog = Catalog {
            setting: vec![Setting {
                key: "TEXT_SETTING".into(),
                group: Group::Game,
                kind: Kind::Text,
                default: String::new(),
                label: "Text setting".into(),
                help: "A plain text setting.".into(),
                source: "test".into(),
                on: None,
                off: None,
                choices: Vec::new(),
                choice_labels: Vec::new(),
                min: None,
                max: None,
                custom: false,
                needs: None,
            }],
        };
        assert!(validate(&text_catalog, "TEXT_SETTING", "plain text", false).is_ok());
        assert!(validate(&text_catalog, "TEXT_SETTING", "bad\ttext", false).is_err());
        assert!(validate(&c, "SOME_KEY", "ok", true).is_ok());
        assert_eq!(validate(&c, "BAD-NAME", "x", true), Err(Invalid::NotAName));
        assert_eq!(validate(&c, "GAME", "x", true), Err(Invalid::Reserved));
        assert!(matches!(
            validate(&c, "KEEP_FREE", "1", true),
            Err(Invalid::BadValue(_))
        ));
        assert!(validate(&c, "SOME_KEY", "a\nb", true).is_err());
    }

    #[test]
    fn renders_exact_shape_and_bash_round_trips_values() {
        let c = Catalog::builtin().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let run_conf = temp.path().join("run.conf");
        let game = Path::new("/games/O'Brien dump");
        let proton = Path::new("/opt/GE Proton");
        let keys = LauncherKeys { game, proton };
        let mut values = SettingsValues::default();
        values
            .curated
            .insert("VICTORY_OUTPUT".into(), "1920x1080".into());
        values.curated.insert("MUTE".into(), "1".into());
        values
            .curated
            .insert("UNKNOWN_SETTING".into(), "ignored".into());
        values
            .advanced
            .push(("EXTRA_VALUE".into(), "spaces ' $HOME \\ slash".into()));
        values.advanced.push(("WINEPREFIX".into(), "/wrong".into()));
        let rendered = render_run_conf(&c, &keys, &values);
        assert_eq!(
            rendered,
            "# Written by xmem Launcher. Edit in the launcher: changes here are replaced.\n\
GAME='/games/O'\\''Brien dump'\n\
PROTON='/opt/GE Proton'\n\
VICTORY_OUTPUT='1920x1080'\n\
MUTE='1'\n\
EXTRA_VALUE='spaces '\\'' $HOME \\ slash'\n"
        );
        std::fs::write(&run_conf, &rendered).unwrap();
        let output = Command::new("bash")
            .args([
                "-c",
                "set -a; . \"$1\"; env -0",
                "_",
                run_conf.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let env: BTreeMap<String, String> = output
            .stdout
            .split(|b| *b == 0)
            .filter_map(|entry| {
                let separator = entry.iter().position(|b| *b == b'=')?;
                Some((
                    String::from_utf8(entry[..separator].to_vec()).ok()?,
                    String::from_utf8(entry[separator + 1..].to_vec()).ok()?,
                ))
            })
            .collect();
        assert_eq!(env["GAME"], game.to_string_lossy());
        assert_eq!(env["PROTON"], proton.to_string_lossy());
        assert_eq!(env["EXTRA_VALUE"], "spaces ' $HOME \\ slash");
        assert_eq!(env["VICTORY_OUTPUT"], "1920x1080");
        assert_eq!(env["MUTE"], "1");
        assert!(!env.contains_key("WINEPREFIX"));
    }

    #[test]
    fn imports_shell_assignment_subset_and_reports_invalid_curated_values() {
        let c = Catalog::builtin().unwrap();
        let imported = import_run_conf_report(
            &c,
            "\
            # heading\n\
            export GAME='/games/a b' # dump\n\
            PROTON=\"/opt/GE\\\"Proton\\\\x\" # path\n\
            CONSOLE=series-s\n\
            VICTORY_OUTPUT='1920x1080'\n\
            MUTE=1 # on\n\
            EXTRA='literal $HOME'\n\
            OTHER=\"double \\\"quote\\\" and \\\\ slash\"\n\
            WINEPREFIX=/ignored\n\
            KEEP_FREE=999999\n\
            not an assignment\n",
        );
        assert_eq!(imported.launcher["GAME"], "/games/a b");
        assert_eq!(imported.launcher["PROTON"], "/opt/GE\"Proton\\x");
        assert_eq!(imported.launcher["WINEPREFIX"], "/ignored");
        assert_eq!(imported.values.curated["CONSOLE"], "series-s");
        assert_eq!(imported.values.curated["VICTORY_OUTPUT"], "1920x1080");
        assert_eq!(imported.values.curated["MUTE"], "1");
        assert_eq!(
            imported.values.advanced,
            vec![
                ("EXTRA".into(), "literal $HOME".into()),
                ("OTHER".into(), "double \"quote\" and \\ slash".into())
            ]
        );
        assert_eq!(
            imported.dropped,
            vec![("KEEP_FREE".into(), "999999".into())]
        );
    }

    #[test]
    fn import_render_import_is_stable_and_defaults_are_omitted() {
        let c = Catalog::builtin().unwrap();
        let source = "VICTORY_OUTPUT=1920×1080\nVICTORY_FULLSCREEN=0\nCUSTOM=first\nCUSTOM=last\n";
        let imported = import_run_conf_report(&c, source);
        assert_eq!(imported.values.curated["VICTORY_OUTPUT"], "1920x1080");
        assert!(!imported.values.curated.contains_key("VICTORY_FULLSCREEN"));
        assert_eq!(
            imported.values.advanced,
            vec![("CUSTOM".into(), "last".into())]
        );
        let rendered = render_run_conf(
            &c,
            &LauncherKeys {
                game: Path::new("/g"),
                proton: Path::new("/p"),
            },
            &imported.values,
        );
        let again = import_run_conf_report(&c, &rendered);
        assert_eq!(again.values, imported.values);
        assert_eq!(again.launcher["GAME"], "/g");
        assert_eq!(again.launcher["PROTON"], "/p");
    }

    #[test]
    fn catalog_unset_defaults_match_upstream_reads() {
        let c = Catalog::builtin().unwrap();
        assert_eq!(c.get("VICTORY_OUTPUT").unwrap().default, "2560x1440");
        assert_eq!(c.get("VICTORY_FRAME_INTERVAL_MS").unwrap().default, "10");
        assert_eq!(c.get("VICTORY_PAD_FOCUS").unwrap().default, "1");
        assert_eq!(c.get("VICTORY_BVH_HARDWARE").unwrap().default, "1");
        assert_eq!(c.get("VICTORY_BVH_BUILDER").unwrap().default, "1");
        assert_eq!(c.get("KEEP_FREE").unwrap().default, "8192");
    }
}
