//! Builds the emulator by running upstream's own scripts (WORKPLAN §2.2). Task 1C.
//!
//! Phase 1 wraps `setup.sh` / `run.sh` unchanged. `run_script` is the one place a child process is started: it
//! tees stdout and stderr into the job's log, sends each line as an `Event::Line`, classifies it with
//! `parser::classify`, tails `deps/<x>.log` while a Mesa or vkd3d step runs (setup.sh's `logged` sends their output
//! there), and on cancel kills the child's whole process group.
pub mod parser;
pub mod toolchain;

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::events::{EventSink, Outcome};
use crate::jobs::{CancelToken, JobId};
use crate::paths::Paths;
use toolchain::Toolchain;

/// What a build or play is doing. `Sdk`…`Fsr4` are setup.sh's steps, by the names it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    Prerequisites,
    /// git fetch / checkout of upstream.
    Source,
    Sdk,
    Dlls,
    Mesa,
    Vkd3d,
    Prefix,
    Victory,
    Fsr4,
    /// `run.sh shaders`, or the pipeline warm-up at the start of `run.sh play`.
    Shaders,
    Play,
}

impl Step {
    /// The argument setup.sh takes for this step.
    pub fn setup_arg(self) -> Option<&'static str> {
        Some(match self {
            Step::Sdk => "sdk",
            Step::Dlls => "dlls",
            Step::Mesa => "mesa",
            Step::Vkd3d => "vkd3d",
            Step::Prefix => "prefix",
            Step::Victory => "victory",
            Step::Fsr4 => "fsr4",
            _ => return None,
        })
    }

    /// The `deps/<name>.log` setup.sh's `logged` writes for this step, if any.
    pub fn dep_log(self) -> Option<&'static str> {
        match self {
            Step::Mesa => Some("mesa"),
            Step::Vkd3d => Some("vkd3d"),
            _ => None,
        }
    }
}

/// The setup.sh steps a build runs, in order. Never `wine`: the launcher always runs with a Proton (GE-Proton
/// carries the view-tree wineserver fixes), and setup.sh skips that step when `PROTON` is set anyway.
pub fn setup_steps(fsr4: bool) -> Vec<Step> {
    let mut steps = vec![
        Step::Sdk,
        Step::Dlls,
        Step::Mesa,
        Step::Vkd3d,
        Step::Prefix,
        Step::Victory,
    ];
    if fsr4 {
        steps.push(Step::Fsr4);
    }
    steps
}

/// One script call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCall {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Added to the launcher's own environment (the toolchain's, then the call's).
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    /// The job's log; created or appended.
    pub log: PathBuf,
    /// Steps announced up front, for the progress page (the parser moves through them).
    pub steps: Vec<Step>,
}

/// Runs one script to the end. Outcome::Failed carries a message from what the parser recognised (missing tools,
/// no game, not built, not enough memory…) or, failing that, the exit status, plus the last 30 lines.
pub fn run_script(
    call: &ScriptCall,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Outcome> {
    let _ = (call, job, sink, cancel);
    todo!("1C")
}

/// What `source/` was last built from (`launcher/build.json`). Written only after every step succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildRecord {
    pub sha: String,
    /// Seconds since the Unix epoch.
    pub built_at: i64,
    pub fsr4: bool,
}

impl BuildRecord {
    pub fn load(paths: &Paths) -> Result<Option<Self>> {
        crate::fsx::read_json(&paths.build_record())
    }
}

pub struct BuildRequest {
    /// Full SHA to check out (source::Source::target).
    pub sha: String,
    pub fsr4: bool,
}

/// The whole build: prerequisites (toolchain.missing) → `setup.sh <step>` for each of setup_steps, one call per step
/// so each gets its Step event → BuildRecord. The caller has already checked out `request.sha`
/// (source::Source::checkout) and activated the profile (profiles::ProfileStore::activate), so run.conf names the
/// Proton and the prefix lands in the profile.
pub fn build(
    paths: &Paths,
    request: &BuildRequest,
    toolchain: &dyn Toolchain,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Outcome> {
    let _ = (paths, request, toolchain, job, sink, cancel);
    todo!("1C")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_follow_setup_sh() {
        let args: Vec<_> = setup_steps(true)
            .into_iter()
            .filter_map(Step::setup_arg)
            .collect();
        assert_eq!(
            args,
            ["sdk", "dlls", "mesa", "vkd3d", "prefix", "victory", "fsr4"]
        );
        assert!(!setup_steps(false).contains(&Step::Fsr4));
    }
}
