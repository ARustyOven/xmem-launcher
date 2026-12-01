//! Shader preparation and play through upstream's run.sh (tasks 2B and 3C).
//!
//! `run.sh shaders` prepares every pipeline (several minutes, ~6 GiB the first time, resumable). `run.sh play` warms
//! up what is left and starts the game in a `systemd-run --user --scope` unit; Stop sends SIGTERM to the process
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
    let step = match mode {
        RunMode::Shaders => Step::Shaders,
        RunMode::Play => Step::Play,
    };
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
        steps: vec![step],
    };
    run_script(&call, job, sink, cancel)
}

/// `--play`: no launcher window. Builds or prepares shaders first if needed, with a small progress window, then
/// plays (task 3C).
pub fn play_headless(profile: Option<&str>) -> Result<()> {
    let _ = profile;
    todo!("3C")
}
