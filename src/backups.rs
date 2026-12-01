//! Profiles' prefix and save backups. Archive entries are kept relative to a profile's `state/`.
//! Ported in spirit from Longshot Launcher `src/players/archive.rs` and `src/players/saves.rs`.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tar::{Archive, Builder, EntryType, Header};

use crate::events::{Event, EventSink};
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;
use crate::profiles::ProfileId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupKind {
    Full,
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

fn state(paths: &Paths, profile: &ProfileId) -> PathBuf {
    paths.profile(profile).state()
}
fn backup_dir(paths: &Paths, profile: &ProfileId) -> PathBuf {
    paths.backups().join(profile.as_str())
}
fn timestamp(secs: i64) -> String {
    // Gregorian civil date conversion, with UTC epoch input.
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y += i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}
fn now() -> Result<i64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64)
}
fn archive_name(created: i64, kind: BackupKind) -> String {
    format!(
        "{}-{}.tar.zst",
        timestamp(created),
        if kind == BackupKind::Full {
            "full"
        } else {
            "saves"
        }
    )
}
fn unique_archive_path(folder: &Path, created: i64, kind: BackupKind) -> PathBuf {
    let base = archive_name(created, kind);
    let stem = base.strip_suffix(".tar.zst").unwrap();
    for suffix in 0.. {
        let name = if suffix == 0 {
            base.clone()
        } else {
            format!("{stem}-{suffix}.tar.zst")
        };
        let path = folder.join(name);
        let sidecar = path.with_file_name(format!(
            "{}.json",
            path.file_name().unwrap().to_string_lossy()
        ));
        if fs::symlink_metadata(&path).is_err() && fs::symlink_metadata(&sidecar).is_err() {
            return path;
        }
    }
    unreachable!()
}

struct ProgressReader<R> {
    inner: R,
    seen: u64,
    job: JobId,
    sink: EventSink,
}
impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.seen += n as u64;
        if n > 0 {
            self.sink.send(Event::Progress {
                job: self.job,
                done: self.seen,
                total: 0,
            });
        }
        Ok(n)
    }
}

pub fn create(
    paths: &Paths,
    profile: &ProfileId,
    kind: BackupKind,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Backup> {
    let root = state(paths, profile);
    fs::create_dir_all(&root)?;
    let folder = backup_dir(paths, profile);
    fs::create_dir_all(&folder)?;
    let created = now()?;
    let final_path = unique_archive_path(&folder, created, kind);
    let partial = final_path.with_file_name(format!(
        "{}.partial",
        final_path.file_name().unwrap().to_string_lossy()
    ));
    let mut guard = PartialGuard(Some(partial.clone()));
    let file = File::create(&partial)?;
    let mut encoder = zstd::Encoder::new(file, 3)?;
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) as u32;
    let _ = encoder.multithread(workers);
    let mut archive = Builder::new(encoder);
    let names: &[&str] = if kind == BackupKind::Full {
        &["prefix", "data"]
    } else {
        &["data"]
    };
    let mut bytes = 0u64;
    for name in names {
        let source = root.join(name);
        if fs::symlink_metadata(&source).is_ok() {
            add_path(
                &mut archive,
                &source,
                Path::new(name),
                job,
                sink,
                cancel,
                &mut bytes,
            )?;
        } else if kind == BackupKind::Full {
            let mut h = Header::new_gnu();
            h.set_entry_type(EntryType::Directory);
            h.set_size(0);
            h.set_mode(0o755);
            h.set_mtime(created as u64);
            h.set_cksum();
            archive.append_data(&mut h, name, io::empty())?;
        }
    }
    if cancel.is_cancelled() {
        bail!("backup cancelled");
    }
    let encoder = archive.into_inner()?;
    let file = encoder.finish()?;
    file.sync_all()?;
    drop(file);
    fs::rename(&partial, &final_path)?;
    guard.0 = None;
    let backup = Backup {
        profile: profile.clone(),
        kind,
        created,
        bytes: fs::metadata(&final_path)?.len(),
        path: final_path,
    };
    let _ = bytes;
    crate::fsx::write_json(
        &backup.path.with_file_name(format!(
            "{}.json",
            backup.path.file_name().unwrap().to_string_lossy()
        )),
        &backup,
    )?;
    Ok(backup)
}

struct PartialGuard(Option<PathBuf>);
impl Drop for PartialGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

pub fn list(paths: &Paths, profile: &ProfileId) -> Result<Vec<Backup>> {
    let dir = backup_dir(paths, profile);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let p = item.path();
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        if let Ok(Some(b)) = crate::fsx::read_json::<Backup>(&p)
            && b.profile == *profile
            && b.path.is_file()
        {
            result.push(b);
        }
    }
    result.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.path.cmp(&a.path)));
    Ok(result)
}

