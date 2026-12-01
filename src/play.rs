//! Shader preparation and play through upstream's run.sh (tasks 2B and 3C).
//!
//! `run.sh play` first runs `victory warm`, which prepares every pipeline the first time (several minutes, ~6 GiB,
//! resumable: an interrupted Play goes on where it stopped), then starts the game in a `systemd-run --user --scope` unit; Stop sends SIGTERM to the process
//! group, then runs the Proton's `wineserver -k` with the profile's prefix.
use anyhow::Result;

use crate::builder::{ScriptCall, Step, run_script};
use crate::events::{Event, EventSink, Outcome};
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Shaders,
    Play,
}

impl RunMode {
    pub fn arg(self) -> &'static str {
        match self {
            RunMode::Shaders => "shaders",
            RunMode::Play => "play",
        }
    }
}

/// Runs `source/run.sh <mode>` through builder::run_script. The profile must already be activated
/// (flows::prepare). The log goes to `launcher/logs/<mode>-<UTC time>.log`.
pub fn run(
    paths: &Paths,
    mode: RunMode,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Outcome> {
    // Play prepares shaders first (warm), then the game opens: the parser moves to Step::Play at warm's summary.
    let step = Step::Shaders;
    sink.send(Event::Step { job, step });
    let call = ScriptCall {
        program: paths.source().join("run.sh"),
        args: vec![mode.arg().into()],
        env: Vec::new(),
        cwd: paths.source(),
        log: paths.logs().join(format!(
            "{}-{}.log",
            mode.arg(),
            crate::builder::utc_timestamp()
        )),
        steps: match mode {
            RunMode::Shaders => vec![Step::Shaders],
            RunMode::Play => vec![Step::Shaders, Step::Play],
        },
    };
    run_script(&call, job, sink, cancel)
}

/// `--play`: either hand off to the normal launcher when setup is incomplete, or run play headlessly.
pub fn play_headless(profile: Option<&str>) -> Result<()> {
    use anyhow::{Context, bail};
    use std::os::unix::process::CommandExt;

    let paths = crate::paths::resolve(&|name| std::env::var_os(name))?;
    let Some(_lock) = crate::desktop::lock(&paths)? else {
        eprintln!("xmem Launcher is open: press Play there");
        bail!("xmem Launcher is already open")
    };
    let prefs = crate::prefs::Prefs::load(&paths)?;
    let store = crate::profiles::ProfileStore { paths: &paths };
    let selected = match profile {
        Some(id) => {
            let id = crate::profiles::ProfileId::parse(id).context("invalid profile id")?;
            store.load(&id)?
        }
        None => match prefs.active_profile {
            Some(id) => store.load(&id)?,
            None => store.ensure_default()?,
        },
    };
    let built = crate::builder::BuildRecord::load(&paths)?.is_some();
    let has_game_files = selected
        .game_dir
        .as_deref()
        .is_some_and(|dir| crate::flows::missing_game_files(dir).is_empty());
    if headless_decision(built, has_game_files) == HeadlessDecision::OpenWindow {
        drop(_lock);
        let executable = std::env::var_os("APPIMAGE")
            .map(std::path::PathBuf::from)
            .unwrap_or(std::env::current_exe()?);
        let error = std::process::Command::new(&executable).exec();
        return Err(error).with_context(|| format!("restart launcher at {}", executable.display()));
    }

    let job = crate::flows::run_job(
        paths,
        crate::settings::Catalog::builtin()?,
        selected,
        RunMode::Play,
    );
    let sink = EventSink::new(|event| {
        if let Event::Line { text, .. } = event {
            println!("{text}");
        }
    });
    match job(JobId::next(), &sink, &CancelToken::new())? {
        Outcome::Done => Ok(()),
        Outcome::Failed { message, tail } => {
            if !tail.is_empty() {
                eprintln!("{}", tail.join("\n"));
            }
            bail!("{message}")
        }
        Outcome::Cancelled => bail!("Play was cancelled."),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadlessDecision {
    Play,
    OpenWindow,
}

fn headless_decision(built: bool, has_game_files: bool) -> HeadlessDecision {
    if built && has_game_files {
        HeadlessDecision::Play
    } else {
        HeadlessDecision::OpenWindow
    }
}

#[cfg(test)]
mod headless_tests {
    use super::*;

    #[test]
    fn play_headless_decision_requires_build_and_game_files() {
        for (built, files, expected) in [
            (false, false, HeadlessDecision::OpenWindow),
            (false, true, HeadlessDecision::OpenWindow),
            (true, false, HeadlessDecision::OpenWindow),
            (true, true, HeadlessDecision::Play),
        ] {
            assert_eq!(headless_decision(built, files), expected);
        }
    }
}
