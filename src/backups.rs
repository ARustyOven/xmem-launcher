//! Backups of a profile's prefix and save data (task 1E). Ported in spirit from Longshot's players/archive.rs.
//!
//! A backup is `save-backups/<profile>/<UTC time>-<kind>.tar` (compression is the task's choice, from the allowed
//! dependencies), with a small JSON beside it. Restoring stages the copy, checks it, then swaps the folder in, keeping
//! the replaced one until the swap is done.
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::events::EventSink;
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;
use crate::profiles::ProfileId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupKind {
    /// `state/prefix` and `state/data`.
    Full,
    /// `state/data` only (the saves).
    Saves,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub profile: ProfileId,
    pub kind: BackupKind,
    /// Seconds since the Unix epoch.
    pub created: i64,
    pub bytes: u64,
    pub path: PathBuf,
}

pub fn create(
    paths: &Paths,
    profile: &ProfileId,
    kind: BackupKind,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Backup> {
    let _ = (paths, profile, kind, job, sink, cancel);
    todo!("1E")
}

pub fn list(paths: &Paths, profile: &ProfileId) -> Result<Vec<Backup>> {
    let _ = (paths, profile);
    todo!("1E")
}

/// The caller makes sure the profile's game is not running.
pub fn restore(
    paths: &Paths,
    backup: &Backup,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<()> {
    let _ = (paths, backup, job, sink, cancel);
    todo!("1E")
}

/// Copies a backup out to a file the player chose.
pub fn export(backup: &Backup, to: &std::path::Path) -> Result<()> {
    let _ = (backup, to);
    todo!("1E")
}

/// Checks an exported backup (regular files and folders only, no links, no path outside its root) and adds it to
/// the profile's backups. Restoring it is a separate step.
pub fn import(paths: &Paths, profile: &ProfileId, from: &std::path::Path) -> Result<Backup> {
    let _ = (paths, profile, from);
    todo!("1E")
}