fn valid_member(path: &Path) -> Result<Vec<String>> {
    ensure!(
        !path.as_os_str().is_empty() && !path.is_absolute(),
        "archive contains an absolute or empty path"
    );
    let mut out = Vec::new();
    for c in path.components() {
        match c {
            Component::Normal(v) => {
                out.push(v.to_str().context("archive path is not UTF-8")?.to_owned())
            }
            _ => bail!("archive contains an unsafe path"),
        }
    }
    ensure!(!out.is_empty(), "archive contains an empty path");
    ensure!(
        matches!(out[0].as_str(), "prefix" | "data"),
        "archive contains an unexpected top-level path"
    );
    Ok(out)
}

type ArchiveEntry = (PathBuf, EntryType, Option<PathBuf>, u64, u32, u64);

/// Read and validate all entries without writing any of them to disk.
fn inspect_archive(path: &Path) -> Result<(BTreeSet<String>, Vec<ArchiveEntry>)> {
    let file = File::open(path)?;
    let decoder = zstd::Decoder::new(file)?;
    let mut archive = Archive::new(decoder);
    let mut seen = BTreeSet::new();
    let mut symlinks = BTreeSet::<PathBuf>::new();
    let mut entries = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let p = entry.path()?.into_owned();
        let parts = valid_member(&p)?;
        for i in 1..parts.len() {
            let prefix: PathBuf = parts[..i].iter().collect();
            ensure!(
                !symlinks.contains(&prefix),
                "archive path passes through an earlier symlink"
            );
        }
        let ty = entry.header().entry_type();
        ensure!(
            ty.is_file() || ty.is_dir() || ty.is_symlink(),
            "archive contains an unsupported entry type"
        );
        let target = if ty.is_symlink() {
            let target = entry
                .link_name()?
                .context("symlink has no target")?
                .into_owned();
            // Absolute symlink targets are retained as symlinks; extraction never follows them.
            Some(target)
        } else {
            None
        };
        let key = p.clone();
        ensure!(
            seen.insert(key.clone()),
            "archive contains a duplicate path"
        );
        if ty.is_symlink() {
            symlinks.insert(key.clone());
        }
        let size = entry.header().size()?;
        let mode = entry.header().mode().unwrap_or(0o755);
        let mtime = entry.header().mtime()?;
        if ty.is_file() {
            io::copy(&mut entry, &mut io::sink())?;
        }
        entries.push((p, ty, target, size, mode, mtime));
    }
    ensure!(!entries.is_empty(), "archive is empty");
    Ok((
        entries
            .iter()
            .map(|(p, _, _, _, _, _)| {
                p.components()
                    .next()
                    .unwrap()
                    .as_os_str()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect(),
        entries,
    ))
}

pub(crate) fn verify_top_level(path: &Path, expected: &[&str]) -> Result<()> {
    let (tops, _) = inspect_archive(path)?;
    for name in expected {
        ensure!(
            tops.contains(*name),
            "backup is missing expected {name}/ entry"
        );
    }
    Ok(())
}

fn add_path<W: Write>(
    builder: &mut Builder<W>,
    path: &Path,
    rel: &Path,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
    count: &mut u64,
) -> Result<()> {
    if cancel.is_cancelled() {
        bail!("backup cancelled");
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path)?;
        let mut h = Header::new_gnu();
        h.set_entry_type(EntryType::Symlink);
        h.set_size(0);
        h.set_mode(0o777);
        h.set_mtime(meta_mtime(&meta));
        h.set_link_name(&target)?;
        h.set_cksum();
        builder.append_data(&mut h, rel, io::empty())?;
    } else if meta.is_dir() {
        let mut h = Header::new_gnu();
        h.set_entry_type(EntryType::Directory);
        h.set_size(0);
        h.set_mode(mode(&meta) & 0o7777);
        h.set_mtime(meta_mtime(&meta));
        h.set_cksum();
        builder.append_data(&mut h, rel, io::empty())?;
        for child in fs::read_dir(path)? {
            let child = child?;
            add_path(
                builder,
                &child.path(),
                &rel.join(child.file_name()),
                job,
                sink,
                cancel,
                count,
            )?;
        }
    } else if meta.is_file() {
        let f = File::open(path)?;
        let mut reader = ProgressReader {
            inner: f,
            seen: 0,
            job,
            sink: sink.clone(),
        };
        let mut h = Header::new_gnu();
        h.set_entry_type(EntryType::Regular);
        h.set_size(meta.len());
        h.set_mode(mode(&meta) & 0o7777);
        h.set_mtime(meta_mtime(&meta));
        h.set_cksum();
        builder.append_data(&mut h, rel, &mut reader)?;
        *count += reader.seen;
    } else {
        bail!("cannot back up special file {}", path.display());
    }
    Ok(())
}
#[cfg(unix)]
fn mode(m: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode()
}
#[cfg(not(unix))]
fn mode(_: &fs::Metadata) -> u32 {
    0o755
}
#[cfg(unix)]
fn meta_mtime(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.mtime().max(0) as u64
}
#[cfg(not(unix))]
fn meta_mtime(_: &fs::Metadata) -> u64 {
    0
}

