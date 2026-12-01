//! Where the launcher's AppImage lives, and how an update or a rollback moves it.
//!
//! Two layouts:
//! - **Release-named** (a downloaded `xmem-launcher-v0.1.2-x86_64.AppImage`): every version keeps its release's
//!   name, and `xmem-launcher-latest.AppImage` beside them is a symlink to the one in use. Steam tiles start the
//!   link, so an update or a rollback only moves the link. The version an update came from stays as it is (the
//!   rollback); older ones are removed.
//! - **Fixed name** (the installed `xmem-launcher.AppImage`, or any other name): updated in place, the previous
//!   image kept as `<name>.old`.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};

use super::parse_tag;
use crate::prefs::Channel;

/// The symlink to the release-named AppImage in use.
pub const LATEST_LINK: &str = "xmem-launcher-latest.AppImage";

/// A release's AppImage file name, as published and as kept on disk.
pub fn release_file_name(tag: &str) -> String {
    format!("xmem-launcher-{tag}-x86_64.AppImage")
}

/// The tag in a release-named AppImage (`xmem-launcher-v0.1.1-x86_64.AppImage`), if `name` is one.
pub fn release_tag_of(name: &str) -> Option<&str> {
    let tag = name
        .strip_prefix("xmem-launcher-")?
        .strip_suffix("-x86_64.AppImage")?;
    order(tag).is_some().then_some(tag)
}

/// Comparable within a channel: (nightly, version).
fn order(tag: &str) -> Option<(bool, (u64, u64, u64))> {
    parse_tag(tag, Channel::Stable)
        .map(|v| (false, v))
        .or_else(|| parse_tag(tag, Channel::Nightly).map(|v| (true, v)))
}

fn tag_of_path(path: &Path) -> Option<&str> {
    path.file_name()?.to_str().and_then(release_tag_of)
}

fn is_release_named(path: &Path) -> bool {
    tag_of_path(path).is_some()
}

fn name_of(path: &Path) -> Result<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .context("AppImage file name is not valid UTF-8")
}

/// The tag this build was released as, when its file name can be known: a nightly's name holds a commit this
/// build does not know.
fn own_tag() -> Option<String> {
    option_env!("XMEM_LAUNCHER_NIGHTLY")
        .is_none()
        .then(|| format!("v{}", env!("CARGO_PKG_VERSION")))
}

/// Release-named AppImages in `dir` (not `.old` leftovers, not the link), with their tags.
fn releases_in(dir: &Path) -> Vec<(PathBuf, String)> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let tag = tag_of_path(&path)?.to_owned();
            entry
                .file_type()
                .is_ok_and(|kind| kind.is_file())
                .then_some((path, tag))
        })
        .collect()
}

