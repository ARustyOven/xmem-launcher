//! Proton discovery and managed GE-Proton installs.
//!
//! GE-Proton releases come from github.com/GloriousEggroll/proton-ge-custom. Downloads are verified before they are
//! unpacked into `data/proton/GE-ProtonX-Y`; an existing install is left untouched until extraction succeeds.
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha512};

use crate::events::{Event, EventSink};
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;

/// The oldest GE-Proton with the view-tree wineserver fixes VIctory needs. Older ones, and non-GE Protons, run with
/// a warning.
pub const MIN_GE: GeVersion = GeVersion {
    major: 11,
    minor: 15,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeVersion {
    pub major: u32,
    pub minor: u32,
}

impl GeVersion {
    /// `GE-Proton11-15` (also inside a `version` file line, after the timestamp).
    pub fn parse(text: &str) -> Option<Self> {
        let token = text
            .split_whitespace()
            .find(|word| word.starts_with("GE-Proton"))?;
        let rest = token.strip_prefix("GE-Proton")?;
        let (major, minor) = rest.split_once('-')?;
        Some(Self {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    pub fn name(&self) -> String {
        format!("GE-Proton{}-{}", self.major, self.minor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtonOrigin {
    /// Downloaded by the launcher into `data/proton/`.
    Managed,
    /// A Steam/system compatibility tool.
    CompatTool,
    /// Valve's Protons under `steamapps/common`.
    SteamApp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtonInstall {
    pub name: String,
    pub path: PathBuf,
    pub origin: ProtonOrigin,
    /// `None`: not a GE-Proton (or its version is unreadable).
    pub ge: Option<GeVersion>,
}

impl ProtonInstall {
    /// Below MIN_GE or not GE.
    pub fn warns(&self) -> bool {
        self.ge.is_none_or(|v| v < MIN_GE)
    }
}

/// `true` when `dir` is a usable Proton (`files/bin/wine` is executable), as env.sh checks.
pub fn is_proton(dir: &Path) -> bool {
    let wine = dir.join("files/bin/wine");
    if !wine.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(wine).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Every Proton found: managed ones first, newest first, then compat tools and Steam's. `home` is `$HOME`.
pub fn detect(paths: &Paths, home: &Path) -> Vec<ProtonInstall> {
    detect_with_roots(
        paths,
        home,
        &[
            home.join(".local/share/Steam/compatibilitytools.d"),
            home.join(".steam/root/compatibilitytools.d"),
            PathBuf::from("/usr/share/steam/compatibilitytools.d"),
        ],
    )
}

fn detect_with_roots(paths: &Paths, home: &Path, system_roots: &[PathBuf]) -> Vec<ProtonInstall> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut managed = read_installs(&paths.protons(), ProtonOrigin::Managed);
    managed.sort_by(|a, b| b.ge.cmp(&a.ge).then_with(|| a.name.cmp(&b.name)));
    for item in managed {
        add_unique(item, &mut found, &mut seen);
    }
    for root in system_roots {
        for item in read_installs(root, ProtonOrigin::CompatTool) {
            add_unique(item, &mut found, &mut seen);
        }
    }
    let valve = home.join(".local/share/Steam/steamapps/common");
    for item in read_installs(&valve, ProtonOrigin::SteamApp) {
        add_unique(item, &mut found, &mut seen);
    }
    found
}

fn read_installs(root: &Path, origin: ProtonOrigin) -> Vec<ProtonInstall> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if !path.is_dir() || !is_proton(&path) {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let ge = fs::read_to_string(path.join("version"))
                .ok()
                .and_then(|v| GeVersion::parse(&v))
                .or_else(|| GeVersion::parse(&name));
            Some(ProtonInstall {
                name,
                path,
                origin,
                ge,
            })
        })
        .collect()
}

fn add_unique(item: ProtonInstall, found: &mut Vec<ProtonInstall>, seen: &mut HashSet<PathBuf>) {
    let key = fs::canonicalize(&item.path).unwrap_or_else(|_| item.path.clone());
    if seen.insert(key) {
        found.push(item);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeRelease {
    pub version: GeVersion,
    /// The tarball's name without `.tar.gz`, which is also its top folder: `GE-Proton11-16-x86_64` since GE-Proton
    /// 11-16 ships one per architecture, `GE-Proton11-15` before.
    pub asset: String,
    pub tarball_url: String,
    pub sha512_url: String,
    pub bytes: u64,
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    assets: Vec<ReleaseAsset>,
}
#[derive(Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    size: Option<u64>,
}

/// The x86_64 tarball: `GE-Proton<v>-x86_64.tar.gz` since 11-16, `GE-Proton<v>.tar.gz` before. The launcher is
/// x86_64 only, so the aarch64 one is never taken.
fn release_tarball(assets: &[ReleaseAsset]) -> Result<(&ReleaseAsset, GeVersion)> {
    assets
        .iter()
        .find_map(|asset| {
            let base = asset
                .name
                .strip_prefix("GE-Proton")?
                .strip_suffix(".tar.gz")?;
            let plain = base.strip_suffix("-x86_64").unwrap_or(base);
            let (major, minor) = plain.split_once('-')?;
            Some((
                asset,
                GeVersion {
                    major: major.parse().ok()?,
                    minor: minor.parse().ok()?,
                },
            ))
        })
        .context("the latest GE-Proton release has no x86_64 tarball")
}

fn parse_release_json(body: &[u8]) -> Result<GeRelease> {
    let release: ReleaseJson = serde_json::from_slice(body).context("parse GitHub release JSON")?;
    let (archive, version) = release_tarball(&release.assets)?;
    let name = archive.name.strip_suffix(".tar.gz").unwrap();
    let checksum_name = format!("{name}.sha512sum");
    let checksum = release
        .assets
        .iter()
        .find(|a| a.name == checksum_name)
        .context("latest release has no matching SHA-512 checksum")?;
    Ok(GeRelease {
        version,
        asset: name.to_owned(),
        tarball_url: archive.browser_download_url.clone(),
        sha512_url: checksum.browser_download_url.clone(),
        bytes: archive.size.unwrap_or(0),
    })
}

/// The newest GE-Proton release (GitHub API, unauthenticated, ETag-cached under the cache root).
pub fn latest_release(paths: &Paths) -> Result<GeRelease> {
    latest_release_at(
        paths,
        "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases/latest",
    )
}

fn latest_release_at(paths: &Paths, api_url: &str) -> Result<GeRelease> {
    let cache_path = paths.cache.join("proton-release.json");
    let etag_path = paths.cache.join("proton-release.etag");
    let cached = fs::read(&cache_path).ok();
    let etag = fs::read_to_string(&etag_path).ok();
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(30))
        .build();
    let mut request = agent
        .get(api_url)
        .set("User-Agent", "xmem-launcher")
        .set("Accept", "application/vnd.github+json");
    if let Some(tag) = etag.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        request = request.set("If-None-Match", tag);
    }
    let body = match request.call() {
        // ureq hands back every status below 400 as a response: Not Modified means the cached release is current.
        Ok(response) if response.status() == 304 => {
            cached.context("GitHub returned 304 but no cached release exists")?
        }
        Ok(response) => {
            let new_etag = response.header("ETag").map(str::to_owned);
            let mut bytes = Vec::new();
            response
                .into_reader()
                .read_to_end(&mut bytes)
                .context("read GitHub release response")?;
            // Validate before replacing a usable cache.
            parse_release_json(&bytes)?;
            crate::fsx::write_atomic(&cache_path, &bytes)?;
            if let Some(value) = new_etag {
                crate::fsx::write_atomic(&etag_path, value.as_bytes())?;
            }
            bytes
        }
        Err(error) => return Err(error).context("request latest GE-Proton release"),
    };
    parse_release_json(&body)
}

/// Downloads, verifies and unpacks a release into `data/proton/`, sending Progress events. Resumes a partial
/// download; never leaves a half-unpacked folder under its final name.
pub fn install(
    paths: &Paths,
    release: &GeRelease,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<ProtonInstall> {
    fs::create_dir_all(paths.downloads()).context("create Proton downloads directory")?;
    fs::create_dir_all(paths.protons()).context("create managed Proton directory")?;
    let name = release.version.name();
    let asset = &release.asset;
    let archive = paths.downloads().join(format!("{asset}.tar.gz"));
    let part = paths.downloads().join(format!("{asset}.tar.gz.part"));
    let checksum_path = paths.downloads().join(format!("{asset}.sha512sum"));
    check_cancel(cancel)?;
    download_resumable(
        &release.tarball_url,
        &part,
        release.bytes,
        job,
        sink,
        cancel,
    )?;
    check_cancel(cancel)?;
    download_to_file(&release.sha512_url, &checksum_path, cancel)?;
    let expected = parse_checksum(
        &fs::read_to_string(&checksum_path)?,
        &format!("{asset}.tar.gz"),
    )?;
    let actual = hash_file(&part)?;
    ensure!(
        actual.eq_ignore_ascii_case(&expected),
        "GE-Proton SHA-512 checksum does not match"
    );
    fs::rename(&part, &archive).with_context(|| format!("verify archive {}", part.display()))?;

    let final_dir = paths.protons().join(&name);
    let partial = paths.protons().join(format!(".{name}.partial"));
    if final_dir.exists() {
        bail!("{name} is already installed");
    }
    remove_if_exists(&partial)?;
    let extraction = unpack_release(&archive, &partial, asset);
    if let Err(error) = extraction {
        let _ = remove_if_exists(&partial);
        return Err(error);
    }
    if !is_proton(&partial) {
        let _ = remove_if_exists(&partial);
        bail!("downloaded GE-Proton is missing executable files/bin/wine");
    }
    if let Err(error) = fs::rename(&partial, &final_dir) {
        let _ = remove_if_exists(&partial);
        return Err(error).with_context(|| format!("install {}", final_dir.display()));
    }
    let _ = fs::remove_file(&archive);
    let _ = fs::remove_file(&checksum_path);
    Ok(ProtonInstall {
        name,
        path: final_dir,
        origin: ProtonOrigin::Managed,
        ge: Some(release.version),
    })
}

fn check_cancel(cancel: &CancelToken) -> Result<()> {
    if cancel.is_cancelled() {
        bail!("Proton install cancelled");
    }
    Ok(())
}

fn download_resumable(
    url: &str,
    path: &Path,
    total_hint: u64,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<()> {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(300))
        .build();
    let mut done = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if total_hint > 0 && done == total_hint {
        return Ok(());
    }
    if total_hint > 0 && done > total_hint {
        done = 0;
    }
    let mut request = agent.get(url);
    if done > 0 {
        request = request.set("Range", &format!("bytes={done}-"));
    }
    let response = request
        .call()
        .map_err(|e| anyhow::anyhow!("download GE-Proton archive: {e}"))?;
    let status = response.status();
    if done > 0 && status != 206 {
        done = 0;
    }
    ensure!(
        status == 200 || status == 206,
        "unexpected archive response status {status}"
    );
    let total = response
        .header("Content-Range")
        .and_then(parse_content_range_total)
        .or_else(|| {
            response
                .header("Content-Length")
                .and_then(|x| x.parse::<u64>().ok())
                .map(|n| n + done)
        })
        .filter(|n| *n > 0)
        .unwrap_or(total_hint);
    let mut options = OpenOptions::new();
    options.create(true).write(true);
    if done == 0 {
        options.truncate(true);
    } else {
        options.append(true);
    }
    let mut output = options.open(path)?;
    let mut reader = response.into_reader();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let count = reader.read(&mut buffer).context("read GE-Proton archive")?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        done += count as u64;
        sink.send(Event::Progress { job, done, total });
    }
    output.sync_all()?;
    Ok(())
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.parse().ok()
}

fn download_to_file(url: &str, path: &Path, cancel: &CancelToken) -> Result<()> {
    check_cancel(cancel)?;
    let response = ureq::get(url)
        .set("User-Agent", "xmem-launcher")
        .call()
        .map_err(|e| anyhow::anyhow!("download GE-Proton checksum: {e}"))?;
    let mut bytes = Vec::new();
    response.into_reader().read_to_end(&mut bytes)?;
    check_cancel(cancel)?;
    crate::fsx::write_atomic(path, &bytes)
}

fn parse_checksum(text: &str, expected_name: &str) -> Result<String> {
    let line = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .context("checksum file is empty")?;
    let mut fields = line.split_whitespace();
    let digest = fields.next().context("checksum is missing hash")?;
    let filename = fields
        .next()
        .unwrap_or(expected_name)
        .trim_start_matches('*');
    ensure!(
        filename == expected_name,
        "checksum names unexpected archive {filename}"
    );
    ensure!(
        digest.len() == 128 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "checksum is not a SHA-512 digest"
    );
    Ok(digest.to_owned())
}

fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha512::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {
            fs::remove_dir_all(path).with_context(|| format!("remove {}", path.display()))
        }
        Ok(_) => fs::remove_file(path).with_context(|| format!("remove {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn safe_relative(path: &Path) -> Result<PathBuf> {
    ensure!(!path.is_absolute(), "archive contains an absolute path");
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => bail!("archive path escapes extraction root"),
        }
    }
    Ok(clean)
}

fn unpack_release(archive_path: &Path, destination: &Path, expected_top: &str) -> Result<()> {
    fs::create_dir_all(destination)?;
    let input = File::open(archive_path)?;
    let mut archive = tar::Archive::new(GzDecoder::new(input));
    let mut links = Vec::new();
    for item in archive.entries()? {
        let mut entry = item?;
        let raw_path = entry.path()?.into_owned();
        let relative = safe_relative(&raw_path)?;
        let mut components = relative.components();
        ensure!(
            components.next().and_then(|c| c.as_os_str().to_str()) == Some(expected_top),
            "archive top folder must be {expected_top}/"
        );
        let stripped: PathBuf = components.collect();
        if stripped.as_os_str().is_empty() {
            continue;
        }
        let target = destination.join(&stripped);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(&target)?;
        } else if kind.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .or_else(|e| {
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        OpenOptions::new().write(true).truncate(true).open(&target)
                    } else {
                        Err(e)
                    }
                })?;
            std::io::copy(&mut entry, &mut output)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.header().mode().unwrap_or(0o644) & 0o777;
                fs::set_permissions(&target, fs::Permissions::from_mode(mode))?;
            }
        } else if kind.is_symlink() || kind.is_hard_link() {
            let link_raw = entry
                .link_name()?
                .context("archive link has no target")?
                .into_owned();
            let normalized = if kind.is_symlink() {
                normalize_link(&stripped, &link_raw)?
            } else {
                let link_relative = safe_relative(&link_raw)?;
                let mut link_components = link_relative.components();
                ensure!(
                    link_components.next().and_then(|c| c.as_os_str().to_str())
                        == Some(expected_top),
                    "archive hard link escapes extraction root"
                );
                link_components.collect()
            };
            links.push((stripped, normalized, kind.is_symlink()));
        } else {
            bail!("archive contains an unsupported special entry");
        }
    }
    // Create links after regular files so an archive symlink can never redirect a later extraction write.
    for (link_path, target_path, symlink) in links {
        let link = destination.join(link_path);
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        if symlink {
            #[cfg(unix)]
            std::os::unix::fs::symlink(target_path, link)?;
            #[cfg(not(unix))]
            bail!("symlinks are unsupported on this platform");
        } else {
            let source = destination.join(target_path);
            ensure!(
                source.starts_with(destination) && source.is_file(),
                "archive hard link target is invalid"
            );
            fs::hard_link(source, link)?;
        }
    }
    Ok(())
}

