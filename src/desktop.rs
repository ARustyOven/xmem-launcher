//! Desktop integration and the single-instance lock, informed by Longshot's desktop.rs.
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
    path::Path,
};

use crate::paths::{self, Paths};
use anyhow::{Context, Result, bail};

/// Held for the launcher's life (`flock` on `launcher/launcher.lock`). A second launcher finds it held and hands
/// over to the first.
pub struct InstanceLock {
    _file: File,
}

pub fn lock(paths: &Paths) -> Result<Option<InstanceLock>> {
    fs::create_dir_all(paths.launcher())?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(paths.lock_file())?;
    // SAFETY: flock operates on this live file descriptor and does not retain pointers.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result != 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        return Err(err.into());
    }
    file.set_len(0)?;
    (&file).write_all(std::process::id().to_string().as_bytes())?;
    file.sync_all()?;
    Ok(Some(InstanceLock { _file: file }))
}

/// Starts the launcher again from `appimage` (after Install or Portable), detached, so this window can close and the
/// new one picks up the chosen data folders. The caller quits its event loop next.
pub fn relaunch(appimage: &Path) -> Result<()> {
    std::process::Command::new(appimage)
        .env_remove("APPDIR")
        .env_remove("APPIMAGE")
        .env_remove("ARGV0")
        .env_remove("OWD")
        .stdin(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("start {}", appimage.display()))?;
    Ok(())
}

/// Opens a web address in the player's browser. Failure is logged, not shown: the page also prints the address.
pub fn open_url(url: &str) {
    if let Err(error) = std::process::Command::new("xdg-open").arg(url).spawn() {
        eprintln!("xdg-open {url}: {error}");
    }
}

/// First run's Install: copies the AppImage to the data root, writes
/// `$XDG_DATA_HOME/applications/xmem-launcher.desktop` and its icon.
pub fn install(paths: &Paths, appimage: &Path) -> Result<()> {
    let data_home = paths::xdg_data_home(&|name| std::env::var_os(name))
        .context("XDG data home is unavailable")?;
    install_at(
        &paths::installed_appimage(paths),
        appimage,
        &data_home.join("applications"),
        &data_home.join("icons"),
    )
}

fn install_at(target: &Path, appimage: &Path, applications: &Path, icons: &Path) -> Result<()> {
    if !appimage.is_absolute() {
        bail!("AppImage path must be absolute");
    }
    let parent = target.parent().context("installed path has no parent")?;
    fs::create_dir_all(parent)?;
    let name = target
        .file_name()
        .context("installed path has no filename")?
        .to_string_lossy();
    let staging = parent.join(format!("{name}.new"));
    fs::copy(appimage, &staging)
        .with_context(|| format!("copy AppImage to {}", staging.display()))?;
    let f = OpenOptions::new().read(true).write(true).open(&staging)?;
    f.set_permissions(fs::Permissions::from_mode(0o755))?;
    f.sync_all()?;
    fs::rename(&staging, target)?;
    write_entry_files(target, applications, icons)
}

fn write_entry_files(target: &Path, applications: &Path, icons: &Path) -> Result<()> {
    let exec = quote_desktop(target)?;
    crate::fsx::write_atomic(&applications.join("xmem-launcher.desktop"), format!("[Desktop Entry]\nType=Application\nName=xmem Launcher\nExec={exec}\nIcon=xmem-launcher\nCategories=Game;\nTerminal=false\nStartupWMClass=xmem-launcher\n").as_bytes())?;
    crate::fsx::write_atomic(
        &icons.join("hicolor/scalable/apps/xmem-launcher.svg"),
        include_str!("../assets/icon.svg").as_bytes(),
    )
}

fn quote_desktop(path: &Path) -> Result<String> {
    let value = path.to_str().context("AppImage path is not valid UTF-8")?;
    anyhow::ensure!(
        !value.contains(['\n', '\r']),
        "AppImage path contains a line break"
    );
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '$' | '`' => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// First run's Run portable: `XmemLauncher/.portable` beside the AppImage.
pub fn make_portable(appimage: &Path) -> Result<()> {
    let parent = appimage.parent().context("AppImage path has no parent")?;
    anyhow::ensure!(appimage.is_absolute(), "AppImage path must be absolute");
    let root = parent.join("XmemLauncher");
    fs::create_dir_all(root.join("data"))?;
    fs::create_dir_all(root.join("cache"))?;
    OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(root.join(".portable"))?
        .sync_all()?;
    Ok(())
}

pub fn uninstall_entry(_paths: &Paths) -> Result<()> {
    if let Some(data) = paths::xdg_data_home(&|name| std::env::var_os(name)) {
        uninstall_at(&data.join("applications"), &data.join("icons"))?;
    }
    Ok(())
}

fn uninstall_at(applications: &Path, icons: &Path) -> Result<()> {
    for path in [
        applications.join("xmem-launcher.desktop"),
        icons.join("hicolor/scalable/apps/xmem-launcher.svg"),
    ] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_between_two_opens() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::new(
            tmp.path().join("data"),
            tmp.path().join("cache"),
            paths::InstallMode::Development,
        );
        let one = lock(&p).unwrap().unwrap();
        assert!(lock(&p).unwrap().is_none());
        drop(one);
        // Another test's fork can hold a copy of the descriptor until its child execs (files are close-on-exec),
        // so the lock may take a moment to come free.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut again = lock(&p).unwrap();
        while again.is_none() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
            again = lock(&p).unwrap();
        }
        assert!(again.is_some());
    }

    #[test]
    fn install_portable_and_uninstall_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("source.AppImage");
        fs::write(&app, b"image").unwrap();
        let data = tmp.path().join("data");
        let target = data.join("xmem-launcher.AppImage");
        let apps = tmp.path().join("xdg/applications");
        let icons = tmp.path().join("xdg/icons");
        install_at(&target, &app, &apps, &icons).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"image");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
        let entry = fs::read_to_string(apps.join("xmem-launcher.desktop")).unwrap();
        for line in [
            "Type=Application",
            "Name=xmem Launcher",
            "Exec=\"",
            "Icon=xmem-launcher",
            "Categories=Game;",
            "Terminal=false",
            "StartupWMClass=xmem-launcher",
        ] {
            assert!(entry.contains(line), "missing {line}");
        }
        assert_eq!(
            fs::read_to_string(icons.join("hicolor/scalable/apps/xmem-launcher.svg")).unwrap(),
            include_str!("../assets/icon.svg")
        );
        let portable = tmp.path().join("portable");
        fs::create_dir(&portable).unwrap();
        let portable_app = portable.join("x.AppImage");
        fs::write(&portable_app, b"").unwrap();
        make_portable(&portable_app).unwrap();
        assert!(portable.join("XmemLauncher/.portable").is_file());
        assert!(portable.join("XmemLauncher/data").is_dir());
        assert!(portable.join("XmemLauncher/cache").is_dir());
        uninstall_at(&apps, &icons).unwrap();
        assert!(!apps.join("xmem-launcher.desktop").exists());
        assert!(
            !icons
                .join("hicolor/scalable/apps/xmem-launcher.svg")
                .exists()
        );
        uninstall_at(&apps, &icons).unwrap();
    }
}