/// Release-named `.old` files an update before the link kept.
fn release_named_old(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".old"))
                .and_then(release_tag_of)
                .is_some()
                && path.is_file()
        })
        .collect()
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn occupied(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Points `dir/xmem-launcher-latest.AppImage` at `name` (a file in `dir`, linked relatively so the folder can move),
/// replacing an older link atomically. A real file by that name is never replaced.
fn point_latest(dir: &Path, name: &str) -> Result<()> {
    let link = dir.join(LATEST_LINK);
    ensure!(
        !occupied(&link) || is_symlink(&link),
        "{} is a file, not the launcher's link; it was left as it is",
        link.display()
    );
    let staging = dir.join(format!(".{LATEST_LINK}.{}", std::process::id()));
    let _ = fs::remove_file(&staging);
    std::os::unix::fs::symlink(name, &staging).context("make the latest link")?;
    fs::rename(&staging, &link).context("move the latest link")
}

/// The running AppImage's real path once `tidy` has run (it may rename it), else `$APPIMAGE` resolved.
pub fn running() -> Option<PathBuf> {
    if let Some(path) = RUNNING.get() {
        return Some(path.clone());
    }
    let appimage = PathBuf::from(std::env::var_os("APPIMAGE")?);
    appimage.is_absolute().then_some(())?;
    Some(fs::canonicalize(&appimage).unwrap_or(appimage))
}

static RUNNING: OnceLock<PathBuf> = OnceLock::new();

/// At start-up, for a release-named AppImage: names it after the version it holds (an update before the link
/// kept the old name), gives a release-named `.old` its own name back, and makes the latest link when there is
/// none or it leads nowhere. Returns the AppImage's path afterwards, which `running` reports from then on.
pub fn tidy(current: &Path) -> Result<PathBuf> {
    let current = tidy_with(current, own_tag().as_deref())?;
    let _ = RUNNING.set(current.clone());
    Ok(current)
}

fn tidy_with(current: &Path, own: Option<&str>) -> Result<PathBuf> {
    if !is_release_named(current) {
        return Ok(current.to_path_buf());
    }
    let dir = current.parent().context("AppImage path has no folder")?;
    let mut current = current.to_path_buf();
    if let Some(own) = own {
        let right = dir.join(release_file_name(own));
        if right != current && !occupied(&right) {
            fs::rename(&current, &right).context("name the AppImage after its version")?;
            current = right;
        }
    }
    for old in release_named_old(dir) {
        let plain = old.with_extension("");
        if !occupied(&plain) {
            fs::rename(&old, &plain).context("give the previous AppImage its name back")?;
        }
    }
    let link = dir.join(LATEST_LINK);
    if !occupied(&link) || (is_symlink(&link) && !link.exists()) {
        point_latest(dir, name_of(&current)?)?;
    }
    Ok(current)
}

/// What shortcuts should start: the latest link when it leads to `current`, else `current` itself.
pub fn launch_path(current: &Path) -> PathBuf {
    let Some(dir) = current.parent() else {
        return current.to_path_buf();
    };
    let link = dir.join(LATEST_LINK);
    let same = |a: &Path, b: &Path| fs::canonicalize(a).ok() == fs::canonicalize(b).ok();
    if is_symlink(&link) && same(&link, current) {
        link
    } else {
        current.to_path_buf()
    }
}

/// Where an update to `tag` is written: beside a release-named AppImage, under the new release's name; otherwise
/// over `current` itself.
pub(super) fn update_target(current: &Path, tag: &str) -> PathBuf {
    if is_release_named(current) {
        let target = current.with_file_name(release_file_name(tag));
        if target != current {
            return target;
        }
    }
    current.to_path_buf()
}

/// After an update wrote a release-named `target` beside `previous` (the AppImage it came from): moves the link,
/// keeps `previous` for a rollback, and removes older versions of the same channel and any `.old` leftovers.
pub(super) fn after_update(previous: &Path, target: &Path) -> Result<()> {
    let dir = target.parent().context("AppImage path has no folder")?;
    point_latest(dir, name_of(target)?)?;
    let kept = tag_of_path(previous).and_then(order);
    for (path, tag) in releases_in(dir) {
        if path == previous || path == target {
            continue;
        }
        let older = match (order(&tag), kept) {
            (Some((nightly, version)), Some((kept_nightly, kept_version))) => {
                nightly == kept_nightly && version < kept_version
            }
            _ => false,
        };
        if older {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    for old in release_named_old(dir) {
        fs::remove_file(&old).with_context(|| format!("remove {}", old.display()))?;
    }
    Ok(())
}

/// The AppImage a rollback returns to: beside a release-named one, the newest older version of its channel;
/// otherwise `<current>.old`.
pub fn rollback_image(current: &Path) -> Option<PathBuf> {
    if let Some(tag) = tag_of_path(current) {
        let (nightly, version) = order(tag)?;
        return releases_in(current.parent()?)
            .into_iter()
            .filter_map(|(path, tag)| {
                let (other_nightly, other) = order(&tag)?;
                (other_nightly == nightly && other < version).then_some((other, path))
            })
            .max()
            .map(|(_, path)| path);
    }
    let old = PathBuf::from(format!("{}.old", current.display()));
    old.is_file().then_some(old)
}

/// Returns to the previous version and says which AppImage to start. Release-named: the link moves to it and
/// nothing is renamed. Fixed name: `<name>.old` takes the name, the current image is kept as `<name>.new`.
pub(super) fn rollback(current: &Path) -> Result<PathBuf> {
    let previous =
        rollback_image(current).context("No previous AppImage is available for rollback.")?;
    let dir = current.parent().context("AppImage path has no folder")?;
    if is_release_named(current) {
        point_latest(dir, name_of(&previous)?)?;
        return Ok(previous);
    }
    let name = name_of(current)?;
    let _lock = super::Lock::acquire(&dir.join(format!("{name}.update-lock")))?;
    let kept = dir.join(format!("{name}.new"));
    if current.exists() {
        if kept.exists() {
            fs::remove_file(&kept)?;
        }
        fs::rename(current, &kept).context("keep current AppImage as .new")?;
    }
    if let Err(error) = fs::rename(&previous, current) {
        if kept.exists() {
            let _ = fs::rename(&kept, current);
        }
        return Err(error).context("restore previous AppImage");
    }
    Ok(current.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, body).unwrap();
        path
    }

    fn link_target(dir: &Path) -> String {
        fs::read_link(dir.join(LATEST_LINK))
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn release_names_are_recognised() {
        assert_eq!(
            release_tag_of("xmem-launcher-v0.1.2-x86_64.AppImage"),
            Some("v0.1.2")
        );
        assert_eq!(
            release_tag_of("xmem-launcher-nightly-12-abcdef12-x86_64.AppImage"),
            Some("nightly-12-abcdef12")
        );
        for other in [
            LATEST_LINK,
            "xmem-launcher.AppImage",
            "xmem-launcher-v0.1-x86_64.AppImage",
            "xmem-launcher-v0.1.2-x86_64.AppImage.old",
        ] {
            assert_eq!(release_tag_of(other), None, "{other}");
        }
    }

    #[test]
    fn an_update_lands_beside_the_old_version_and_moves_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let older = file(dir.path(), "xmem-launcher-v0.1.0-x86_64.AppImage", "0.1.0");
        let previous = file(dir.path(), "xmem-launcher-v0.1.1-x86_64.AppImage", "0.1.1");
        let leftover = file(dir.path(), "xmem-launcher-v0.0.9-x86_64.AppImage.old", "x");
        let nightly = file(
            dir.path(),
            "xmem-launcher-nightly-3-abcdef12-x86_64.AppImage",
            "n",
        );
        let target = update_target(&previous, "v0.1.2");
        assert_eq!(
            target,
            dir.path().join("xmem-launcher-v0.1.2-x86_64.AppImage")
        );
        fs::write(&target, "0.1.2").unwrap();
        after_update(&previous, &target).unwrap();
        assert_eq!(
            link_target(dir.path()),
            "xmem-launcher-v0.1.2-x86_64.AppImage"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(LATEST_LINK)).unwrap(),
            "0.1.2"
        );
        assert!(
            previous.exists(),
            "the version updated from is the rollback"
        );
        assert!(!older.exists() && !leftover.exists());
        assert!(nightly.exists(), "another channel is left alone");
        assert_eq!(launch_path(&target), dir.path().join(LATEST_LINK));

        // A fixed name is updated in place.
        let installed = dir.path().join("xmem-launcher.AppImage");
        assert_eq!(update_target(&installed, "v0.1.2"), installed);
    }

    #[test]
    fn rollback_moves_the_link_back_and_forward_again() {
        let dir = tempfile::tempdir().unwrap();
        let previous = file(dir.path(), "xmem-launcher-v0.1.1-x86_64.AppImage", "0.1.1");
        let current = file(dir.path(), "xmem-launcher-v0.1.2-x86_64.AppImage", "0.1.2");
        point_latest(dir.path(), "xmem-launcher-v0.1.2-x86_64.AppImage").unwrap();
        assert_eq!(rollback_image(&current), Some(previous.clone()));
        assert_eq!(rollback(&current).unwrap(), previous);
        assert_eq!(
            link_target(dir.path()),
            "xmem-launcher-v0.1.1-x86_64.AppImage"
        );
        assert!(current.exists(), "nothing is deleted by a rollback");
        assert_eq!(rollback_image(&previous), None);
    }

    #[test]
    fn fixed_name_rollback_restores_old_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let current = file(dir.path(), "xmem-launcher.AppImage", "new");
        assert_eq!(rollback_image(&current), None);
        file(dir.path(), "xmem-launcher.AppImage.old", "previous");
        assert_eq!(rollback(&current).unwrap(), current);
        assert_eq!(fs::read_to_string(&current).unwrap(), "previous");
        assert_eq!(
            fs::read_to_string(dir.path().join("xmem-launcher.AppImage.new")).unwrap(),
            "new"
        );
    }

    #[test]
    fn tidy_fixes_names_an_in_place_update_left_and_makes_the_link() {
        // An update before the link: the file named v0.1.1 holds 0.1.2, the real 0.1.1 is `.old`.
        let dir = tempfile::tempdir().unwrap();
        let misnamed = file(dir.path(), "xmem-launcher-v0.1.1-x86_64.AppImage", "0.1.2");
        file(
            dir.path(),
            "xmem-launcher-v0.1.1-x86_64.AppImage.old",
            "0.1.1",
        );
        let current = tidy_with(&misnamed, Some("v0.1.2")).unwrap();
        assert_eq!(
            current,
            dir.path().join("xmem-launcher-v0.1.2-x86_64.AppImage")
        );
        assert_eq!(fs::read_to_string(&current).unwrap(), "0.1.2");
        assert_eq!(fs::read_to_string(&misnamed).unwrap(), "0.1.1");
        assert_eq!(
            link_target(dir.path()),
            "xmem-launcher-v0.1.2-x86_64.AppImage"
        );
        assert_eq!(rollback_image(&current), Some(misnamed));

        // Run again: nothing moves.
        assert_eq!(tidy_with(&current, Some("v0.1.2")).unwrap(), current);
    }

    #[test]
    fn tidy_leaves_a_link_to_another_version_and_never_replaces_a_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let newer = file(dir.path(), "xmem-launcher-v0.1.3-x86_64.AppImage", "0.1.3");
        let older = file(dir.path(), "xmem-launcher-v0.1.2-x86_64.AppImage", "0.1.2");
        point_latest(dir.path(), "xmem-launcher-v0.1.3-x86_64.AppImage").unwrap();
        // Running an older version on purpose does not move the link.
        assert_eq!(tidy_with(&older, Some("v0.1.2")).unwrap(), older);
        assert_eq!(
            link_target(dir.path()),
            "xmem-launcher-v0.1.3-x86_64.AppImage"
        );
        assert_eq!(launch_path(&older), older);
        assert_eq!(launch_path(&newer), dir.path().join(LATEST_LINK));

        let other = tempfile::tempdir().unwrap();
        let only = file(
            other.path(),
            "xmem-launcher-v0.1.2-x86_64.AppImage",
            "0.1.2",
        );
        file(other.path(), LATEST_LINK, "someone's own file");
        assert!(after_update(&only, &only).is_err());
        assert_eq!(
            fs::read_to_string(other.path().join(LATEST_LINK)).unwrap(),
            "someone's own file"
        );
    }
}