pub fn restore(
    paths: &Paths,
    backup: &Backup,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<()> {
    let root = state(paths, &backup.profile);
    fs::create_dir_all(&root)?;
    let (_, entries) = inspect_archive(&backup.path)?;
    let stamp = format!("{}-{}", std::process::id(), now()?);
    let stage = root.join(format!(".restore-{stamp}"));
    fs::create_dir(&stage)?;
    let extraction = (|| -> Result<()> {
        let file = File::open(&backup.path)?;
        let mut archive = Archive::new(zstd::Decoder::new(file)?);
        for item in archive.entries()? {
            ensure!(!cancel.is_cancelled(), "restore cancelled");
            let mut entry = item?;
            let rel = entry.path()?.into_owned();
            let dest = stage.join(&rel);
            let ty = entry.header().entry_type();
            let mode = entry.header().mode().unwrap_or(0o755) & 0o7777;
            if ty.is_dir() {
                fs::create_dir_all(&dest)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&dest, fs::Permissions::from_mode(mode))?;
                }
            } else if ty.is_file() {
                if let Some(p) = dest.parent() {
                    fs::create_dir_all(p)?;
                }
                let mut out = File::create(&dest)?;
                io::copy(&mut entry, &mut out)?;
                out.sync_all()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&dest, fs::Permissions::from_mode(mode))?;
                }
            } else if ty.is_symlink() {
                if let Some(p) = dest.parent() {
                    fs::create_dir_all(p)?;
                }
                #[cfg(unix)]
                {
                    let target = entry
                        .link_name()?
                        .context("symlink has no target")?
                        .into_owned();
                    symlink(target, &dest)?;
                }
                #[cfg(not(unix))]
                bail!("symlinks are not supported on this platform");
            }
        }
        Ok(())
    })();
    if let Err(err) = extraction {
        let _ = fs::remove_dir_all(&stage);
        return Err(err);
    }

    let top: BTreeSet<_> = entries
        .iter()
        .filter_map(|(p, _, _, _, _, _)| {
            p.components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
        })
        .collect();
    let mut moved = Vec::<(PathBuf, PathBuf, bool)>::new();
    let swap_result: Result<()> = (|| {
        for name in top {
            ensure!(!cancel.is_cancelled(), "restore cancelled");
            let current = root.join(&name);
            let staged = stage.join(&name);
            let aside = root.join(format!(".replaced-{stamp}-{name}"));
            let existed = fs::symlink_metadata(&current).is_ok();
            if existed {
                fs::rename(&current, &aside)?;
            }
            if let Err(error) = fs::rename(&staged, &current) {
                if existed {
                    let _ = fs::rename(&aside, &current);
                }
                return Err(error.into());
            }
            moved.push((current, aside, existed));
        }
        Ok(())
    })();
    if let Err(error) = swap_result {
        for (current, aside, existed) in moved.iter().rev() {
            remove_entry(current)?;
            if *existed {
                fs::rename(aside, current)
                    .with_context(|| format!("restore original {}", current.display()))?;
            }
        }
        let _ = fs::remove_dir_all(&stage);
        return Err(error);
    }
    for (_, aside, existed) in moved {
        if existed {
            remove_entry(&aside)?;
        }
    }
    let _ = fs::remove_dir_all(&stage);
    let _ = (job, sink);
    Ok(())
}

fn remove_entry(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn export(backup: &Backup, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&backup.path, to)?;
    Ok(())
}

