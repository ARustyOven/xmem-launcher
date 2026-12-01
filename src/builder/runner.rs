//! Process and stream handling for the upstream scripts.
//!
//! `run_script` deliberately does not send `Started` or `Finished`: the job owner wraps the complete operation and
//! owns those lifecycle events. It sends only step, progress, and output events.

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::{ScriptCall, Step, parser, toolchain::arch_packages};
use crate::events::{Event, EventSink, Outcome};
use crate::jobs::{CancelToken, JobId};

const POLL: Duration = Duration::from_millis(100);
const DEP_POLL: Duration = Duration::from_millis(250);
const KILL_AFTER: Duration = Duration::from_secs(5);

struct ProcessGroupGuard {
    pid: i32,
    active: bool,
}

impl Drop for ProcessGroupGuard {
    fn drop(&mut self) {
        if self.active {
            signal_group(self.pid, libc::SIGKILL);
        }
    }
}

pub fn run_script(
    call: &ScriptCall,
    job: JobId,
    sink: &EventSink,
    cancel: &CancelToken,
) -> Result<Outcome> {
    if let Some(parent) = call.log.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create log folder {}", parent.display()))?;
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&call.log)
        .with_context(|| format!("open log {}", call.log.display()))?;
    let mut command = Command::new(&call.program);
    command
        .args(&call.args)
        .current_dir(&call.cwd)
        .envs(call.env.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: setsid only affects the child between fork and exec; it does not access Rust-managed state.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    // A script written moments ago can still be open for writing in a child another thread forked (ETXTBSY);
    // that clears as soon as that child execs, so try again for a moment.
    let mut tries = 0;
    let mut child = loop {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 50 => {
                tries += 1;
                thread::sleep(Duration::from_millis(10));
            }
            other => break other.with_context(|| format!("start {}", call.program.display()))?,
        }
    };
    let pid = child.id() as i32;
    let mut group_guard = ProcessGroupGuard { pid, active: true };
    let stdout = child.stdout.take().context("capture script stdout")?;
    let stderr = child.stderr.take().context("capture script stderr")?;
    let (tx, rx) = mpsc::channel::<String>();
    let out_tx = tx.clone();
    let out_thread = thread::spawn(move || read_lines(stdout, out_tx));
    let err_thread = thread::spawn(move || read_lines(stderr, tx));

    let mut log = log;
    let mut tail = VecDeque::with_capacity(30);
    let mut strongest: Option<parser::Parsed> = None;
    let mut current_step = call.steps.first().copied();
    let mut dep_offset = current_step
        .and_then(Step::dep_log)
        .and_then(|name| file_len(&call.cwd.join("deps").join(format!("{name}.log"))))
        .unwrap_or(0);
    let mut last_dep_poll = Instant::now();
    let mut cancelling: Option<Instant> = None;
    let mut cancelled = false;
    let mut exit_status = None;
    let mut group_cleanup: Option<Instant> = None;

    loop {
        if cancel.is_cancelled() && cancelling.is_none() {
            cancelled = true;
            signal_group(pid, libc::SIGTERM);
            cancelling = Some(Instant::now());
        }
        if cancelling.is_some_and(|at| at.elapsed() >= KILL_AFTER) {
            signal_group(pid, libc::SIGKILL);
        }

        match child.try_wait().context("wait for script")? {
            Some(status) if exit_status.is_none() => {
                exit_status = Some(status);
                // A script may leave background jobs behind. Keep them in the same group and clean them up.
                signal_group(pid, libc::SIGTERM);
                group_cleanup = Some(Instant::now());
            }
            _ => {}
        }
        if group_cleanup.is_some_and(|at| at.elapsed() >= Duration::from_millis(200)) {
            signal_group(pid, libc::SIGKILL);
        }

        while let Ok(line) = rx.try_recv() {
            write_log_line(&mut log, &line)?;
            if tail.len() == 30 {
                tail.pop_front();
            }
            tail.push_back(line.clone());
            sink.send(Event::Line {
                job,
                text: line.clone(),
            });
            if let Some(parsed) = parser::classify(&line) {
                match &parsed {
                    parser::Parsed::StepStarted(step) => {
                        if current_step != Some(*step) {
                            current_step = Some(*step);
                            dep_offset = current_step
                                .and_then(Step::dep_log)
                                .and_then(|name| {
                                    file_len(&call.cwd.join("deps").join(format!("{name}.log")))
                                })
                                .unwrap_or(0);
                        }
                        sink.send(Event::Step { job, step: *step });
                    }
                    parser::Parsed::Progress { done, total } => {
                        sink.send(Event::Progress {
                            job,
                            done: *done,
                            total: *total,
                        });
                    }
                    _ => {}
                }
                if failure_rank(&parsed) > strongest.as_ref().map_or(0, failure_rank) {
                    strongest = Some(parsed);
                }
            }
        }
        if last_dep_poll.elapsed() >= DEP_POLL {
            last_dep_poll = Instant::now();
            if let Some(name) = current_step.and_then(Step::dep_log) {
                let path = call.cwd.join("deps").join(format!("{name}.log"));
                dep_offset = tail_dep_log(&path, dep_offset, job, sink)?;
            }
        }
        let cleanup_expired =
            group_cleanup.is_some_and(|at| at.elapsed() >= Duration::from_secs(1));
        if exit_status.is_some()
            && (!process_group_exists(pid)
                || (cleanup_expired && out_thread.is_finished() && err_thread.is_finished()))
        {
            break;
        }
        thread::sleep(POLL);
    }
    // All members of the group are gone; this also releases pipes inherited by descendants.
    if let Some(name) = current_step.and_then(Step::dep_log) {
        let path = call.cwd.join("deps").join(format!("{name}.log"));
        dep_offset = tail_dep_log(&path, dep_offset, job, sink)?;
    }
    let _ = out_thread.join();
    let _ = err_thread.join();
    while let Ok(line) = rx.try_recv() {
        write_log_line(&mut log, &line)?;
        if tail.len() == 30 {
            tail.pop_front();
        }
        tail.push_back(line.clone());
        sink.send(Event::Line {
            job,
            text: line.clone(),
        });
        if let Some(parsed) = parser::classify(&line) {
            if failure_rank(&parsed) > strongest.as_ref().map_or(0, failure_rank) {
                strongest = Some(parsed.clone());
            }
            dispatch_parsed(
                parsed,
                job,
                sink,
                &mut current_step,
                &mut dep_offset,
                &call.cwd,
            );
        }
    }
    group_guard.active = false;
    if cancelled {
        return Ok(Outcome::Cancelled);
    }
    let status = exit_status.context("script exited without a status")?;
    if status.success() {
        return Ok(Outcome::Done);
    }
    let message = failure_message(strongest.as_ref(), &call.program, status.code());
    Ok(Outcome::Failed {
        message,
        tail: tail.into_iter().collect(),
    })
}

