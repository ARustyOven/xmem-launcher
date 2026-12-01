//! The single rolling checkout of upstream (task 1B). Everything here shells out to `git`; no git library.
//!
//! `source/` belongs to the launcher. The feed is `git log HEAD..origin/<branch>` after a fetch, so it needs no
//! GitHub API and has no rate limit. A dirty checkout (anything `git status --porcelain` reports, except run.conf and
//! local, which .gitignore covers upstream) stops an update with a message instead of losing changes.
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use crate::prefs::Upstream;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub title: String,
    pub author: String,
    /// Committer time, seconds since the Unix epoch.
    pub time: i64,
}

impl Commit {
    pub fn short(&self) -> &str {
        &self.sha[..self.sha.len().min(7)]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SourceState {
    /// What `source/` has checked out (`None`: not cloned yet).
    pub head: Option<String>,
    /// `origin/<branch>` after the last fetch.
    pub upstream_head: Option<String>,
    /// Commits on `origin/<branch>` not in HEAD, newest first (the Home feed).
    pub behind: Vec<Commit>,
    /// Files `git status` reports as changed.
    pub dirty: Vec<String>,
}

pub struct Source<'a> {
    pub paths: &'a Paths,
    pub upstream: &'a Upstream,
}

impl Source<'_> {
    /// Clones (shallow is not enough: the feed and pins need history; use `--filter=blob:none`) or, if `source/`
    /// exists, makes sure `origin` is `upstream.url`.
    pub fn ensure_cloned(&self) -> Result<()> {
        todo!("1B")
    }

    /// `git fetch origin <branch>` (and tags).
    pub fn fetch(&self) -> Result<()> {
        todo!("1B")
    }

    pub fn state(&self, feed_limit: usize) -> Result<SourceState> {
        let _ = feed_limit;
        todo!("1B")
    }

    /// Recent commits of `origin/<branch>` for the pin picker, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<Commit>> {
        let _ = limit;
        todo!("1B")
    }

    /// What a build should check out: the pin if set (a full or abbreviated SHA that must resolve to a commit),
    /// otherwise `origin/<branch>`. Returns the full SHA.
    pub fn target(&self, pin: Option<&str>) -> Result<String> {
        let _ = pin;
        todo!("1B")
    }

    /// `git checkout --detach <sha>`. Refused when dirty.
    pub fn checkout(&self, sha: &str) -> Result<()> {
        let _ = sha;
        todo!("1B")
    }
}