pub fn import(paths: &Paths, profile: &ProfileId, from: &Path) -> Result<Backup> {
    let (tops, _) = inspect_archive(from)?;
    let kind = if tops.contains("prefix") {
        BackupKind::Full
    } else {
        BackupKind::Saves
    };
    let created = now()?;
    let dir = backup_dir(paths, profile);
    fs::create_dir_all(&dir)?;
    let final_path = unique_archive_path(&dir, created, kind);
    let partial = final_path.with_file_name(format!(
        "{}.partial",
        final_path.file_name().unwrap().to_string_lossy()
    ));
    let mut guard = PartialGuard(Some(partial.clone()));
    fs::copy(from, &partial)?;
    File::open(&partial)?.sync_all()?;
    fs::rename(&partial, &final_path)?;
    guard.0 = None;
    let backup = Backup {
        profile: profile.clone(),
        kind,
        created,
        bytes: fs::metadata(&final_path)?.len(),
        path: final_path,
    };
    crate::fsx::write_json(
        &backup.path.with_file_name(format!(
            "{}.json",
            backup.path.file_name().unwrap().to_string_lossy()
        )),
        &backup,
    )?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::TempHome;
    use std::os::unix::fs::symlink;

    fn setup() -> (TempHome, ProfileId) {
        let home = TempHome::new();
        let profiles = crate::profiles::ProfileStore { paths: &home.paths };
        let p = profiles.ensure_default().unwrap();
        (home, p.id)
    }

    #[test]
    fn full_and_saves_archive_symlinks_without_following_them_and_restore() {
        let (home, id) = setup();
        let state = home.paths.profile(&id).state();
        fs::create_dir_all(state.join("prefix/dosdevices")).unwrap();
        fs::create_dir_all(state.join("data")).unwrap();
        let outside = home.dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), b"outside bytes").unwrap();
        symlink("/", state.join("prefix/dosdevices/z:")).unwrap();
        symlink(&outside, state.join("data/outside-link")).unwrap();
        fs::write(state.join("data/save"), b"original").unwrap();
        let (sink, events) = EventSink::collecting();
        let full = create(
            &home.paths,
            &id,
            BackupKind::Full,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        verify_top_level(&full.path, &["prefix", "data"]).unwrap();
        assert!(
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Event::Progress { .. }))
        );
        let mut ar = Archive::new(zstd::Decoder::new(File::open(&full.path).unwrap()).unwrap());
        let rows = ar
            .entries()
            .unwrap()
            .map(|e| {
                let mut e = e.unwrap();
                let path = e.path().unwrap().into_owned();
                let ty = e.header().entry_type();
                let mut data = Vec::new();
                e.read_to_end(&mut data).unwrap();
                (path, ty, data)
            })
            .collect::<Vec<_>>();
        assert!(
            rows.iter()
                .any(|(p, t, _)| p == Path::new("prefix/dosdevices/z:") && t.is_symlink())
        );
        assert!(
            rows.iter()
                .any(|(p, t, _)| p == Path::new("data/outside-link") && t.is_symlink())
        );
        assert!(
            !rows
                .iter()
                .any(|(p, _, _)| p.to_string_lossy().contains("secret"))
        );
        fs::write(state.join("data/save"), b"changed").unwrap();
        restore(
            &home.paths,
            &full,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(fs::read(state.join("data/save")).unwrap(), b"original");
        assert!(
            fs::symlink_metadata(state.join("data/outside-link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let saves = create(
            &home.paths,
            &id,
            BackupKind::Saves,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        let (tops, _) = inspect_archive(&saves.path).unwrap();
        assert_eq!(tops, BTreeSet::from(["data".to_owned()]));
    }

    #[test]
    fn cancel_removes_partial_archive() {
        let (home, id) = setup();
        let data = home.paths.profile(&id).game_data();
        fs::write(data.join("save"), b"test").unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        assert!(
            create(
                &home.paths,
                &id,
                BackupKind::Saves,
                JobId::next(),
                &EventSink::new(|_| {}),
                &cancel
            )
            .is_err()
        );
        assert!(
            fs::read_dir(backup_dir(&home.paths, &id))
                .unwrap()
                .next()
                .is_none()
        );
    }

    fn malicious_archive(
        home: &TempHome,
        name: &str,
        entries: &[(&str, EntryType, Option<&str>)],
    ) -> PathBuf {
        let path = home.dir.path().join(name);
        let mut raw = Vec::<u8>::new();
        for (entry_name, kind, target) in entries {
            let mut h = [0u8; 512];
            h[..entry_name.len()].copy_from_slice(entry_name.as_bytes());
            h[100..108].copy_from_slice(b"0000644\0");
            h[108..116].copy_from_slice(b"0000000\0");
            h[116..124].copy_from_slice(b"0000000\0");
            h[124..136].copy_from_slice(b"00000000000\0");
            h[136..148].copy_from_slice(b"00000000000\0");
            h[148..156].fill(b' ');
            h[156] = if kind.is_symlink() {
                b'2'
            } else if kind.is_dir() {
                b'5'
            } else {
                b'0'
            };
            if let Some(target) = target {
                h[157..157 + target.len()].copy_from_slice(target.as_bytes());
            }
            h[257..263].copy_from_slice(b"ustar\0");
            h[263..265].copy_from_slice(b"00");
            let sum: u32 = h.iter().map(|b| *b as u32).sum();
            let check = format!("{sum:06o}\0 ");
            h[148..156].copy_from_slice(check.as_bytes());
            raw.extend_from_slice(&h);
        }
        raw.extend_from_slice(&[0; 1024]);
        let compressed = zstd::encode_all(raw.as_slice(), 3).unwrap();
        fs::write(&path, compressed).unwrap();
        path
    }

    #[test]
    fn import_rejects_traversal_absolute_and_paths_under_links() {
        let (home, id) = setup();
        for (fname, entry, target) in [
            ("traversal.tar.zst", "../escape", None),
            ("absolute.tar.zst", "/tmp/escape", None),
        ] {
            let bad = malicious_archive(&home, fname, &[(entry, EntryType::Regular, target)]);
            assert!(import(&home.paths, &id, &bad).is_err());
        }
        let bad = malicious_archive(
            &home,
            "linked.tar.zst",
            &[
                ("data/link", EntryType::Symlink, Some("/tmp")),
                ("data/link/child", EntryType::Regular, None),
            ],
        );
        assert!(import(&home.paths, &id, &bad).is_err());
    }

    #[test]
    fn restore_rolls_back_when_a_later_rename_fails() {
        let (home, id) = setup();
        let state = home.paths.profile(&id).state();
        fs::create_dir_all(state.join("prefix")).unwrap();
        fs::write(state.join("prefix/old"), b"old-prefix").unwrap();
        fs::write(state.join("data/old"), b"old-data").unwrap();
        let sink = EventSink::new(|_| {});
        let backup = create(
            &home.paths,
            &id,
            BackupKind::Full,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        fs::write(state.join("prefix/old"), b"new-prefix").unwrap();
        fs::write(state.join("data/old"), b"new-data").unwrap();
        let mut blockers = Vec::new();
        for second in (now().unwrap() - 2)..=(now().unwrap() + 2) {
            let blocker = state.join(format!(".replaced-{}-{second}-prefix", std::process::id()));
            fs::create_dir(&blocker).unwrap();
            fs::write(blocker.join("block"), b"block").unwrap();
            blockers.push(blocker);
        }
        assert!(
            restore(
                &home.paths,
                &backup,
                JobId::next(),
                &sink,
                &CancelToken::new()
            )
            .is_err()
        );
        assert_eq!(fs::read(state.join("prefix/old")).unwrap(), b"new-prefix");
        assert_eq!(fs::read(state.join("data/old")).unwrap(), b"new-data");
        for blocker in blockers {
            fs::remove_dir_all(blocker).unwrap();
        }
    }

    #[test]
    fn import_validates_and_export_copies_only_archive() {
        let (home, id) = setup();
        fs::write(
            home.paths.profile(&id).game_data().join("save"),
            b"save-data",
        )
        .unwrap();
        let sink = EventSink::new(|_| {});
        let source = create(
            &home.paths,
            &id,
            BackupKind::Saves,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        let exported = home.dir.path().join("export.tar.zst");
        export(&source, &exported).unwrap();
        assert_eq!(
            fs::read(&exported).unwrap(),
            fs::read(&source.path).unwrap()
        );
        let imported = import(&home.paths, &id, &exported).unwrap();
        assert_eq!(imported.kind, BackupKind::Saves);
        assert!(imported.path.exists());
        assert_eq!(list(&home.paths, &id).unwrap().len(), 2);
    }

    #[test]
    fn list_orders_sidecars_by_created_time() {
        let (home, id) = setup();
        let data = home.paths.profile(&id).game_data();
        fs::write(data.join("file"), b"x").unwrap();
        let sink = EventSink::new(|_| {});
        let a = create(
            &home.paths,
            &id,
            BackupKind::Saves,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        let mut changed = a.clone();
        changed.created -= 100;
        crate::fsx::write_json(
            &a.path.with_file_name(format!(
                "{}.json",
                a.path.file_name().unwrap().to_string_lossy()
            )),
            &changed,
        )
        .unwrap();
        let b = create(
            &home.paths,
            &id,
            BackupKind::Full,
            JobId::next(),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        let list = list(&home.paths, &id).unwrap();
        assert_eq!(list[0].path, b.path);
    }
}
