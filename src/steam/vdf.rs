//! Steam shortcuts.vdf binary KeyValues codec. Unknown keys and their string bytes are retained verbatim.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::{BACKUP, app_id};
use crate::profiles::{Profile, ProfileId};

const END: u8 = 8;
const MAX_FILE: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Map(Map),
    Str(Vec<u8>),
    Int(i32),
    Float([u8; 4]),
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Map(Vec<(Vec<u8>, Value)>);

impl Map {
    fn get(&self, key: &[u8]) -> Option<&Value> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, v)| v)
    }

    fn get_map(&self, key: &[u8]) -> Option<&Map> {
        match self.get(key) {
            Some(Value::Map(map)) => Some(map),
            _ => None,
        }
    }

    fn get_str(&self, key: &[u8]) -> Option<&[u8]> {
        match self.get(key) {
            Some(Value::Str(value)) => Some(value),
            _ => None,
        }
    }

    fn set(&mut self, key: &[u8], value: Value) {
        if let Some((_, old)) = self.0.iter_mut().find(|(name, _)| name == key) {
            *old = value;
        } else {
            self.0.push((key.to_vec(), value));
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct File {
    root: Map,
}

impl File {
    pub fn contains(&self, id: &ProfileId) -> bool {
        self.shortcuts()
            .is_some_and(|m| m.0.iter().any(|(_, value)| tile_is_profile(value, id)))
    }

    pub fn upsert(&mut self, profile: &Profile, appimage: &Path) -> Result<()> {
        let exe = quote(
            appimage
                .to_str()
                .context("AppImage path is not valid UTF-8")?,
        );
        let name = shortcut_name(profile);
        let start = quote(
            appimage
                .parent()
                .context("AppImage path has no folder")?
                .to_str()
                .context("AppImage folder is not valid UTF-8")?,
        );
        let options = format!("--play --profile {}", profile.id.as_str());
        let id = app_id(&exe, &name);
        let shortcuts = self.shortcuts_mut();
        // Keep Steam's numeric key space collision-free, while updating our existing profile tile in place.
        let existing = shortcuts.0.iter().find_map(|(key, value)| {
            let Value::Map(tile) = value else { return None };
            let options = tile.get_str(b"LaunchOptions")?;
            (options == format!("--play --profile {}", profile.id.as_str()).as_bytes())
                .then(|| key.clone())
        });
        let key = existing.unwrap_or_else(|| {
            (0u32..)
                .map(|n| n.to_string().into_bytes())
                .find(|key| shortcuts.get(key).is_none())
                .unwrap_or_default()
        });
        let mut tile = match shortcuts.get_map(&key) {
            Some(m) => m.clone(),
            None => Map::default(),
        };
        tile.set(b"appid", Value::Int(id as i32));
        tile.set(b"AppName", Value::Str(name.into_bytes()));
        tile.set(b"Exe", Value::Str(exe.into_bytes()));
        tile.set(b"StartDir", Value::Str(start.into_bytes()));
        tile.set(b"LaunchOptions", Value::Str(options.into_bytes()));
        tile.set(b"AllowOverlay", Value::Int(1));
        tile.set(b"tags", Value::Map(Map::default()));
        shortcuts.set(&key, Value::Map(tile));
        Ok(())
    }

    /// Points our tiles at `launch` when they start a release-named AppImage or a missing file in its folder (an
    /// update or a rollback moved on). Their app id is kept, so Steam keeps their artwork. Says whether any changed.
    pub fn follow(&mut self, launch: &Path) -> Result<bool> {
        let folder = launch.parent().context("AppImage path has no folder")?;
        let exe = quote(
            launch
                .to_str()
                .context("AppImage path is not valid UTF-8")?,
        );
        let start = quote(
            folder
                .to_str()
                .context("AppImage folder is not valid UTF-8")?,
        );
        let mut changed = false;
        for (_, value) in &mut self.shortcuts_mut().0 {
            let Value::Map(tile) = value else { continue };
            let ours = tile
                .get_str(b"LaunchOptions")
                .is_some_and(|options| options.starts_with(b"--play --profile "));
            let Some(current) = tile.get_str(b"Exe").map(unquote) else {
                continue;
            };
            let current = PathBuf::from(current);
            let moved_on = current.parent() == Some(folder)
                && current != launch
                && (!current.exists()
                    || current
                        .file_name()
                        .and_then(|name| name.to_str())
                        .and_then(crate::update::files::release_tag_of)
                        .is_some());
            if ours && moved_on {
                tile.set(b"Exe", Value::Str(exe.clone().into_bytes()));
                tile.set(b"StartDir", Value::Str(start.clone().into_bytes()));
                changed = true;
            }
        }
        Ok(changed)
    }

    pub fn remove(&mut self, id: &ProfileId) -> bool {
        let shortcuts = self.shortcuts_mut();
        let before = shortcuts.0.len();
        shortcuts.0.retain(|(_, value)| !tile_is_profile(value, id));
        before != shortcuts.0.len()
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        if path.is_file() {
            let backup = path.with_file_name(BACKUP);
            if !backup.exists() {
                fs::copy(path, &backup).with_context(|| {
                    format!("preserve original Steam shortcuts at {}", backup.display())
                })?;
                OpenOptions::new().read(true).open(&backup)?.sync_all()?;
            }
        }
        let bytes = dump(&self.root);
        let parent = path.parent().context("shortcuts.vdf has no parent")?;
        fs::create_dir_all(parent)?;
        let temp = temp_path(path);
        let result = (|| -> Result<()> {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&temp, path)?;
            fs::File::open(parent)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn shortcuts(&self) -> Option<&Map> {
        self.root.get_map(b"shortcuts")
    }
    fn shortcuts_mut(&mut self) -> &mut Map {
        if self.root.get_map(b"shortcuts").is_none() {
            self.root.set(b"shortcuts", Value::Map(Map::default()));
        }
        let (_, value) = self
            .root
            .0
            .iter_mut()
            .find(|(name, _)| name == b"shortcuts")
            .unwrap();
        match value {
            Value::Map(map) => map,
            _ => unreachable!(),
        }
    }
}

fn tile_is_profile(value: &Value, id: &ProfileId) -> bool {
    let Value::Map(tile) = value else {
        return false;
    };
    tile.get_str(b"LaunchOptions").is_some_and(|options| {
        options.strip_prefix(b"--play --profile ") == Some(id.as_str().as_bytes())
    })
}

fn shortcut_name(profile: &Profile) -> String {
    if profile.id.as_str() == "default" {
        "xmem Launcher".into()
    } else {
        format!("xmem Launcher ({})", profile.name)
    }
}

fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The path in a quoted `Exe` value.
fn unquote(value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value);
    let inner = text
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or(&text);
    inner.replace("\\\"", "\"").replace("\\\\", "\\")
}

fn temp_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(
        ".shortcuts.vdf.{}.{}.tmp",
        std::process::id(),
        crate::builder::utc_timestamp()
    ))
}

pub(super) fn read(path: &Path) -> Result<Option<File>> {
    if !path.exists() {
        return Ok(None);
    }
    let metadata = fs::metadata(path)?;
    ensure!(
        metadata.len() <= MAX_FILE,
        "Steam shortcuts.vdf is too large to safely edit."
    );
    let bytes = fs::read(path)?;
    let mut offset = 0;
    let root = parse_map(&bytes, &mut offset)?;
    ensure!(
        offset == bytes.len() && root.get_map(b"shortcuts").is_some(),
        "Steam shortcuts.vdf is not a complete library; nothing was changed."
    );
    Ok(Some(File { root }))
}

fn parse_map(bytes: &[u8], at: &mut usize) -> Result<Map> {
    let mut map = Map::default();
    loop {
        let Some(&kind) = bytes.get(*at) else {
            bail!("Steam shortcuts.vdf is truncated; nothing was changed.")
        };
        *at += 1;
        if kind == END {
            return Ok(map);
        }
        let key = take_string(bytes, at)?;
        let value = match kind {
            0 => Value::Map(parse_map(bytes, at)?),
            1 => Value::Str(take_string(bytes, at)?),
            2 => Value::Int(i32::from_le_bytes(take_four(bytes, at)?)),
            3 => Value::Float(take_four(bytes, at)?),
            _ => bail!(
                "Steam shortcuts.vdf contains an unsupported value type {kind}; nothing was changed."
            ),
        };
        map.0.push((key, value));
    }
}

fn take_string(bytes: &[u8], at: &mut usize) -> Result<Vec<u8>> {
    let rest = bytes
        .get(*at..)
        .context("Steam shortcuts.vdf is truncated")?;
    let end = rest
        .iter()
        .position(|b| *b == 0)
        .context("Steam shortcuts.vdf has an unterminated string")?;
    *at += end + 1;
    Ok(rest[..end].to_vec())
}

fn take_four(bytes: &[u8], at: &mut usize) -> Result<[u8; 4]> {
    let value = bytes
        .get(*at..*at + 4)
        .context("Steam shortcuts.vdf is truncated")?
        .try_into()?;
    *at += 4;
    Ok(value)
}

fn dump(map: &Map) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in &map.0 {
        match value {
            Value::Map(inner) => {
                out.push(0);
                put_string(&mut out, key);
                out.extend(dump(inner));
            }
            Value::Str(text) => {
                out.push(1);
                put_string(&mut out, key);
                put_string(&mut out, text);
            }
            Value::Int(number) => {
                out.push(2);
                put_string(&mut out, key);
                out.extend(number.to_le_bytes());
            }
            Value::Float(bits) => {
                out.push(3);
                put_string(&mut out, key);
                out.extend(bits);
            }
        }
    }
    out.push(END);
    out
}

fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend(bytes);
    out.push(0);
}

#[cfg(test)]
impl File {
    /// A field of the profile's tile, as stored (strings as bytes, ints as their little-endian bytes).
    pub fn tile_field(&self, id: &ProfileId, key: &[u8]) -> Option<Vec<u8>> {
        let (_, Value::Map(tile)) = self
            .shortcuts()?
            .0
            .iter()
            .find(|(_, value)| tile_is_profile(value, id))?
        else {
            return None;
        };
        match tile.get(key)? {
            Value::Str(bytes) => Some(bytes.clone()),
            Value::Int(n) => Some(n.to_le_bytes().to_vec()),
            _ => None,
        }
    }
}

#[cfg(test)]
pub(super) fn dump_fixture() -> Vec<u8> {
    // Hand-built fixture: unknown fields, nested maps, arbitrary non-UTF8 string bytes and all supported value types.
    vec![
        0, b's', b'h', b'o', b'r', b't', b'c', b'u', b't', b's', 0, 0, b'0', 0, 1, b'A', b'p',
        b'p', b'N', b'a', b'm', b'e', 0, b'G', b'a', b'm', b'e', 0, 1, b'X', b'-', b'f', b'u',
        b't', b'u', b'r', b'e', 0, 0xff, 0, 0, b'n', b'e', b's', b't', b'e', b'd', 0, 2, b'n',
        b'u', b'm', 0, 0x78, 0x56, 0x34, 0x12, 3, b'r', b'a', b't', b'i', b'o', 0, 0, 0, 0xc0,
        0x3f, 8, 8, 8, 8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handwritten_fixture_round_trips_unknown_fields_exactly() {
        let bytes = dump_fixture();
        let mut offset = 0;
        let parsed = parse_map(&bytes, &mut offset).unwrap();
        assert_eq!(offset, bytes.len());
        assert_eq!(dump(&parsed), bytes);
    }

    #[test]
    fn writing_keeps_first_backup_and_is_atomic() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("shortcuts.vdf");
        let initial = dump_fixture();
        fs::write(&path, &initial).unwrap();
        let file = read(&path).unwrap().unwrap();
        file.write(&path).unwrap();
        let backup = fs::read(path.with_file_name(BACKUP)).unwrap();
        assert_eq!(backup, initial);
        fs::write(&path, b"later").unwrap();
        file.write(&path).unwrap();
        assert_eq!(fs::read(path.with_file_name(BACKUP)).unwrap(), initial);
    }
}