fn read_lines<R: std::io::Read + Send + 'static>(reader: R, tx: mpsc::Sender<String>) {
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        match reader.read_until(b'\n', &mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                if bytes.last() == Some(&b'\n') {
                    bytes.pop();
                }
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
                let line = String::from_utf8_lossy(&bytes).into_owned();
                if tx.send(line).is_err() {
                    break;
                }
            }
        }
    }
}

fn write_log_line(log: &mut File, line: &str) -> Result<()> {
    writeln!(log, "{line}").context("write script log")
}

fn file_len(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

fn tail_dep_log(path: &Path, offset: u64, job: JobId, sink: &EventSink) -> Result<u64> {
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = File::open(path) else {
        return Ok(offset);
    };
    let length = file.metadata()?.len();
    if length < offset {
        return Ok(length);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file);
    let mut next = offset;
    loop {
        let mut bytes = Vec::new();
        let count = reader.read_until(b'\n', &mut bytes)?;
        if count == 0 {
            break;
        }
        next += count as u64;
        let line = String::from_utf8_lossy(&bytes);
        if let Some((done, total)) = parse_ninja(&line) {
            sink.send(Event::Progress { job, done, total });
        }
    }
    Ok(next)
}

fn parse_ninja(line: &str) -> Option<(u64, u64)> {
    let line = line.trim_start();
    let rest = line.strip_prefix('[')?;
    let (done, rest) = rest.split_once('/')?;
    let (total, _) = rest.split_once(']')?;
    Some((done.parse().ok()?, total.parse().ok()?))
}

fn dispatch_parsed(
    parsed: parser::Parsed,
    job: JobId,
    sink: &EventSink,
    current_step: &mut Option<Step>,
    dep_offset: &mut u64,
    cwd: &Path,
) {
    match parsed {
        parser::Parsed::StepStarted(step) => {
            *current_step = Some(step);
            *dep_offset = step
                .dep_log()
                .and_then(|n| file_len(&cwd.join("deps").join(format!("{n}.log"))))
                .unwrap_or(0);
            sink.send(Event::Step { job, step });
        }
        parser::Parsed::Progress { done, total } => sink.send(Event::Progress { job, done, total }),
        _ => {}
    }
}

fn failure_rank(parsed: &parser::Parsed) -> u8 {
    match parsed {
        parser::Parsed::MissingTools(_) => 6,
        parser::Parsed::NoGame | parser::Parsed::NotBuilt | parser::Parsed::LowMemory { .. } => 5,
        parser::Parsed::SetupError(_) => 4,
        _ => 0,
    }
}

fn failure_message(parsed: Option<&parser::Parsed>, program: &Path, code: Option<i32>) -> String {
    match parsed {
        Some(parser::Parsed::MissingTools(tools)) => {
            let packages = arch_packages(tools);
            let package_text = if packages.is_empty() {
                "unknown packages".to_owned()
            } else {
                packages.join(" ")
            };
            format!(
                "Missing build tools: {}. Install them with: yay -S {package_text}",
                tools.join(", ")
            )
        }
        Some(parser::Parsed::NoGame) => {
            "No game dump is configured. Set GAME in run.conf to the game dump folder.".to_owned()
        }
        Some(parser::Parsed::NotBuilt) => {
            "The emulator is not built yet. Build it before running the game.".to_owned()
        }
        Some(parser::Parsed::LowMemory { available_mib }) => {
            format!("Not enough free memory: {available_mib} MiB available.")
        }
        Some(parser::Parsed::SetupError(text)) => text.clone(),
        _ => format!(
            "{} stopped with exit status {}",
            program.file_name().unwrap_or_default().to_string_lossy(),
            code.map_or_else(|| "unknown".to_owned(), |n| n.to_string())
        ),
    }
}

pub(super) fn missing_tools_message(tools: &[String]) -> String {
    failure_message(
        Some(&parser::Parsed::MissingTools(tools.to_vec())),
        Path::new("setup.sh"),
        None,
    )
}

fn signal_group(pid: i32, signal: i32) {
    // Negative pid targets the process group created by setsid.
    unsafe {
        libc::kill(-pid, signal);
    }
}

fn process_group_exists(pid: i32) -> bool {
    let result = unsafe { libc::kill(-pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{TempHome, fixture};
    use std::ffi::OsString;
    use std::os::unix::fs::PermissionsExt;

    fn call(
        program: &Path,
        cwd: &Path,
        log: &Path,
        env: Vec<(OsString, OsString)>,
        steps: Vec<Step>,
    ) -> ScriptCall {
        ScriptCall {
            program: program.into(),
            args: vec![],
            env,
            cwd: cwd.into(),
            log: log.into(),
            steps,
        }
    }

    fn fixture_call(home: &TempHome, fixture_name: &str, exit: &str) -> ScriptCall {
        let source = home.paths.source();
        fs::create_dir_all(&source).unwrap();
        let upstream = home.dir.path().join("upstream");
        if !upstream.exists() {
            crate::testkit::fake_upstream(home.dir.path(), 1);
        }
        fs::copy(upstream.join("setup.sh"), source.join("setup.sh")).unwrap();
        call(
            &home.paths.source().join("setup.sh"),
            &home.paths.source(),
            &home.paths.logs().join("test.log"),
            vec![
                (
                    "FAKE_FIXTURE".into(),
                    fixture(fixture_name).into_os_string(),
                ),
                ("FAKE_EXIT".into(), exit.into()),
            ],
            vec![Step::Mesa],
        )
    }

    #[test]
    fn successful_fake_script_logs_and_emits_line_step_and_progress() {
        let home = TempHome::new();
        let source = home.paths.source();
        fs::create_dir_all(&source).unwrap();
        crate::testkit::fake_upstream(home.dir.path(), 1);
        let (sink, events) = EventSink::collecting();
        let result = run_script(
            &fixture_call(&home, "setup-ok.txt", "0"),
            JobId(1),
            &sink,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(result, Outcome::Done);
        let log = fs::read_to_string(home.paths.logs().join("test.log")).unwrap();
        assert!(log.contains("fetching mesa mesa-26.3.1"));
        let events = events.lock().unwrap();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Line { text, .. } if text == "building mesa"))
        );
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Step {
                step: Step::Mesa,
                ..
            }
        )));
    }

    #[test]
    fn recognized_failures_are_player_facing_and_include_tail() {
        for (fixture_name, expected) in [
            (
                "setup-missing-tools.txt",
                "Missing build tools: clang-cl, lld-link, widl. Install them with: yay -S clang lld wine",
            ),
            (
                "run-no-game.txt",
                "No game dump is configured. Set GAME in run.conf to the game dump folder.",
            ),
            (
                "run-not-built.txt",
                "The emulator is not built yet. Build it before running the game.",
            ),
            (
                "run-low-memory.txt",
                "Not enough free memory: 1800 MiB available.",
            ),
            (
                "setup-dirty-deps.txt",
                "deps/mesa has changes the patch does not: keep them with tools/patch.sh mesa",
            ),
            (
                "setup-bad-download.txt",
                "https://example.invalid/archive.tar.gz is not the file expected",
            ),
        ] {
            let home = TempHome::new();
            fs::create_dir_all(home.paths.source()).unwrap();
            crate::testkit::fake_upstream(home.dir.path(), 1);
            let (sink, _) = EventSink::collecting();
            let outcome = run_script(
                &fixture_call(&home, fixture_name, "1"),
                JobId(2),
                &sink,
                &CancelToken::new(),
            )
            .unwrap();
            assert!(
                matches!(&outcome, Outcome::Failed { message, tail } if message == expected && !tail.is_empty()),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn tails_dependency_log_progress_without_echoing_it_as_a_line() {
        let home = TempHome::new();
        let cwd = home.dir.path();
        let script = cwd.join("tail.sh");
        fs::write(&script, "#!/bin/sh\necho 'building mesa'\nmkdir -p deps\nsleep 0.3\necho '[2/9] compile' >> deps/mesa.log\nexit 0\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let (sink, events) = EventSink::collecting();
        let call = call(&script, cwd, &cwd.join("log"), vec![], vec![Step::Mesa]);
        run_script(&call, JobId(3), &sink, &CancelToken::new()).unwrap();
        let events = events.lock().unwrap();
        assert!(events.iter().any(|e| matches!(
            e,
            Event::Progress {
                done: 2,
                total: 9,
                ..
            }
        )));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::Line { text, .. } if text.contains("[2/9]")))
        );
    }

    #[test]
    fn cancellation_kills_the_process_group_and_background_children() {
        let home = TempHome::new();
        let script = home.dir.path().join("tree.sh");
        let marker = home.dir.path().join("child-pid");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 300 &\necho $! > '{}'\necho ready\nwait\n",
                marker.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let cancel = CancelToken::new();
        let copy = cancel.clone();
        let home_path = home.dir.path().to_owned();
        let worker = thread::spawn(move || {
            let (sink, _) = EventSink::collecting();
            run_script(
                &call(
                    &home_path.join("tree.sh"),
                    &home_path,
                    &home_path.join("log"),
                    vec![],
                    vec![],
                ),
                JobId(4),
                &sink,
                &copy,
            )
            .unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists());
        let pid: i32 = fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        cancel.cancel();
        assert_eq!(worker.join().unwrap(), Outcome::Cancelled);
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "background child has exited"
        );
    }
}
