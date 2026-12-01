//! Profiles: who is playing, with their own Proton prefix, save data, settings and game dump.
//! Ported in spirit from Longshot Launcher `src/players/profiles.rs`.
//!
//! A profile's `state/` folder is what run.sh calls `$state`. Activating a profile points `source/local` at it and
//! writes `source/run.conf` from its settings, so the unchanged upstream scripts use that profile's prefix and saves.
use std::fs;
use std::io::Read;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use crate::settings::SettingsValues;

/// `default`, or `p-` and eight lowercase hex digits (Longshot's scheme).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileId(String);

impl ProfileId {
    pub fn default_id() -> Self {
        Self("default".into())
    }

    /// Accepts only `default` or `p-xxxxxxxx`, so an id is always a safe folder name.
    pub fn parse(text: &str) -> Option<Self> {
        let ok = text == "default"
            || text.strip_prefix("p-").is_some_and(|hex| {
                hex.len() == 8
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            });
        ok.then(|| Self(text.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which Proton a profile runs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProtonChoice {
    /// The newest launcher-managed GE-Proton, updated with it.
    LatestGe,
    /// A specific folder (a launcher-managed version, a Steam compat tool, anything with `files/bin/wine`).
    Path { path: PathBuf },
}

/// profile.json. Unknown fields are kept when the launcher rewrites the file (`extra`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub name: String,
    /// `#rrggbb`.
    pub colour: String,
    /// The game dump folder (holds `game_scarlett_master.exe` and `shaders.rpf`).
    pub game_dir: Option<PathBuf>,
    pub proton: ProtonChoice,
    #[serde(default)]
    pub settings: SettingsValues,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Profile {
    pub fn new(id: ProfileId, name: &str) -> Self {
        Self {
            id,
            name: name.into(),
            colour: "#ff3d9a".into(),
            game_dir: None,
            proton: ProtonChoice::LatestGe,
            settings: SettingsValues::default(),
            extra: Default::default(),
        }
    }
}

pub struct ProfileStore<'a> {
    pub paths: &'a Paths,
}

impl ProfileStore<'_> {
    /// Every readable profile, sorted by name. A damaged profile.json is skipped and logged, never rewritten.
    pub fn list(&self) -> Result<Vec<Profile>> {
        let root = self.paths.profiles();
        if !root.exists() {
            return Ok(Vec::new());
        }
        let mut profiles = Vec::new();
        for entry in fs::read_dir(&root).with_context(|| format!("read {}", root.display()))? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(id) = entry.file_name().to_str().and_then(ProfileId::parse) else {
                continue;
            };
            match crate::fsx::read_json::<Profile>(&entry.path().join("profile.json")) {
                Ok(Some(profile)) if profile.id == id => profiles.push(profile),
                Ok(Some(_)) => eprintln!(
                    "Skipping damaged profile {}: profile id does not match directory",
                    id.as_str()
                ),
                Ok(None) => eprintln!(
                    "Skipping damaged profile {}: profile.json is missing",
                    id.as_str()
                ),
                Err(err) => eprintln!("Skipping damaged profile {}: {err:#}", id.as_str()),
            }
        }
        profiles.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(profiles)
    }

    pub fn load(&self, id: &ProfileId) -> Result<Profile> {
        let id = ProfileId::parse(id.as_str()).context("invalid profile id")?;
        crate::fsx::read_json(&self.paths.profile(&id).json())?.context("profile does not exist")
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        let dir = self.paths.profile(&profile.id);
        fs::create_dir_all(&dir.root)?;
        crate::fsx::write_json(&dir.json(), profile)
    }

    /// A new profile with a fresh `p-` id and its empty state folders.
    pub fn create(&self, name: &str) -> Result<Profile> {
        fs::create_dir_all(self.paths.profiles())?;
        let mut bytes = [0u8; 4];
        loop {
            fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
            let id = ProfileId(format!(
                "p-{:02x}{:02x}{:02x}{:02x}",
                bytes[0], bytes[1], bytes[2], bytes[3]
            ));
            let dir = self.paths.profile(&id);
            if fs::symlink_metadata(&dir.root).is_ok() {
                continue;
            }
            let profile = Profile::new(id, name);
            fs::create_dir_all(dir.state())?;
            ensure_state_dirs(&dir)?;
            self.save(&profile)?;
            return Ok(profile);
        }
    }

    /// Copies settings, and optionally the prefix and save data, into a new profile.
    pub fn duplicate(&self, id: &ProfileId, name: &str, with_state: bool) -> Result<Profile> {
        let mut profile = self.load(id)?;
        let new = self.create(name)?;
        let old = self.paths.profile(id);
        let dest = self.paths.profile(&new.id);
        profile.id = new.id.clone();
        profile.name = name.into();
        self.save(&profile)?;
        if with_state {
            for folder in ["prefix", "data"] {
                let src = old.state().join(folder);
                if fs::symlink_metadata(&src).is_ok() {
                    copy_tree_archive_safe(&src, &dest.state().join(folder))?;
                }
            }
        }
        Ok(profile)
    }

    /// Backs the profile up (backups::create, full) and checks the copy before removing the folder. The caller
    /// makes sure the profile is not in use.
    pub fn delete(&self, id: &ProfileId) -> Result<()> {
        let profiles = self.list()?;
        ensure!(
            profiles.len() > 1,
            "Cannot delete the last remaining profile"
        );
        let dir = self.paths.profile(id);
        ensure!(dir.root.is_dir(), "profile does not exist");
        ensure_state_dirs(&dir)?;
        let (sink, _) = crate::events::EventSink::collecting();
        let backup = crate::backups::create(
            self.paths,
            id,
            crate::backups::BackupKind::Full,
            crate::jobs::JobId::next(),
            &sink,
            &crate::jobs::CancelToken::new(),
        )?;
        crate::backups::verify_top_level(&backup.path, &["prefix", "data"])?;
        // The backup holds the prefix and saves; keep the profile's own settings (name, game folder, Proton,
        // run.conf choices) beside it, so nothing of the profile is lost.
        let mut settings = backup.path.clone().into_os_string();
        settings.push(".profile.json");
        fs::copy(dir.json(), &settings).context("keep the profile's settings beside its backup")?;
        fs::remove_dir_all(&dir.root).with_context(|| format!("remove profile {}", id.as_str()))?;
        Ok(())
    }

    /// Makes `id` the one the scripts use: `source/local` → its `state/` (new symlink, then rename over the old
    /// one), and `source/run.conf` = `run_conf` (the caller renders it with settings::render_run_conf). Creates the
    /// state folders. The caller makes sure no build or play is running.
    pub fn activate(&self, id: &ProfileId, run_conf: &str) -> Result<()> {
        let dir = self.paths.profile(id);
        ensure!(dir.root.is_dir(), "profile does not exist");
        ensure_state_dirs(&dir)?;
        let source = self.paths.source();
        fs::create_dir_all(&source)?;
        let link = self.paths.state_link();
        match fs::symlink_metadata(&link) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => bail!(
                "Refusing to replace source/local because it is a real directory; move your data yourself."
            ),
            Ok(meta) if !meta.file_type().is_symlink() => {
                bail!("Refusing to replace source/local because it is not a symlink.")
            }
            _ => {}
        }
        crate::fsx::write_atomic(&self.paths.run_conf(), run_conf.as_bytes())?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let temp = source.join(format!(".local-{}-{stamp}", std::process::id()));
        symlink(fs::canonicalize(dir.state())?, &temp)?;
        if let Err(e) = fs::rename(&temp, &link) {
            let _ = fs::remove_file(&temp);
            return Err(e.into());
        }
        Ok(())
    }

