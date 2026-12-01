//! Logs, after Longshot's logbook. Only launcher job logs and run.sh logs are included.
//! Ported from Longshot Launcher `src/logbook*` (GPL-3.0-or-later).
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::paths::Paths;

const ZIP_LOG_LIMIT: u64 = 20 * 1024 * 1024;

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
    paths
        .logs()
        .join(format!("{kind}-{}.log", crate::builder::utc_timestamp()))
}

/// A job's log and its JSON report beside it: `<kind>-<UTC time>.log` and `<kind>-<UTC time>.events.jsonl`.
pub fn run_log(paths: &Paths, kind: &str) -> (PathBuf, PathBuf) {
    let log = job_log(paths, kind);
    let events = events_of(&log);
    (log, events)
}

/// The JSON report (`report`) that goes with a launcher log.
pub fn events_of(log: &Path) -> PathBuf {
    log.with_extension("events.jsonl")
}

/// Launcher job logs and every profile's run.sh logs, newest first. Symlinks are ignored.
pub fn list(paths: &Paths) -> Result<Vec<LogFile>> {
    let mut logs = Vec::new();
    collect_logs(&paths.logs(), None, &mut logs)?;
    let profiles_root = paths.profiles();
    if let Ok(entries) = fs::read_dir(&profiles_root) {
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let profile_name = fs::read_to_string(entry.path().join("profile.json"))
                .ok()
                .and_then(|data| serde_json::from_str::<serde_json::Value>(&data).ok())
                .and_then(|data| data.get("name")?.as_str().map(str::to_owned))
                .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
            collect_logs(
                &entry.path().join("state/run"),
                Some(&profile_name),
                &mut logs,
            )?;
        }
    }
    logs.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| b.path.cmp(&a.path))
    });
    Ok(logs)
}

fn collect_logs(directory: &Path, profile: Option<&str>, logs: &mut Vec<LogFile>) -> Result<()> {
    if fs::symlink_metadata(directory)
        .is_ok_and(|metadata| metadata.file_type().is_symlink() || !metadata.is_dir())
    {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return Ok(());
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() || entry.path().extension().is_none_or(|ext| ext != "log")
        {
            continue;
        }
        let metadata = entry.metadata()?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_secs().min(i64::MAX as u64) as i64);
        let name = entry.file_name().to_string_lossy().into_owned();
        let title = profile.map_or_else(|| name.clone(), |profile| format!("{profile} · {name}"));
        logs.push(LogFile {
            path: entry.path(),
            title,
            modified,
            bytes: metadata.len(),
        });
    }
    Ok(())
}

