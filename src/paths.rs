//! Where the launcher keeps everything (docs/launcher/WORKPLAN.md §2.1).
//!
//! Wave 0 resolves installed-mode roots from XDG and `XMEM_LAUNCHER_HOME`. Task 1A adds portable mode (a `.portable`
//! marker beside the AppImage, `XmemLauncher/{data,cache}`), install-to-`$XDG_DATA_HOME`, and custom data/cache
//! folders from prefs. Every other module asks `Paths` and never builds these paths itself.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::profiles::ProfileId;

/// Overrides both roots (`$XMEM_LAUNCHER_HOME/data`, `$XMEM_LAUNCHER_HOME/cache`): tests and a second launcher home.
/// Not `VICTORY_*`: run.sh clears every `VICTORY_*` variable, and that namespace belongs to the emulator.
pub const HOME_ENV: &str = "XMEM_LAUNCHER_HOME";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    /// AppImage installed under the data root, XDG folders.
    Installed,
    /// Everything beside the AppImage (`.portable` marker).
    Portable,
    /// `cargo run`, or `XMEM_LAUNCHER_HOME` set.
    Development,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub data: PathBuf,
    pub cache: PathBuf,
    pub mode: InstallMode,
}

impl Paths {
    pub fn new(data: PathBuf, cache: PathBuf, mode: InstallMode) -> Self {
        Self { data, cache, mode }
    }

    /// Launcher settings, logs, lock, build record.
    pub fn launcher(&self) -> PathBuf {
        self.data.join("launcher")
    }
    pub fn prefs_file(&self) -> PathBuf {
        self.launcher().join("launcher-settings.json")
    }
    pub fn logs(&self) -> PathBuf {
        self.launcher().join("logs")
    }
    pub fn lock_file(&self) -> PathBuf {
        self.launcher().join("launcher.lock")
    }
    /// What was last built in `source/` (builder::BuildRecord).
    pub fn build_record(&self) -> PathBuf {
        self.launcher().join("build.json")
    }
    /// The single rolling checkout of upstream.
    pub fn source(&self) -> PathBuf {
        self.data.join("source")
    }
    /// `source/run.conf`, written from the active profile before every script call.
    pub fn run_conf(&self) -> PathBuf {
        self.source().join("run.conf")
    }
    /// `source/local`: a symlink to the active profile's state folder.
    pub fn state_link(&self) -> PathBuf {
        self.source().join("local")
    }
    /// Launcher-downloaded Protons, one folder each.
    pub fn protons(&self) -> PathBuf {
        self.data.join("proton")
    }
    pub fn profiles(&self) -> PathBuf {
        self.data.join("profiles")
    }
    pub fn profile(&self, id: &ProfileId) -> ProfilePaths {
        ProfilePaths {
            root: self.profiles().join(id.as_str()),
        }
    }
    pub fn backups(&self) -> PathBuf {
        self.data.join("save-backups")
    }
    /// Downloads in progress and verified archives.
    pub fn downloads(&self) -> PathBuf {
        self.cache.join("downloads")
    }
    /// Wave 5's packed toolchains.
    pub fn toolchains(&self) -> PathBuf {
        self.cache.join("toolchains")
    }
}

/// One profile's folder. `state()` is what run.sh calls `$state` once `source/local` points at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    pub root: PathBuf,
}

impl ProfilePaths {
    pub fn json(&self) -> PathBuf {
        self.root.join("profile.json")
    }
    pub fn state(&self) -> PathBuf {
        self.root.join("state")
    }
    /// The Proton prefix (env.sh: `WINEPREFIX=$state/prefix`).
    pub fn prefix(&self) -> PathBuf {
        self.state().join("prefix")
    }
    /// The game's data dir, where its saves go (run.sh: `VICTORY_DATA_DIR=$state/data`).
    pub fn game_data(&self) -> PathBuf {
        self.state().join("data")
    }
    pub fn game_cache(&self) -> PathBuf {
        self.state().join("cache")
    }
    pub fn mesa_cache(&self) -> PathBuf {
        self.state().join("mesa-cache")
    }
    pub fn vkd3d_cache(&self) -> PathBuf {
        self.state().join("vkd3d-cache")
    }
    /// run.sh's own logs (`$state/run/<mode>-<time>.log`).
    pub fn run_logs(&self) -> PathBuf {
        self.state().join("run")
    }
}

/// The roots for this process. `env` reads an environment variable (std::env::var_os in production).
pub fn resolve(env: &dyn Fn(&str) -> Option<OsString>) -> Result<Paths> {
    let absolute = |name: &str| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
    if let Some(home) = absolute(HOME_ENV) {
        return Ok(Paths::new(
            home.join("data"),
            home.join("cache"),
            InstallMode::Development,
        ));
    }
    let Some(home) = absolute("HOME") else {
        bail!("HOME is not set to an absolute path");
    };
    let data = absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
    let cache = absolute("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"));
    Ok(Paths::new(
        data.join("xmem-launcher"),
        cache.join("xmem-launcher"),
        InstallMode::Installed,
    ))
}

/// The roots for this process, from the real environment.
pub fn current() -> Result<Paths> {
    resolve(&|name| std::env::var_os(name))
}

/// `true` when `path` is inside `root` (both as given; no symlinks resolved).
pub fn is_within(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn xdg_defaults_and_overrides() {
        let p = resolve(&env(&[("HOME", "/home/u")])).unwrap();
        assert_eq!(p.data, PathBuf::from("/home/u/.local/share/xmem-launcher"));
        assert_eq!(p.cache, PathBuf::from("/home/u/.cache/xmem-launcher"));
        let p = resolve(&env(&[
            ("HOME", "/home/u"),
            ("XDG_DATA_HOME", "/d"),
            ("XDG_CACHE_HOME", "rel"),
        ]))
        .unwrap();
        assert_eq!(p.data, PathBuf::from("/d/xmem-launcher"));
        assert_eq!(
            p.cache,
            PathBuf::from("/home/u/.cache/xmem-launcher"),
            "relative XDG values are ignored"
        );
        let p = resolve(&env(&[("HOME", "/home/u"), (HOME_ENV, "/t")])).unwrap();
        assert_eq!(
            (p.data, p.mode),
            (PathBuf::from("/t/data"), InstallMode::Development)
        );
        assert!(resolve(&env(&[])).is_err());
    }

    #[test]
    fn profile_layout_matches_run_sh() {
        let p = Paths::new("/d".into(), "/c".into(), InstallMode::Development);
        let pp = p.profile(&ProfileId::default_id());
        assert_eq!(
            pp.prefix(),
            PathBuf::from("/d/profiles/default/state/prefix")
        );
        assert_eq!(
            pp.game_data(),
            PathBuf::from("/d/profiles/default/state/data")
        );
        assert_eq!(p.state_link(), PathBuf::from("/d/source/local"));
    }
}