fn normalize_link(link_path: &Path, target: &Path) -> Result<PathBuf> {
    ensure!(!target.is_absolute(), "archive symlink target is absolute");
    let mut components: Vec<std::ffi::OsString> = link_path
        .parent()
        .unwrap_or(Path::new(""))
        .components()
        .filter_map(|c| match c {
            Component::Normal(v) => Some(v.to_os_string()),
            _ => None,
        })
        .collect();
    for component in target.components() {
        match component {
            Component::Normal(part) => components.push(part.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                ensure!(
                    components.pop().is_some(),
                    "archive symlink escapes extraction root"
                );
            }
            _ => bail!("archive symlink escapes extraction root"),
        }
    }
    Ok(components.iter().collect())
}

/// Remove a launcher-managed Proton. `name` must identify a direct child of `paths.protons()`.
pub fn remove_managed(paths: &Paths, name: &str) -> Result<()> {
    let name_path = Path::new(name);
    ensure!(
        name_path.components().count() == 1
            && matches!(name_path.components().next(), Some(Component::Normal(_))),
        "managed Proton name must be a single folder name"
    );
    let root =
        fs::canonicalize(paths.protons()).context("managed Proton directory does not exist")?;
    let candidate = paths.protons().join(name_path);
    ensure!(
        !fs::symlink_metadata(&candidate)
            .context("managed Proton does not exist")?
            .file_type()
            .is_symlink(),
        "refusing to remove a symlink as a managed Proton"
    );
    let resolved = fs::canonicalize(&candidate).context("managed Proton does not exist")?;
    ensure!(
        resolved.parent() == Some(root.as_path()),
        "refusing to remove a path outside the managed Proton directory"
    );
    fs::remove_dir_all(resolved).context("remove managed Proton")
}

