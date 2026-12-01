//! Protons: the ones Steam and the system have, and launcher-managed GE-Proton downloads (task 1D).
//!
//! GE-Proton releases come from github.com/GloriousEggroll/proton-ge-custom: each has `GE-ProtonX-Y.tar.gz` and a
//! `.sha512sum`. A download is verified before it is unpacked into `data/proton/GE-ProtonX-Y`; the previous one is
//! kept until no profile uses it. Steam's "Proton-GE Latest"-style folders carry the real version in their `version`
//! file (`<timestamp> GE-ProtonX-Y`), not in the folder name.
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::events::EventSink;
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;

/// The oldest GE-Proton with the view-tree wineserver fixes VIctory needs. Older ones, and non-GE Protons, run with
/// a warning.
pub const MIN_GE: GeVersion = GeVersion {
    major: 11,
    minor: 15,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeVersion {
    pub major: u32,
    pub minor: u32,
}

impl GeVersion {
    /// `GE-Proton11-15` (also inside a `version` file line, after the timestamp).
    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.trim().rsplit(' ').next()?.strip_prefix("GE-Proton")?;
        let (major, minor) = rest.split_once('-')?;
        Some(Self {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    pub fn name(&self) -> String {
        format!("GE-Proton{}-{}", self.major, self.minor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtonOrigin {
    /// Downloaded by the launcher into `data/proton/`.
    Managed,
    /// `~/.local/share/Steam/compatibilitytools.d`, `/usr/share/steam/compatibilitytools.d`.
    CompatTool,
    /// Valve's Protons under `steamapps/common`.
    SteamApp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonInstall {
    pub name: String,
    pub path: PathBuf,
    pub origin: ProtonOrigin,
    /// `None`: not a GE-Proton (or its version is unreadable).
    pub ge: Option<GeVersion>,
}

impl ProtonInstall {
    /// Below MIN_GE or not GE.
    pub fn warns(&self) -> bool {
        self.ge.is_none_or(|v| v < MIN_GE)
    }
}

/// `true` when `dir` is a usable Proton (`files/bin/wine` is executable), as env.sh checks.
pub fn is_proton(dir: &Path) -> bool {
    dir.join("files/bin/wine").is_file()
}

/// Every Proton found: managed ones first, newest first, then compat tools and Steam's. `home` is `$HOME`.
pub fn detect(paths: &Paths, home: &Path) -> Vec<ProtonInstall> {
    let _ = (paths, home);
    todo!("1D")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeRelease {
    pub version: GeVersion,
    pub tarball_url: String,
    pub sha512_url: String,
    pub bytes: u64,
}

/// The newest GE-Proton release (GitHub API, unauthenticated, ETag-cached under the cache root).
pub fn latest_release(paths: &Paths) -> Result<GeRelease> {
    let _ = paths;
    todo!("1D")
}

/// Downloads, verifies and unpacks a release into `data/proton/`, sending Progress events. Resumes a partial
/// download; never leaves a half-unpacked folder under its final name.
pub fn install(
    paths: &Paths,
    release: &GeRelease,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<ProtonInstall> {
    let _ = (paths, release, job, sink, cancel);
    todo!("1D")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ge_versions() {
        assert_eq!(GeVersion::parse("GE-Proton11-15"), Some(MIN_GE));
        assert_eq!(
            GeVersion::parse("1764500000 GE-Proton12-2\n").map(|v| v.name()),
            Some("GE-Proton12-2".into())
        );
        assert!(GeVersion::parse("GE-Proton11-9").unwrap() < MIN_GE);
        assert!(GeVersion::parse("GE-Proton11-16").unwrap() > MIN_GE);
        assert_eq!(GeVersion::parse("Proton 9.0"), None);
        assert_eq!(GeVersion::parse("proton-cachyos-slr"), None);
    }
}
