//! Desktop integration and the single-instance lock (task 1A), after Longshot's desktop.rs and home/portable.rs.
use std::fs::File;
use std::path::Path;

use anyhow::Result;

use crate::paths::Paths;

/// Held for the launcher's life (`flock` on `launcher/launcher.lock`). A second launcher hands over (raises the
/// first window) and exits.
pub struct InstanceLock {
    pub file: File,
}

pub fn lock(paths: &Paths) -> Result<Option<InstanceLock>> {
    let _ = paths;
    todo!("1A")
}

/// First run's Install: copies the AppImage to the data root, writes
/// `$XDG_DATA_HOME/applications/xmem-launcher.desktop` and its icon.
pub fn install(paths: &Paths, appimage: &Path) -> Result<()> {
    let _ = (paths, appimage);
    todo!("1A")
}

/// First run's Run portable: the `.portable` marker beside the AppImage.
pub fn make_portable(appimage: &Path) -> Result<()> {
    let _ = appimage;
    todo!("1A")
}

pub fn uninstall_entry(paths: &Paths) -> Result<()> {
    let _ = paths;
    todo!("1A")
}
