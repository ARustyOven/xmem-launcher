//! The launcher's own updates (task 3A), after Longshot's update.rs and update/{linux,releases}.rs.
//!
//! Releases are GitHub Releases on the fork: `vX.Y.Z` (stable) and `nightly-<n>-<sha8>` (nightly), each with the
//! AppImage, `SHA256SUMS` and `SHA256SUMS.sig` (ECDSA P-256, key in assets/keys/). The AppImage is staged as
//! `<name>.new`, run with `--self-check`, swapped in, and the old one kept as `<name>.old` for `--rollback`.
use anyhow::Result;

use crate::prefs::Channel;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub channel: Channel,
    /// Markdown release notes.
    pub notes: String,
    pub appimage_url: String,
    pub sums_url: String,
    pub signature_url: String,
}

/// The newest release on `channel` newer than this launcher, if any.
pub fn check(channel: Channel) -> Result<Option<Release>> {
    let _ = channel;
    todo!("3A")
}

/// Download, verify, self-check, swap, restart.
pub fn install(release: &Release) -> Result<()> {
    let _ = release;
    todo!("3A")
}

/// `--rollback`.
pub fn rollback() -> Result<()> {
    todo!("3A")
}