/// What "Latest GE-Proton" runs: the newest GE-Proton11-15 or newer on this computer, whether the launcher
/// downloaded it or Steam has it as a compatibility tool. On a tie the launcher's own copy wins. `None` means there is
/// none yet and the launcher offers to download one.
pub fn newest_ge(paths: &Paths, home: &Path) -> Option<ProtonInstall> {
    newest_ge_in(detect(paths, home))
}

fn newest_ge_in(installs: Vec<ProtonInstall>) -> Option<ProtonInstall> {
    installs.into_iter().filter(|p| !p.warns()).max_by(|a, b| {
        a.ge.cmp(&b.ge).then_with(|| {
            (a.origin == ProtonOrigin::Managed).cmp(&(b.origin == ProtonOrigin::Managed))
        })
    })
}

/// The home folder whose Steam compatibility tools count (`XMEM_LAUNCHER_PROTON_HOME` overrides HOME for review
/// renders).
pub fn steam_home() -> PathBuf {
    std::env::var_os("XMEM_LAUNCHER_PROTON_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// "Latest GE-Proton" and every other Proton on this computer, without the one Latest already is, so the list never
/// shows the same install twice.
pub fn detect_besides_latest(
    paths: &Paths,
    home: &Path,
) -> (Option<ProtonInstall>, Vec<ProtonInstall>) {
    let all = detect(paths, home);
    let latest = newest_ge_in(all.clone());
    let others = all
        .into_iter()
        .filter(|p| latest.as_ref().is_none_or(|l| l.path != p.path))
        .collect();
    (latest, others)
}

/// A profile set to the very folder Latest resolves to is shown, and saved, as Latest.
pub fn as_latest_if_same(
    choice: crate::profiles::ProtonChoice,
    latest: Option<&ProtonInstall>,
) -> crate::profiles::ProtonChoice {
    match &choice {
        crate::profiles::ProtonChoice::Path { path } if latest.is_some_and(|l| &l.path == path) => {
            crate::profiles::ProtonChoice::LatestGe
        }
        _ => choice,
    }
}

/// The newest GE-Proton for this process's HOME.
pub fn newest_ge_here(paths: &Paths) -> Option<ProtonInstall> {
    newest_ge(paths, &steam_home())
}

/// The second line under "Latest GE-Proton": which copy it is and where it came from.
pub fn latest_ge_detail(latest: Option<&ProtonInstall>) -> String {
    match latest {
        None => crate::i18n::t("Not downloaded yet: the launcher downloads and updates it"),
        Some(install) => {
            let version = install
                .ge
                .map_or_else(|| install.name.clone(), |v| v.name());
            let template = match install.origin {
                ProtonOrigin::Managed => "{version} · Downloaded by the launcher",
                ProtonOrigin::CompatTool => "{version} · Steam compatibility tool",
                ProtonOrigin::SteamApp => "{version} · Steam",
            };
            crate::i18n::tf(template, &[("version", &version)])
        }
    }
}

/// Newest valid launcher-managed Proton, if any.
pub fn newest_managed(paths: &Paths) -> Option<ProtonInstall> {
    let mut items = read_installs(&paths.protons(), ProtonOrigin::Managed);
    items.sort_by(|a, b| b.ge.cmp(&a.ge).then_with(|| a.name.cmp(&b.name)));
    items.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::PermissionsExt;
    use std::thread;

    #[test]
    fn a_choice_of_the_latest_folder_reads_as_latest() {
        use crate::profiles::ProtonChoice;
        let latest = ProtonInstall {
            name: "Proton-GE Latest".into(),
            path: PathBuf::from("/steam/Proton-GE Latest"),
            origin: ProtonOrigin::CompatTool,
            ge: GeVersion::parse("GE-Proton11-15"),
        };
        let same = ProtonChoice::Path {
            path: latest.path.clone(),
        };
        assert_eq!(
            as_latest_if_same(same, Some(&latest)),
            ProtonChoice::LatestGe
        );
        let other = ProtonChoice::Path {
            path: PathBuf::from("/steam/Proton-CachyOS"),
        };
        assert_eq!(as_latest_if_same(other.clone(), Some(&latest)), other);
        assert_eq!(as_latest_if_same(other.clone(), None), other);
    }

    #[test]
    fn latest_ge_is_the_newest_usable_ge_anywhere() {
        let install = |name: &str, origin: ProtonOrigin| ProtonInstall {
            name: name.into(),
            path: PathBuf::from(format!("/{name}")),
            origin,
            ge: GeVersion::parse(name),
        };
        let steam = install("GE-Proton11-20", ProtonOrigin::CompatTool);
        let old = install("GE-Proton10-25", ProtonOrigin::CompatTool);
        let managed = install("GE-Proton11-15", ProtonOrigin::Managed);
        assert_eq!(
            newest_ge_in(vec![managed.clone(), steam.clone(), old.clone()]),
            Some(steam.clone())
        );
        assert_eq!(newest_ge_in(vec![old.clone()]), None);
        let tie = install("GE-Proton11-20", ProtonOrigin::Managed);
        assert_eq!(newest_ge_in(vec![steam, tie.clone()]), Some(tie));
    }

    #[test]
    fn ge_versions() {
        assert_eq!(GeVersion::parse("GE-Proton11-15"), Some(MIN_GE));
        assert_eq!(
            GeVersion::parse("1764500000 GE-Proton12-2\n").map(|v| v.name()),
            Some("GE-Proton12-2".into())
        );
        assert!(GeVersion::parse("GE-Proton11-9").unwrap() < MIN_GE);
        assert!(GeVersion::parse("GE-Proton11-16").unwrap() > MIN_GE);
        assert_eq!(GeVersion::parse("Proton 9.0"), None);
        assert_eq!(GeVersion::parse("proton-cachyos-slr"), None);
    }

    fn paths(root: &Path) -> Paths {
        Paths::new(
            root.join("data"),
            root.join("cache"),
            crate::paths::InstallMode::Development,
        )
    }
    fn make_proton(path: &Path, version: &str) {
        let wine = path.join("files/bin/wine");
        fs::create_dir_all(wine.parent().unwrap()).unwrap();
        fs::write(wine, "wine").unwrap();
        fs::set_permissions(
            path.join("files/bin/wine"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        if !version.is_empty() {
            fs::write(path.join("version"), version).unwrap();
        }
    }

    #[test]
    fn detects_fake_tree_and_deduplicates_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("fake-home");
        let p = paths(temp.path());
        make_proton(
            &p.protons().join("GE-Proton11-15"),
            "1764500000 GE-Proton11-15",
        );
        make_proton(
            &p.protons().join("GE-Proton12-2"),
            "1764500000 GE-Proton12-2",
        );
        let compat = home.join(".local/share/Steam/compatibilitytools.d");
        make_proton(&compat.join("GE-Proton Latest"), "1764500000 GE-Proton13-1");
        make_proton(&compat.join("broken"), "");
        fs::remove_file(compat.join("broken/files/bin/wine")).unwrap();
        let valve = home.join(".local/share/Steam/steamapps/common/Proton - Experimental");
        make_proton(&valve, "Proton - Experimental");
        let root2 = temp.path().join("other-compat");
        fs::create_dir_all(&root2).unwrap();
        std::os::unix::fs::symlink(compat.join("GE-Proton Latest"), root2.join("duplicate"))
            .unwrap();
        let all = detect_with_roots(&p, &home, &[compat, root2]);
        assert_eq!(
            all.len(),
            4,
            "two managed, one compat path despite symlink, and Valve"
        );
        assert_eq!(all[0].name, "GE-Proton12-2");
        assert_eq!(all[1].name, "GE-Proton11-15");
        assert_eq!(
            all[2].ge,
            Some(GeVersion {
                major: 13,
                minor: 1
            })
        );
        assert_eq!(all[3].origin, ProtonOrigin::SteamApp);
    }

    #[test]
    fn parses_release_api_fixture() {
        let fixture = br#"{"assets":[{"name":"GE-Proton11-15.tar.gz","size":1234,"browser_download_url":"http://fixture/ge.tar.gz"},{"name":"GE-Proton11-15.sha512sum","size":128,"browser_download_url":"http://fixture/ge.sha512sum"}]}"#;
        let release = parse_release_json(fixture).unwrap();
        assert_eq!(release.version, MIN_GE);
        assert_eq!(release.bytes, 1234);
        assert_eq!(release.sha512_url, "http://fixture/ge.sha512sum");
    }

    #[test]
    fn picks_the_x86_64_tarball_from_a_per_architecture_release() {
        let fixture = br#"{"assets":[
            {"name":"GE-Proton11-16-aarch64.sha512sum","size":1,"browser_download_url":"http://fixture/arm.sha512sum"},
            {"name":"GE-Proton11-16-aarch64.tar.gz","size":1,"browser_download_url":"http://fixture/arm.tar.gz"},
            {"name":"GE-Proton11-16-x86_64.sha512sum","size":1,"browser_download_url":"http://fixture/x86.sha512sum"},
            {"name":"GE-Proton11-16-x86_64.tar.gz","size":99,"browser_download_url":"http://fixture/x86.tar.gz"}]}"#;
        let release = parse_release_json(fixture).unwrap();
        assert_eq!(
            release.version,
            GeVersion {
                major: 11,
                minor: 16
            }
        );
        assert_eq!(release.asset, "GE-Proton11-16-x86_64");
        assert_eq!(release.tarball_url, "http://fixture/x86.tar.gz");
        assert_eq!(release.sha512_url, "http://fixture/x86.sha512sum");
        let arm_only = br#"{"assets":[{"name":"GE-Proton11-16-aarch64.tar.gz","size":1,"browser_download_url":"http://fixture/arm.tar.gz"}]}"#;
        assert!(parse_release_json(arm_only).is_err());
    }

    #[test]
    fn installs_a_per_architecture_tarball_under_its_version() {
        let temp = tempfile::tempdir().unwrap();
        let tarpath = temp.path().join("fixture.tar.gz");
        archive(
            &tarpath,
            &[("GE-Proton11-15-x86_64/files/bin/wine", b"wine", 0o755)],
        );
        let bytes = fs::read(&tarpath).unwrap();
        let installed =
            install_asset(temp.path(), bytes, false, false, "GE-Proton11-15-x86_64").unwrap();
        assert_eq!(installed.name, "GE-Proton11-15");
        assert!(installed.path.ends_with("GE-Proton11-15"));
        assert!(installed.path.join("files/bin/wine").is_file());
    }

    fn archive(path: &Path, payload: &[(&str, &[u8], u32)]) {
        let file = File::create(path).unwrap();
        let encoder = flate2::GzBuilder::new().write(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        for (name, bytes, mode) in payload {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            tar.append_data(&mut header, *name, *bytes).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn unsafe_path_archive(path: &Path, name: &str) {
        let file = File::create(path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        let name_bytes = name.as_bytes();
        header.as_mut_bytes()[..name_bytes.len()].copy_from_slice(name_bytes);
        header.set_size(3);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append(&header, b"bad".as_slice()).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn serve_once(
        listener: TcpListener,
        body: Vec<u8>,
        checksum: String,
        resume: bool,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let mut got_range = false;
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let request = read_request(&mut stream);
                if request.starts_with("GET /archive") {
                    let range = request.to_ascii_lowercase().contains("range: bytes=");
                    got_range |= range;
                    let start = if range { body.len() / 2 } else { 0 };
                    let status = if range {
                        "206 Partial Content"
                    } else {
                        "200 OK"
                    };
                    let range_header = if range {
                        format!(
                            "Content-Range: bytes {start}-{}/{}\r\n",
                            body.len() - 1,
                            body.len()
                        )
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\n{range_header}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len() - start
                    );
                    if resume && !range {
                        let _ = stream.write_all(&body[..start]);
                    } else {
                        let _ = stream.write_all(&body[start..]);
                    }
                } else if request.starts_with("GET /checksum") {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        checksum.len(),
                        checksum
                    );
                }
            }
            if resume {
                assert!(got_range, "install did not issue a Range request");
            }
        })
    }
    fn read_request(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 1024];
        while !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }
    fn install_fixture(
        root: &Path,
        tarbytes: Vec<u8>,
        mismatch: bool,
        resume: bool,
    ) -> Result<ProtonInstall> {
        install_asset(root, tarbytes, mismatch, resume, "GE-Proton11-15")
    }

    fn install_asset(
        root: &Path,
        tarbytes: Vec<u8>,
        mismatch: bool,
        resume: bool,
        asset: &str,
    ) -> Result<ProtonInstall> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let hash = if mismatch {
            "0".repeat(128)
        } else {
            format!("{:x}", Sha512::digest(&tarbytes))
        };
        let checksum = format!("{hash}  {asset}.tar.gz\n");
        let handle = serve_once(listener, tarbytes.clone(), checksum, resume);
        let release = GeRelease {
            version: MIN_GE,
            asset: asset.to_owned(),
            tarball_url: format!("http://{addr}/archive"),
            sha512_url: format!("http://{addr}/checksum"),
            bytes: tarbytes.len() as u64,
        };
        let (sink, _) = EventSink::collecting();
        let result = install(&paths(root), &release, JobId(1), &sink, &CancelToken::new());
        handle.join().unwrap();
        result
    }

    #[test]
    fn install_resumes_verifies_extracts_and_cleans_archive() {
        let temp = tempfile::tempdir().unwrap();
        let tarpath = temp.path().join("fixture.tar.gz");
        archive(
            &tarpath,
            &[
                ("GE-Proton11-15/files/bin/wine", b"wine", 0o755),
                (
                    "GE-Proton11-15/version",
                    b"1764500000 GE-Proton11-15\n",
                    0o644,
                ),
            ],
        );
        let bytes = fs::read(&tarpath).unwrap();
        // Seed an incomplete download to exercise the HTTP Range path. The fixture server returns the requested suffix.
        let p = paths(temp.path());
        fs::create_dir_all(p.downloads()).unwrap();
        fs::write(
            p.downloads().join("GE-Proton11-15.tar.gz.part"),
            &bytes[..bytes.len() / 2],
        )
        .unwrap();
        let installed = install_fixture(temp.path(), bytes, false, true).unwrap();
        assert!(is_proton(&installed.path));
        assert!(!p.downloads().join("GE-Proton11-15.tar.gz").exists());
    }

    #[test]
    fn checksum_mismatch_and_unsafe_paths_leave_no_final_install() {
        let temp = tempfile::tempdir().unwrap();
        let tarpath = temp.path().join("fixture.tar.gz");
        archive(
            &tarpath,
            &[("GE-Proton11-15/files/bin/wine", b"wine", 0o755)],
        );
        let bytes = fs::read(&tarpath).unwrap();
        assert!(install_fixture(temp.path(), bytes.clone(), true, false).is_err());
        assert!(!paths(temp.path()).protons().join("GE-Proton11-15").exists());
        for unsafe_name in ["../x", "/absolute/x"] {
            unsafe_path_archive(&tarpath, unsafe_name);
            let malicious = fs::read(&tarpath).unwrap();
            assert!(install_fixture(temp.path(), malicious, false, false).is_err());
            assert!(!paths(temp.path()).protons().join("GE-Proton11-15").exists());
        }
    }

    #[test]
    fn escaping_symlink_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let tarpath = temp.path().join("link.tar.gz");
        let file = File::create(&tarpath).unwrap();
        let enc = GzDecoder::new(file);
        drop(enc);
        // Construct a symlink tar entry directly.
        let file = File::create(&tarpath).unwrap();
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            file,
            flate2::Compression::default(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_link_name("../../outside").unwrap();
        header.set_cksum();
        tar.append_data(
            &mut header,
            "GE-Proton11-15/files/bin/escape",
            std::io::empty(),
        )
        .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        let bytes = fs::read(tarpath).unwrap();
        assert!(install_fixture(temp.path(), bytes, false, false).is_err());
        assert!(!paths(temp.path()).protons().join("GE-Proton11-15").exists());
    }

    #[test]
    fn pre_cancelled_install_stops_before_network() {
        let temp = tempfile::tempdir().unwrap();
        let token = CancelToken::new();
        token.cancel();
        let (sink, _) = EventSink::collecting();
        let result = install(
            &paths(temp.path()),
            &GeRelease {
                version: MIN_GE,
                asset: "GE-Proton11-15".into(),
                tarball_url: String::new(),
                sha512_url: String::new(),
                bytes: 0,
            },
            JobId(1),
            &sink,
            &token,
        );
        assert!(result.is_err());
        assert!(!paths(temp.path()).protons().join("GE-Proton11-15").exists());
    }

    #[test]
    fn cancellation_during_download_keeps_partial_and_no_final_folder() {
        let temp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = read_request(&mut stream);
            let body = vec![b'x'; 256 * 1024];
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(&body);
        });
        let token = CancelToken::new();
        let cancel_on_progress = token.clone();
        let sink = EventSink::new(move |event| {
            if matches!(event, Event::Progress { .. }) {
                cancel_on_progress.cancel();
            }
        });
        let result = install(
            &paths(temp.path()),
            &GeRelease {
                version: MIN_GE,
                asset: "GE-Proton11-15".into(),
                tarball_url: format!("http://{addr}/archive"),
                sha512_url: String::new(),
                bytes: 256 * 1024,
            },
            JobId(3),
            &sink,
            &token,
        );
        handle.join().unwrap();
        assert!(result.is_err());
        assert!(
            paths(temp.path())
                .downloads()
                .join("GE-Proton11-15.tar.gz.part")
                .exists()
        );
        assert!(!paths(temp.path()).protons().join("GE-Proton11-15").exists());
    }

    #[test]
    fn removes_only_direct_managed_children_and_selects_newest() {
        let temp = tempfile::tempdir().unwrap();
        let p = paths(temp.path());
        make_proton(&p.protons().join("GE-Proton11-15"), "");
        make_proton(&p.protons().join("GE-Proton12-2"), "");
        assert_eq!(newest_managed(&p).unwrap().name, "GE-Proton12-2");
        assert!(remove_managed(&p, "../outside").is_err());
        remove_managed(&p, "GE-Proton11-15").unwrap();
        assert!(!p.protons().join("GE-Proton11-15").exists());
    }
}
