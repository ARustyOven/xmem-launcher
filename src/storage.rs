//! Storage sizes and cleanup (task 2E): shader caches per profile, `source/deps` (rebuilt on the next build),
//! `source/target`, Protons no profile uses, downloads. Never the prefix, saves or backups.
use std::path::PathBuf;

use anyhow::Result;

use crate::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    pub label: String,
    pub path: PathBuf,
    pub bytes: u64,
    /// Whether Clean up may remove it.
    pub removable: bool,
}

pub fn usage(paths: &Paths) -> Result<Vec<Usage>> {
    let _ = paths;
    todo!("2E")
}

pub fn clean(paths: &Paths, items: &[Usage]) -> Result<u64> {
    let _ = (paths, items);
    todo!("2E")
}
