//! Add one non-Steam tile per profile to every local Steam account.
//!
//! The binary VDF reader/writer is ported in shape from Longshot Launcher's
//! `src/game/steam/vdf.rs` and `src/game/steam/library.rs` (GPL-3.0-or-later).
mod vdf;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::paths::{self, Paths};
use crate::profiles::{Profile, ProfileId, ProfileStore};

const BACKUP: &str = "shortcuts.vdf.bak-xmem";

/// Whether the profile already has a tile in any discovered Steam account.
pub fn is_added(profile: &ProfileId) -> Result<bool> {
    let paths = resolve_paths()?;
    let profile = ProfileStore { paths: &paths }.load(profile)?;
    is_added_in(&SteamRoots::discover()?.0, &profile.id)
}

/// Add or update the profile tile for every Steam user. Steam reads these files at startup.
pub fn add(profile: &ProfileId) -> Result<()> {
    let paths = resolve_paths()?;
    let profile = ProfileStore { paths: &paths }.load(profile)?;
    // The latest link when there is one, so updates and rollbacks never leave the tile behind.
    let exe = appimage_path(
        crate::update::files::running().map(|p| crate::update::files::launch_path(&p)),
    )?;
    let found = add_in(&SteamRoots::discover()?.0, &profile, &exe)?;
    ensure!(found, "No Steam userdata folders were found.");
    if steam_running_for_uid(unsafe { libc::geteuid() }) {
        eprintln!("Steam shortcut added. Close and restart Steam for it to appear.");
    }
    Ok(())
}

/// At start-up: our tiles that start a release-named AppImage or a missing one beside `launch` start `launch`
/// instead (the latest link). Steam rereads shortcuts when it starts.
pub fn follow(launch: &Path) -> Result<()> {
    follow_in(&SteamRoots::discover()?.0, launch)
}

fn follow_in(roots: &[PathBuf], launch: &Path) -> Result<()> {
    for root in roots {
        for path in account_files(root) {
            if let Some(mut file) = vdf::read(&path)?
                && file.follow(launch)?
            {
                file.write(&path)?;
            }
        }
    }
    Ok(())
}

/// Remove the profile tile from every Steam account.
pub fn remove(profile: &ProfileId) -> Result<()> {
    let paths = resolve_paths()?;
    let profile = ProfileStore { paths: &paths }.load(profile)?;
    remove_in(&SteamRoots::discover()?.0, &profile.id)?;
    if steam_running_for_uid(unsafe { libc::geteuid() }) {
        eprintln!("Steam shortcut removed. Close and restart Steam for the change to appear.");
    }
    Ok(())
}

fn resolve_paths() -> Result<Paths> {
    paths::resolve(&|name| std::env::var_os(name))
}

#[derive(Clone, Debug)]
struct SteamRoots(Vec<PathBuf>);

impl SteamRoots {
    fn discover() -> Result<Self> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME is not set")?;
        Ok(Self::deduplicated([
            home.join(".local/share/Steam"),
            home.join(".steam/steam"),
        ]))
    }

    fn deduplicated(roots: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut canonical = Vec::new();
        let mut result = Vec::new();
        for root in roots {
            let Ok(key) = fs::canonicalize(&root) else {
                continue;
            };
            if !canonical.contains(&key) {
                canonical.push(key);
                result.push(root);
            }
        }
        Self(result)
    }
}

