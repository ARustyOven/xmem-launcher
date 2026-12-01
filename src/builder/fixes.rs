//! Launcher fixes (assets/fixes.json): newer build tools for systems whose own are too old for upstream's pins.
//!
//! A fix belongs to a setup.sh step and a pkg-config module the step builds against. When the system's module is
//! missing or older than the fix asks, the launcher builds the tool once from a checksummed release tarball into
//! its cache (`<cache>/fixes/<dir>`) and hands it to that step through `PKG_CONFIG_PATH` only. Upstream's scripts,
//! checkouts and options are never touched, and a system that is new enough is left alone. Every decision goes to
//! the log and, as a `fix` event, to the JSON report.
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::Step;
use crate::events::{Event, EventSink, Problem};
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;

const FIXES: &str = include_str!("../../assets/fixes.json");

#[derive(Debug, Deserialize)]
struct FixList {
    v: u32,
    fixes: Vec<Fix>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Fix {
    pub id: String,
    pub why: String,
    /// setup.sh step names this fix is for (`mesa`).
    pub steps: Vec<String>,
    /// The pkg-config module the step builds against.
    pub module: String,
    /// Applies when the system's module is older than this, or missing.
    pub older_than: String,
    pub source: Source,
    /// Options for the tool's own `meson setup`.
    pub meson: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    pub url: String,
    pub sha256: String,
    /// The folder the tarball unpacks to.
    pub dir: String,
}

/// The fixes built into the launcher.
pub fn builtin() -> Result<Vec<Fix>> {
    let list: FixList = serde_json::from_str(FIXES).context("assets/fixes.json")?;
    ensure!(list.v == 1, "assets/fixes.json: unknown version {}", list.v);
    Ok(list.fixes)
}

/// `a` < `b`, comparing dotted numbers (`2.4.131` < `2.4.133`, `1.24.0` < `1.25`).
pub fn older(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> {
        v.split('.')
            .map(|p| {
                p.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x < y;
        }
    }
    false
}

/// What the launcher decided about one fix for one step.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub fix: Fix,
    /// The system's version of the module, if it has one.
    pub found: Option<String>,
    pub applies: bool,
}

impl Decision {
    /// Why, for the log and the report.
    pub fn reason(&self) -> String {
        let module = &self.fix.module;
        match (&self.found, self.applies) {
            (None, _) => format!("the system has no {module}; {}", self.fix.why),
            (Some(found), true) => format!(
                "the system's {module} {found} is older than {}; {}",
                self.fix.older_than, self.fix.why
            ),
            (Some(found), false) => format!("the system's {module} {found} is new enough"),
        }
    }
}

/// The fixes for `step`, decided with `probe` (the system's version of a pkg-config module).
pub fn decide(fixes: &[Fix], step: Step, probe: &dyn Fn(&str) -> Option<String>) -> Vec<Decision> {
    let Some(name) = step.setup_arg() else {
        return Vec::new();
    };
    fixes
        .iter()
        .filter(|fix| fix.steps.iter().any(|s| s == name))
        .map(|fix| {
            let found = probe(&fix.module);
            let applies = found
                .as_deref()
                .is_none_or(|version| older(version, &fix.older_than));
            Decision {
                fix: fix.clone(),
                found,
                applies,
            }
        })
        .collect()
}

/// The system's version of a pkg-config module (the launcher's own environment, without any fix).
pub fn system_version(module: &str) -> Option<String> {
    let out = Command::new("pkg-config")
        .args(["--modversion", module])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Before `step`: decides its fixes, builds the tools the system lacks and returns the environment to add
/// (`PKG_CONFIG_PATH`). `None` when cancelled. A tool that cannot be built fails the step with a `fix` problem.
pub fn prepare(
    paths: &Paths,
    step: Step,
    log: &Path,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Option<Vec<(OsString, OsString)>>> {
    // Unit tests of the builder never build tools: to them every system is new enough (this module tests fixes).
    #[cfg(test)]
    let probe = |_: &str| Some("999".to_owned());
    #[cfg(not(test))]
    let probe = system_version;
    prepare_with(
        &builtin()?,
        &probe,
        &paths.cache.join("fixes"),
        &paths.source().join("deps/venv/bin/meson"),
        step,
        log,
        job,
        sink,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_with(
    fixes: &[Fix],
    probe: &dyn Fn(&str) -> Option<String>,
    root: &Path,
    upstream_meson: &Path,
    step: Step,
    log: &Path,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Option<Vec<(OsString, OsString)>>> {
    let mut pkg_config = Vec::new();
    for decision in decide(fixes, step, probe) {
        let reason = decision.reason();
        let line = if decision.applies {
            format!("launcher fix {}: {reason}", decision.fix.id)
        } else {
            format!("launcher fix {} not needed: {reason}", decision.fix.id)
        };
        note(log, &line, job, sink);
        sink.send(Event::Fix {
            job,
            id: decision.fix.id.clone(),
            applied: decision.applies,
            why: reason,
        });
        if !decision.applies {
            continue;
        }
        if cancel.is_cancelled() {
            return Ok(None);
        }
        match ensure_built(&decision.fix, root, upstream_meson, log, cancel) {
            Ok(Some(prefix)) => pkg_config.push(prefix.join("lib/pkgconfig")),
            Ok(None) => return Ok(None),
            Err(error) => {
                sink.send(Event::Problem {
                    job,
                    problem: Problem::Fix {
                        id: decision.fix.id.clone(),
                        text: format!("{error:#}"),
                    },
                });
                return Err(error.context(format!(
                    "The launcher could not build {} for this system",
                    decision.fix.source.dir
                )));
            }
        }
    }
    if pkg_config.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut value = std::env::join_paths(&pkg_config)?;
    if let Some(existing) = std::env::var_os("PKG_CONFIG_PATH").filter(|v| !v.is_empty()) {
        value.push(":");
        value.push(existing);
    }
    Ok(Some(vec![("PKG_CONFIG_PATH".into(), value)]))
}

/// A line of the launcher's own in the job's log and output.
fn note(log: &Path, line: &str, job: JobId, sink: &EventSink) {
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(file, "{line}");
    }
    sink.send(Event::Line {
        job,
        text: line.to_owned(),
    });
}

/// The tool's install prefix, built if it is not yet (`<root>/<dir>/prefix`, with a `built` stamp naming the
/// tarball's checksum and the options). `None` when cancelled.
fn ensure_built(
    fix: &Fix,
    root: &Path,
    upstream_meson: &Path,
    log: &Path,
    cancel: &CancelToken,
) -> Result<Option<PathBuf>> {
    let home = root.join(&fix.source.dir);
    let prefix = home.join("prefix");
    let stamp = home.join("built");
    let wanted = format!("{} {}", fix.source.sha256, fix.meson.join(" "));
    if fs::read_to_string(&stamp).is_ok_and(|s| s.trim() == wanted) && prefix.is_dir() {
        return Ok(Some(prefix));
    }
    for stale in ["src", "build", "stage", "prefix"] {
        let _ = fs::remove_dir_all(home.join(stale));
    }
    let _ = fs::remove_file(&stamp);
    fs::create_dir_all(home.join("src"))?;
    let tarball = home.join(fix.source.url.rsplit('/').next().unwrap_or("source.tar.xz"));
    download(&fix.source.url, &tarball, &fix.source.sha256)?;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    run(
        Command::new("tar")
            .arg("-xJf")
            .arg(&tarball)
            .arg("-C")
            .arg(home.join("src")),
        log,
    )?;
    let meson = meson_program(root, upstream_meson, log)?;
    let source = home.join("src").join(&fix.source.dir);
    let build = home.join("build");
    run(
        Command::new(&meson)
            .arg("setup")
            .arg(&build)
            .arg(&source)
            .arg(format!("--prefix={}", prefix.display()))
            .args(["--libdir=lib", "--buildtype=release"])
            .args(&fix.meson),
        log,
    )?;
    if cancel.is_cancelled() {
        return Ok(None);
    }
    // Installed into a staging folder: an option such as --datadir=/usr/share only changes where the tool looks,
    // and only what lands under the prefix is kept.
    let stage = home.join("stage");
    run(
        Command::new(&meson)
            .args(["install", "-C"])
            .arg(&build)
            .arg(format!("--destdir={}", stage.display())),
        log,
    )?;
    let staged = stage.join(prefix.strip_prefix("/").unwrap_or(&prefix));
    fs::rename(&staged, &prefix).context("keep the installed tool")?;
    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_dir_all(&build);
    let _ = fs::remove_dir_all(home.join("src"));
    let _ = fs::remove_file(&tarball);
    fs::write(&stamp, &wanted)?;
    Ok(Some(prefix))
}

/// The meson that builds the tools: setup.sh's own (its venv, once it has run), the system's, or else one the
/// launcher installs the way setup.sh does (`python3 -m venv`, `pip install meson`) into `<root>/venv`.
fn meson_program(root: &Path, upstream_meson: &Path, log: &Path) -> Result<PathBuf> {
    if upstream_meson.is_file() {
        return Ok(upstream_meson.to_path_buf());
    }
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join("meson"))
        .find(|candidate| candidate.is_file());
    if let Some(meson) = on_path {
        return Ok(meson);
    }
    let venv = root.join("venv");
    let meson = venv.join("bin/meson");
    if !meson.is_file() {
        run(Command::new("python3").args(["-m", "venv"]).arg(&venv), log)?;
        run(
            Command::new(venv.join("bin/pip")).args([
                "install",
                "-q",
                "--disable-pip-version-check",
                "meson",
            ]),
            log,
        )?;
    }
    Ok(meson)
}

/// Runs a build command with its output appended to the job's log.
fn run(command: &mut Command, log: &Path) -> Result<()> {
    let out = OpenOptions::new().create(true).append(true).open(log)?;
    let status = command
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .status()
        .with_context(|| format!("start {:?}", command.get_program()))?;
    if !status.success() {
        bail!(
            "{} {} stopped with {status}; the log has its output",
            command.get_program().to_string_lossy(),
            command
                .get_args()
                .next()
                .map(|a| a.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// Downloads `url` to `to` and checks its SHA-256 before keeping it.
fn download(url: &str, to: &Path, sha256: &str) -> Result<()> {
    let part = to.with_extension("part");
    let response = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .get(url)
        .set("User-Agent", "xmem-launcher")
        .call()
        .with_context(|| format!("download {url}"))?;
    let mut reader = response.into_reader().take(256 << 20);
    let mut file = File::create(&part)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
        file.write_all(&buffer[..n])?;
    }
    let actual = format!("{:x}", hasher.finalize());
    if !actual.eq_ignore_ascii_case(sha256) {
        let _ = fs::remove_file(&part);
        bail!("{url} is not the file expected (SHA-256 {actual})");
    }
    fs::rename(&part, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_builtin_fixes_are_for_mesa() {
        let fixes = builtin().unwrap();
        let ids: Vec<_> = fixes.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["libdrm", "wayland-scanner"]);
        assert!(
            fixes
                .iter()
                .all(|f| f.steps == ["mesa"] && f.source.sha256.len() == 64)
        );
        // The scanner must reach Mesa through PKG_CONFIG_PATH only, never as a program on PATH.
        assert!(
            fixes
                .iter()
                .all(|f| !f.meson.iter().any(|o| o.contains("bindir")))
        );
    }

    #[test]
    fn a_module_the_system_lacks_has_no_version() {
        assert_eq!(system_version("xmem-launcher-no-such-module"), None);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(older("2.4.131", "2.4.133"));
        assert!(!older("2.4.133", "2.4.133"));
        assert!(!older("2.4.134", "2.4.133"));
        assert!(older("1.24.0", "1.25.0"));
        assert!(!older("1.26.0", "1.25"));
        assert!(older("1.9", "1.10"));
    }

    fn versions(list: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |module| {
            list.iter()
                .find(|(m, _)| *m == module)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn ubuntu_26_04_gets_both_and_newer_systems_neither() {
        let fixes = builtin().unwrap();
        let ubuntu = versions(&[("libdrm_amdgpu", "2.4.131"), ("wayland-scanner", "1.24.0")]);
        let applied: Vec<_> = decide(&fixes, Step::Mesa, &ubuntu)
            .into_iter()
            .map(|d| (d.fix.id, d.applies))
            .collect();
        assert_eq!(
            applied,
            [("libdrm".into(), true), ("wayland-scanner".into(), true)]
        );
        let arch = versions(&[("libdrm_amdgpu", "2.4.134"), ("wayland-scanner", "1.26.0")]);
        assert!(decide(&fixes, Step::Mesa, &arch).iter().all(|d| !d.applies));
        // Another step has no fixes; a system without the module gets the fix.
        assert!(decide(&fixes, Step::Vkd3d, &ubuntu).is_empty());
        let bare = versions(&[]);
        let decisions = decide(&fixes, Step::Mesa, &bare);
        assert!(decisions.iter().all(|d| d.applies));
        assert!(
            decisions[0]
                .reason()
                .starts_with("the system has no libdrm_amdgpu")
        );
    }

    #[test]
    fn a_built_tool_is_reused_and_reaches_the_step_through_pkg_config_path_only() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("fixes");
        let log = tmp.path().join("build.log");
        let fixes = builtin().unwrap();
        for fix in &fixes {
            let home = root.join(&fix.source.dir);
            fs::create_dir_all(home.join("prefix/lib/pkgconfig")).unwrap();
            fs::write(
                home.join("built"),
                format!("{} {}", fix.source.sha256, fix.meson.join(" ")),
            )
            .unwrap();
        }
        let ubuntu = versions(&[("libdrm_amdgpu", "2.4.131"), ("wayland-scanner", "1.24.0")]);
        let (sink, events) = EventSink::collecting();
        let env = prepare_with(
            &fixes,
            &ubuntu,
            &root,
            Path::new("/nonexistent/meson"),
            Step::Mesa,
            &log,
            JobId(1),
            &sink,
            &CancelToken::new(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].0, "PKG_CONFIG_PATH");
        let value = env[0].1.to_string_lossy();
        assert!(value.starts_with(&format!(
            "{}:",
            root.join("libdrm-2.4.133/prefix/lib/pkgconfig").display()
        )));
        assert!(value.contains("wayland-1.26.0/prefix/lib/pkgconfig"));
        let fixes_seen: Vec<_> = events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                Event::Fix { id, applied, .. } => Some((id.clone(), *applied)),
                _ => None,
            })
            .collect();
        assert_eq!(
            fixes_seen,
            [("libdrm".into(), true), ("wayland-scanner".into(), true)]
        );
        assert!(fs::read_to_string(&log).unwrap().contains(
            "launcher fix libdrm: the system's libdrm_amdgpu 2.4.131 is older than 2.4.133"
        ));

        // A new enough system: nothing built, nothing added.
        let arch = versions(&[("libdrm_amdgpu", "2.4.134"), ("wayland-scanner", "1.26.0")]);
        let (sink, _) = EventSink::collecting();
        let env = prepare_with(
            &fixes,
            &arch,
            &tmp.path().join("untouched"),
            Path::new("/nonexistent/meson"),
            Step::Mesa,
            &log,
            JobId(2),
            &sink,
            &CancelToken::new(),
        )
        .unwrap()
        .unwrap();
        assert!(env.is_empty());
        assert!(!tmp.path().join("untouched").exists());
    }

    #[test]
    fn a_download_that_is_not_the_file_expected_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let body = b"not a tarball";
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        let to = tmp.path().join("x.tar.xz");
        let error =
            download(&format!("http://{address}/x.tar.xz"), &to, &"0".repeat(64)).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("is not the file expected"));
        assert!(!to.exists() && !to.with_extension("part").exists());
    }
}