    pub fn ensure_default(&self) -> Result<Profile> {
        let profiles = self.list()?;
        if let Some(profile) = profiles
            .iter()
            .find(|profile| profile.id.as_str() == "default")
        {
            return Ok(profile.clone());
        }
        if let Some(profile) = profiles.into_iter().next() {
            return Ok(profile);
        }
        let id = ProfileId::default_id();
        let dir = self.paths.profile(&id);
        if fs::symlink_metadata(&dir.root).is_ok() {
            bail!(
                "The default profile folder exists but has no readable profile.json; it was left untouched."
            );
        }
        fs::create_dir_all(dir.state())?;
        ensure_state_dirs(&dir)?;
        let profile = Profile::new(id, &crate::i18n::tf("Profile {n}", &[("n", "1")]));
        self.save(&profile)?;
        Ok(profile)
    }
}

fn ensure_state_dirs(dir: &crate::paths::ProfilePaths) -> Result<()> {
    for path in [
        dir.state(),
        dir.game_data(),
        dir.game_cache(),
        dir.mesa_cache(),
        dir.vkd3d_cache(),
        dir.run_logs(),
    ] {
        fs::create_dir_all(path)?;
    }
    Ok(())
}

/// Copy without following links; `cp -a` preserves Unix mode bits and timestamps as well as symlinks.
fn copy_tree_archive_safe(from: &Path, to: &Path) -> Result<()> {
    let parent = to.parent().context("copy destination has no parent")?;
    fs::create_dir_all(parent)?;
    if fs::symlink_metadata(to).is_ok() {
        fs::remove_dir_all(to)?;
    }
    let status = std::process::Command::new("cp")
        .arg("-a")
        .arg("--")
        .arg(from)
        .arg(to)
        .status()
        .context("run cp -a")?;
    ensure!(
        status.success(),
        "cp -a failed while duplicating profile state"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(ProfileId::parse("default").is_some());
        assert!(ProfileId::parse("p-0a1b2c3d").is_some());
        for bad in ["", "p-", "p-0A1B2C3D", "p-123", "../x", "p-0a1b2c3d/.."] {
            assert!(ProfileId::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn profile_json_keeps_unknown_fields() {
        let text = r##"{"id":"default","name":"Me","colour":"#112233","game_dir":null,"proton":{"kind":"latestge"},"later":true}"##;
        let p: Profile = serde_json::from_str(text).unwrap();
        assert_eq!(p.extra.get("later"), Some(&serde_json::Value::Bool(true)));
        let back = serde_json::to_value(&p).unwrap();
        assert_eq!(back["later"], true);
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::testkit::TempHome;

    fn store(home: &TempHome) -> ProfileStore<'_> {
        ProfileStore { paths: &home.paths }
    }

    #[test]
    fn create_load_save_unknown_fields_and_unique_ids() {
        let home = TempHome::new();
        let store = store(&home);
        let mut a = store.create("Alpha").unwrap();
        let b = store.create("Beta").unwrap();
        assert_ne!(a.id, b.id);
        a.extra
            .insert("future".into(), serde_json::json!({"enabled":true}));
        store.save(&a).unwrap();
        assert_eq!(store.load(&a.id).unwrap().extra["future"]["enabled"], true);
        assert_eq!(
            store
                .list()
                .unwrap()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "Beta"]
        );
        let defaults = store.paths.profile(&a.id);
        for p in [
            defaults.game_data(),
            defaults.game_cache(),
            defaults.mesa_cache(),
            defaults.vkd3d_cache(),
            defaults.run_logs(),
        ] {
            assert!(p.is_dir());
        }
        assert!(!defaults.prefix().exists());
    }

    #[test]
    fn damaged_profile_is_skipped_and_not_rewritten() {
        let home = TempHome::new();
        let store = store(&home);
        let id = ProfileId::default_id();
        let pp = store.paths.profile(&id);
        fs::create_dir_all(&pp.root).unwrap();
        fs::write(pp.json(), b"not json").unwrap();
        let before = fs::read(pp.json()).unwrap();
        assert!(store.list().unwrap().is_empty());
        assert_eq!(fs::read(pp.json()).unwrap(), before);
    }

    #[test]
    fn duplicate_copies_settings_and_optional_state_links() {
        let home = TempHome::new();
        let store = store(&home);
        let original = store.create("Original").unwrap();
        let pp = store.paths.profile(&original.id);
        fs::create_dir_all(pp.prefix().join("dosdevices")).unwrap();
        fs::write(pp.game_data().join("save.bin"), b"save").unwrap();
        #[cfg(unix)]
        symlink("/", pp.prefix().join("dosdevices/z:")).unwrap();
        let mut updated = original.clone();
        updated
            .extra
            .insert("preserve".into(), serde_json::json!(42));
        store.save(&updated).unwrap();
        let no_state = store.duplicate(&original.id, "No state", false).unwrap();
        assert!(
            !store
                .paths
                .profile(&no_state.id)
                .game_data()
                .join("save.bin")
                .exists()
        );
        let copied = store.duplicate(&original.id, "Copy", true).unwrap();
        let copied_paths = store.paths.profile(&copied.id);
        assert_eq!(
            fs::read(copied_paths.game_data().join("save.bin")).unwrap(),
            b"save"
        );
        assert_eq!(copied.extra["preserve"], 42);
        #[cfg(unix)]
        assert!(
            fs::symlink_metadata(copied_paths.prefix().join("dosdevices/z:"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn delete_backs_up_before_removal_and_refuses_last_profile() {
        let home = TempHome::new();
        let store = store(&home);
        let first = store.ensure_default().unwrap();
        assert_eq!(first.name, "Profile 1");
        assert!(store.delete(&first.id).is_err());
        let second = store.create("Second").unwrap();
        store.delete(&second.id).unwrap();
        let kept = crate::backups::list(&home.paths, &second.id).unwrap();
        let mut settings = kept[0].path.clone().into_os_string();
        settings.push(".profile.json");
        assert!(
            fs::read_to_string(&settings)
                .unwrap()
                .contains("\"Second\"")
        );
        assert!(!store.paths.profile(&second.id).root.exists());
        assert_eq!(
            crate::backups::list(&home.paths, &second.id).unwrap().len(),
            1
        );
        assert!(store.delete(&first.id).is_err());
    }

    #[test]
    fn ensure_default_prefers_default_then_first_profile_by_name() {
        let home = TempHome::new();
        let store = store(&home);
        store.create("Zulu").unwrap();
        let couch = store.create("Couch").unwrap();
        assert_eq!(store.ensure_default().unwrap().id, couch.id);

        let default = Profile::new(ProfileId::default_id(), "Player 1");
        store.save(&default).unwrap();
        assert_eq!(store.ensure_default().unwrap().id, ProfileId::default_id());
    }

    #[test]
    fn activation_writes_conf_and_atomically_retargets_state_link() {
        let home = TempHome::new();
        let store = store(&home);
        let a = store.create("A").unwrap();
        let b = store.create("B").unwrap();
        store.activate(&a.id, "GAME='/a'\n").unwrap();
        assert_eq!(
            fs::read_to_string(home.paths.run_conf()).unwrap(),
            "GAME='/a'\n"
        );
        assert_eq!(
            fs::read_link(home.paths.state_link()).unwrap(),
            fs::canonicalize(home.paths.profile(&a.id).state()).unwrap()
        );
        store.activate(&b.id, "GAME='/b'\n").unwrap();
        assert_eq!(
            fs::read_link(home.paths.state_link()).unwrap(),
            fs::canonicalize(home.paths.profile(&b.id).state()).unwrap()
        );
        assert_eq!(fs::read_dir(home.paths.source()).unwrap().count(), 2);
    }

    #[test]
    fn activation_refuses_real_source_local_directory() {
        let home = TempHome::new();
        let store = store(&home);
        let p = store.ensure_default().unwrap();
        fs::create_dir_all(home.paths.state_link()).unwrap();
        fs::write(home.paths.state_link().join("user-data"), b"keep").unwrap();
        assert!(
            store
                .activate(&p.id, "GAME='x'\n")
                .unwrap_err()
                .to_string()
                .contains("real directory")
        );
        assert_eq!(
            fs::read(home.paths.state_link().join("user-data")).unwrap(),
            b"keep"
        );
    }
}