fn account_files(root: &Path) -> Vec<PathBuf> {
    let mut users = fs::read_dir(root.join("userdata"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
        .map(|entry| entry.path().join("config/shortcuts.vdf"))
        .collect::<Vec<_>>();
    users.sort();
    users
}

fn is_added_in(roots: &[PathBuf], id: &ProfileId) -> Result<bool> {
    for root in roots {
        for path in account_files(root) {
            if vdf::read(&path)?.is_some_and(|file| file.contains(id)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn add_in(roots: &[PathBuf], profile: &Profile, appimage: &Path) -> Result<bool> {
    let mut found = false;
    for root in roots {
        for path in account_files(root) {
            found = true;
            let mut file = vdf::read(&path)?.unwrap_or_default();
            file.upsert(profile, appimage)?;
            file.write(&path)?;
        }
    }
    Ok(found)
}

fn remove_in(roots: &[PathBuf], id: &ProfileId) -> Result<()> {
    for root in roots {
        for path in account_files(root) {
            if let Some(mut file) = vdf::read(&path)?
                && file.remove(id)
            {
                file.write(&path)?;
            }
        }
    }
    Ok(())
}

fn appimage_path(path: Option<PathBuf>) -> Result<PathBuf> {
    let path = path.context("Add to Steam requires running xmem Launcher from an AppImage.")?;
    ensure!(path.is_absolute(), "APPIMAGE must be an absolute path.");
    ensure!(
        path.is_file(),
        "The APPIMAGE path does not exist or is not a file."
    );
    Ok(path)
}

/// Steam's non-Steam shortcut id: CRC-32 of Exe followed by AppName, high bit set.
fn app_id(exe: &str, name: &str) -> u32 {
    let mut crc = !0u32;
    for byte in exe.bytes().chain(name.bytes()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc | 0x8000_0000
}

fn steam_running_for_uid(uid: u32) -> bool {
    let Ok(entries) = fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let base = entry.path();
        let Ok(metadata) = fs::metadata(&base) else {
            return false;
        };
        if metadata.uid() != uid {
            return false;
        }
        fs::read(base.join("comm"))
            .ok()
            .is_some_and(|comm| comm.trim_ascii() == b"steam")
    })
}

use std::os::unix::fs::MetadataExt;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn app_id_matches_steam_crc_example() {
        assert_eq!(app_id("\"/usr/bin/steam\"", "xmem Launcher"), 0xdbc5_f1b2);
    }

    #[test]
    fn appimage_is_required_and_must_be_an_existing_absolute_file() {
        assert!(
            appimage_path(None)
                .unwrap_err()
                .to_string()
                .contains("AppImage")
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("launcher.AppImage");
        fs::write(&path, b"fixture").unwrap();
        assert_eq!(appimage_path(Some(path.clone())).unwrap(), path);
        assert!(appimage_path(Some(PathBuf::from("relative"))).is_err());
    }

    #[test]
    fn roots_dedupe_symlink_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Steam");
        fs::create_dir(&root).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert_eq!(SteamRoots::deduplicated([root, alias]).0.len(), 1);
    }

    #[test]
    fn add_remove_are_idempotent_across_two_users_and_backup_once() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Steam");
        for id in ["1", "2"] {
            fs::create_dir_all(root.join(format!("userdata/{id}/config"))).unwrap();
            fs::write(
                root.join(format!("userdata/{id}/config/shortcuts.vdf")),
                fixture(),
            )
            .unwrap();
        }
        let image = temp.path().join("xmem.AppImage");
        fs::write(&image, b"appimage").unwrap();
        let profile = Profile::new(ProfileId::default_id(), "Player 1");
        assert!(!is_added_in(std::slice::from_ref(&root), &profile.id).unwrap());
        assert!(add_in(std::slice::from_ref(&root), &profile, &image).unwrap());
        assert!(add_in(std::slice::from_ref(&root), &profile, &image).unwrap());
        assert!(is_added_in(std::slice::from_ref(&root), &profile.id).unwrap());
        for id in ["1", "2"] {
            let path = root.join(format!("userdata/{id}/config/shortcuts.vdf"));
            assert!(vdf::read(&path).unwrap().unwrap().contains(&profile.id));
            let backup = path.with_file_name(BACKUP);
            assert!(backup.is_file());
            let original = fs::read(&backup).unwrap();
            assert_eq!(fs::read(backup).unwrap(), original);
        }
        remove_in(std::slice::from_ref(&root), &profile.id).unwrap();
        remove_in(std::slice::from_ref(&root), &profile.id).unwrap();
        assert!(!is_added_in(std::slice::from_ref(&root), &profile.id).unwrap());
    }

    #[test]
    fn tiles_follow_the_latest_link_and_keep_their_app_id() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Steam");
        fs::create_dir_all(root.join("userdata/1/config")).unwrap();
        let shortcuts = root.join("userdata/1/config/shortcuts.vdf");
        fs::write(&shortcuts, fixture()).unwrap();
        let games = temp.path().join("Games");
        fs::create_dir(&games).unwrap();
        let versioned = games.join("xmem-launcher-v0.1.1-x86_64.AppImage");
        fs::write(&versioned, b"0.1.1").unwrap();
        let profile = Profile::new(ProfileId::default_id(), "Player 1");
        add_in(std::slice::from_ref(&root), &profile, &versioned).unwrap();
        let app_id = |file: &vdf::File| file.tile_field(&profile.id, b"appid");
        let before = app_id(&vdf::read(&shortcuts).unwrap().unwrap());
        let link = games.join(crate::update::files::LATEST_LINK);
        std::os::unix::fs::symlink("xmem-launcher-v0.1.1-x86_64.AppImage", &link).unwrap();
        follow_in(std::slice::from_ref(&root), &link).unwrap();
        let file = vdf::read(&shortcuts).unwrap().unwrap();
        assert_eq!(
            file.tile_field(&profile.id, b"Exe"),
            Some(format!("\"{}\"", link.display()).into_bytes())
        );
        assert_eq!(app_id(&file), before);
        // Following again changes nothing; another folder's tile is left alone.
        let mut again = file.clone();
        assert!(!again.follow(&link).unwrap());
        let elsewhere = temp.path().join("Other/xmem-launcher-latest.AppImage");
        assert!(!again.follow(&elsewhere).unwrap_or(false));
    }

    fn fixture() -> Vec<u8> {
        vdf::dump_fixture()
    }

    #[test]
    fn steam_root_injection_is_filesystem_only() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("userdata/42/config")).unwrap();
        assert_eq!(account_files(temp.path()).len(), 1);
    }
}
