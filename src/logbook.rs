//! Logs (task 2E), after Longshot's logbook: the launcher log, one log per job under `launcher/logs/`, and run.sh's
//! own logs in the profile's `state/run/`. "Save all logs" writes one zip the player can attach to a bug report;
//! it never includes game files, saves or the prefix.
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub title: String,
    /// Seconds since the Unix epoch.
    pub modified: i64,
    pub bytes: u64,
}

/// Where a job's log goes: `launcher/logs/<kind>-<UTC time>.log`.
pub fn job_log(paths: &Paths, kind: &str) -> PathBuf {
    let _ = (paths, kind);
    todo!("2E")
}

pub fn list(paths: &Paths) -> Result<Vec<LogFile>> {
    let _ = paths;
    todo!("2E")
}

pub fn save_all(paths: &Paths, to: &Path) -> Result<()> {
    let _ = (paths, to);
    todo!("2E")
}
