//! Turns script output into steps and progress (task 1C). Fixtures in tests/fixtures/ hold the line shapes, written
//! from upstream main's scripts and sources; re-check them when upstream changes those messages.
//!
//! A line it does not know is `None`: it still goes to the log, and the step stays "working".
use super::Step;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// setup.sh `fetching <what>` (`fetching mesa mesa-26.3.1`, `fetching dxc.zip`, `fetching the windows sdk`).
    Fetching { what: String },
    /// setup.sh `building <x>`, `creating the prefix (…)`: a step began.
    StepStarted(Step),
    /// setup.sh `install first: a b c`.
    MissingTools(Vec<String>),
    /// ninja `[n/m] …` (from deps/<x>.log) or the warm-up's `<n> of <total>, <s> s`.
    Progress { done: u64, total: u64 },
    /// run.sh `no game: …`.
    NoGame,
    /// run.sh `not built yet: …`.
    NotBuilt,
    /// run.sh `not enough free memory: <n> MiB available`.
    LowMemory { available_mib: u64 },
    /// run.sh `Runtime: <proton or wine> | Binary: <exe>`: the game is starting.
    Runtime { runtime: String },
    /// setup.sh `deps/<x> has changes the patch does not: …`, `<url> is not the file expected`.
    SetupError(String),
}

pub fn classify(line: &str) -> Option<Parsed> {
    let _ = line;
    todo!("1C")
}
