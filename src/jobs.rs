//! Job ids, cancellation and the registry of running jobs, shared by every long-running task (builds, plays,
//! downloads, backups).
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::events::{Event, EventSink, JobKind, Outcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(pub u64);

impl JobId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Set from the UI (Stop), checked by the job. A job that runs a child process kills its process group when it
/// sees it set (builder::run_script).
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Jobs that use the checkout, the active profile's prefix or its saves. Only one runs at a time, and while one
/// runs the screens refuse to activate another profile, check out, delete a profile or restore a backup.
pub fn exclusive(kind: JobKind) -> bool {
    matches!(
        kind,
        JobKind::Build | JobKind::Shaders | JobKind::Play | JobKind::Backup | JobKind::Restore
    )
}

/// What is running now. Shared between the UI thread and job threads.
#[derive(Default)]
pub struct Jobs {
    running: Mutex<HashMap<JobId, (JobKind, CancelToken)>>,
}

impl Jobs {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Runs `work` on its own thread: sends `Started`, then whatever `work` sends, then exactly one `Finished`
    /// (an `Err` or a panic becomes `Outcome::Failed`). Returns `None`, starting nothing, when `kind` is exclusive
    /// and another exclusive job runs.
    pub fn spawn<F>(self: &Arc<Self>, kind: JobKind, sink: EventSink, work: F) -> Option<JobId>
    where
        F: FnOnce(JobId, &EventSink, &CancelToken) -> anyhow::Result<Outcome> + Send + 'static,
    {
        let id = JobId::next();
        let token = CancelToken::new();
        {
            let mut running = self.running.lock().unwrap();
            if exclusive(kind) && running.values().any(|(k, _)| exclusive(*k)) {
                return None;
            }
            running.insert(id, (kind, token.clone()));
        }
        sink.send(Event::Started { job: id, kind });
        let jobs = self.clone();
        std::thread::Builder::new()
            .name(format!("job-{}", id.0))
            .spawn(move || {
                let outcome = match catch_unwind(AssertUnwindSafe(|| work(id, &sink, &token))) {
                    Ok(Ok(outcome)) => outcome,
                    Ok(Err(e)) => Outcome::Failed {
                        message: format!("{e:#}"),
                        tail: Vec::new(),
                    },
                    Err(_) => Outcome::Failed {
                        message: "The job stopped unexpectedly.".into(),
                        tail: Vec::new(),
                    },
                };
                jobs.running.lock().unwrap().remove(&id);
                sink.send(Event::Finished { job: id, outcome });
            })
            .expect("start a job thread");
        Some(id)
    }

    pub fn cancel(&self, id: JobId) {
        if let Some((_, token)) = self.running.lock().unwrap().get(&id) {
            token.cancel();
        }
    }

    /// An exclusive job is running.
    pub fn busy(&self) -> bool {
        self.running
            .lock()
            .unwrap()
            .values()
            .any(|(k, _)| exclusive(*k))
    }

    pub fn running(&self) -> Vec<(JobId, JobKind)> {
        let mut list: Vec<_> = self
            .running
            .lock()
            .unwrap()
            .iter()
            .map(|(id, (k, _))| (*id, *k))
            .collect();
        list.sort_by_key(|(id, _)| *id);
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_increase_and_cancel_is_shared() {
        let a = JobId::next();
        let b = JobId::next();
        assert!(b > a);
        let token = CancelToken::new();
        let copy = token.clone();
        assert!(!copy.is_cancelled());
        token.cancel();
        assert!(copy.is_cancelled());
    }

    #[test]
    fn one_exclusive_job_at_a_time_and_every_job_finishes() {
        let jobs = Jobs::new();
        let (sink, seen) = EventSink::collecting();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let build = jobs
            .spawn(JobKind::Build, sink.clone(), move |_, _, _| {
                wait.recv().ok();
                Ok(Outcome::Done)
            })
            .unwrap();
        assert!(jobs.busy());
        assert!(
            jobs.spawn(JobKind::Play, sink.clone(), |_, _, _| Ok(Outcome::Done))
                .is_none()
        );
        let fetch = jobs
            .spawn(JobKind::Fetch, sink.clone(), |_, _, _| {
                anyhow::bail!("offline")
            })
            .unwrap();
        release.send(()).unwrap();
        // A job leaves `running` just before its Finished is sent, so wait for both Finished events, not for an
        // empty registry.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let finished_count = || {
            seen.lock()
                .unwrap()
                .iter()
                .filter(|e| matches!(e, Event::Finished { .. }))
                .count()
        };
        while finished_count() < 2 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        let seen = seen.lock().unwrap();
        let finished = |id| {
            seen.iter().find_map(|e| match e {
                Event::Finished { job, outcome } if *job == id => Some(outcome.clone()),
                _ => None,
            })
        };
        assert_eq!(finished(build), Some(Outcome::Done));
        assert!(
            matches!(finished(fetch), Some(Outcome::Failed { message, .. }) if message == "offline")
        );
        assert!(!jobs.busy());
    }
}