/// Zip all launcher and profile logs. Each entry contains at most its last 20 MiB and the destination is replaced atomically.
pub fn save_all(paths: &Paths, to: &Path) -> Result<()> {
    let logs = list(paths)?;
    let parent = to.parent().context("zip destination has no parent")?;
    fs::create_dir_all(parent)?;
    let temp = to.with_extension(format!("{}.tmp", std::process::id()));
    let result = (|| -> Result<()> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    fs::remove_file(&temp)?;
                    OpenOptions::new().write(true).create_new(true).open(&temp)
                } else {
                    Err(error)
                }
            })?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for log in logs {
            let relative = log
                .path
                .strip_prefix(&paths.data)
                .context("log is outside launcher data")?;
            let entry_name = relative
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            zip.start_file(entry_name.as_str(), options)?;
            let mut input = File::open(&log.path)?;
            let length = input.metadata()?.len();
            let start = length.saturating_sub(ZIP_LOG_LIMIT);
            input.seek(SeekFrom::Start(start))?;
            std::io::copy(&mut input.take(ZIP_LOG_LIMIT), &mut zip)?;
            let events = events_of(&log.path);
            if events.is_file() {
                zip.start_file(
                    events_of(Path::new(&entry_name))
                        .to_string_lossy()
                        .into_owned(),
                    options,
                )?;
                let mut input = File::open(&events)?;
                let length = input.metadata()?.len();
                input.seek(SeekFrom::Start(length.saturating_sub(ZIP_LOG_LIMIT)))?;
                std::io::copy(&mut input.take(ZIP_LOG_LIMIT), &mut zip)?;
            }
        }
        let file = zip.finish()?;
        file.sync_all()?;
        fs::rename(&temp, to).with_context(|| format!("replace {}", to.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Remove launcher logs older than the newest `keep` regular `.log` files.
pub fn prune(paths: &Paths, keep: usize) -> Result<usize> {
    let mut entries = Vec::new();
    if let Ok(read) = fs::read_dir(paths.logs()) {
        for entry in read {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry.path().extension().is_some_and(|ext| ext == "log")
            {
                let modified = entry.metadata()?.modified().unwrap_or(UNIX_EPOCH);
                entries.push((modified, entry.path()));
            }
        }
    }
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut removed = 0;
    for (_, path) in entries.into_iter().skip(keep) {
        let _ = fs::remove_file(events_of(&path));
        fs::remove_file(path)?;
        removed += 1;
    }
    Ok(removed)
}

pub(crate) fn read_tail(path: &Path, limit: u64) -> Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(limit)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(if len > limit {
        format!("…\n{text}")
    } else {
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::TempHome;
    use std::os::unix::fs::symlink;

    #[test]
    fn lists_sorted_profile_logs_and_skips_symlinks() {
        let home = TempHome::new();
        let root = home.paths.logs();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("build-old.log"), "old").unwrap();
        fs::write(root.join("build-new.log"), "new").unwrap();
        let profile = home.paths.profiles().join("p-test");
        fs::create_dir_all(profile.join("state/run")).unwrap();
        fs::write(profile.join("profile.json"), r#"{"name":"Test profile"}"#).unwrap();
        fs::write(profile.join("state/run/play.log"), "play").unwrap();
        symlink("play.log", profile.join("state/run/last.log")).unwrap();
        let items = list(&home.paths).unwrap();
        assert_eq!(items.len(), 3);
        assert!(
            items
                .windows(2)
                .all(|pair| pair[0].modified >= pair[1].modified)
        );
        assert!(
            items
                .iter()
                .any(|item| item.title == "Test profile · play.log")
        );
        assert!(!items.iter().any(|item| item.path.ends_with("last.log")));
    }

    #[test]
    fn job_log_uses_kind_and_utc_timestamp_shape() {
        let home = TempHome::new();
        let path = job_log(&home.paths, "build");
        assert!(path.starts_with(home.paths.logs()));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("build-")
        );
        assert!(path.extension().is_some_and(|extension| extension == "log"));
    }

    #[test]
    fn zip_has_only_log_entries_and_caps_each_at_twenty_mib() {
        let home = TempHome::new();
        fs::create_dir_all(home.paths.logs()).unwrap();
        let log = home.paths.logs().join("large.log");
        let size = ZIP_LOG_LIMIT as usize + 17;
        let mut data = vec![b'a'; size - 7];
        data.extend_from_slice(b"TAILEND");
        fs::write(&log, data).unwrap();
        fs::write(home.paths.data.join("game.bin"), "secret").unwrap();
        let target = home.dir.path().join("logs.zip");
        save_all(&home.paths, &target).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(target).unwrap()).unwrap();
        assert_eq!(archive.len(), 1);
        let mut entry = archive.by_index(0).unwrap();
        assert!(entry.name().unwrap().ends_with("large.log"));
        assert_eq!(entry.size(), ZIP_LOG_LIMIT);
        let mut tail = String::new();
        entry.read_to_string(&mut tail).unwrap();
        assert!(tail.ends_with("TAILEND"));
        assert!(!tail.contains("game.bin"));
    }

    #[test]
    fn prune_keeps_newest_launcher_logs() {
        let home = TempHome::new();
        fs::create_dir_all(home.paths.logs()).unwrap();
        for i in 0..4 {
            fs::write(home.paths.logs().join(format!("{i}.log")), i.to_string()).unwrap();
        }
        assert_eq!(prune(&home.paths, 2).unwrap(), 2);
        assert_eq!(fs::read_dir(home.paths.logs()).unwrap().count(), 2);
    }
}
