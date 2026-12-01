//! The single rolling checkout of upstream. Everything here shells out to `git`; no git library.
//!
//! `source/` belongs to the launcher. The feed is `git log HEAD..origin/<branch>` after a fetch, so it needs no
//! GitHub API and has no rate limit. A dirty checkout (anything `git status --porcelain` reports, except run.conf and
//! local, which .gitignore covers upstream) stops an update with a message instead of losing changes.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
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

static CLONE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn git(source: &Path, args: &[&str]) -> Result<Output> {
    let output = Command::new("git")
        .arg("-C")
        .arg(source)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("GIT_ASKPASS", "")
        .output()
        .with_context(|| format!("could not start git in {}", source.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail = stderr
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "git {} failed{}",
            args.first().copied().unwrap_or("command"),
            if tail.is_empty() {
                String::new()
            } else {
                format!(": {tail}")
            }
        );
    }
    Ok(output)
}

fn git_text(source: &Path, args: &[&str]) -> Result<String> {
    let output = git(source, args)?;
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn git_available(source: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(source)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("GIT_ASKPASS", "")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn is_hex_sha(value: &str) -> bool {
    value.len() >= 7 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn parse_commits(text: &str) -> Result<Vec<Commit>> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut fields = line.splitn(4, '\u{1f}');
            let sha = fields.next().unwrap_or_default();
            let title = fields.next().unwrap_or_default();
            let author = fields.next().unwrap_or_default();
            let time = fields.next().unwrap_or_default();
            if sha.is_empty() || fields.count() > 0 {
                bail!("git returned an invalid commit record");
            }
            let time = time
                .parse()
                .context("git returned an invalid commit time")?;
            Ok(Commit {
                sha: sha.to_owned(),
                title: title.to_owned(),
                author: author.to_owned(),
                time,
            })
        })
        .collect()
}

impl Source<'_> {
    /// Clone the configured branch into a sibling staging folder and rename it into place, or update `origin`.
    pub fn ensure_cloned(&self) -> Result<()> {
        let source = self.paths.source();
        if source.exists() {
            let is_empty = source.is_dir() && fs::read_dir(&source)?.next().is_none();
            if !is_empty {
                let inside = git_available(&source, &["rev-parse", "--is-inside-work-tree"]);
                if inside.as_deref() != Some("true") {
                    bail!(
                        "{} exists but is not a git working tree; it was left untouched",
                        source.display()
                    );
                }
                let current = git_available(&source, &["remote", "get-url", "origin"]);
                if current.as_deref() != Some(self.upstream.url.as_str()) {
                    if current.is_some() {
                        git(
                            &source,
                            &["remote", "set-url", "origin", &self.upstream.url],
                        )?;
                    } else {
                        git(&source, &["remote", "add", "origin", &self.upstream.url])?;
                    }
                }
                return Ok(());
            }
        }

        if let Some(parent) = source.parent() {
            fs::create_dir_all(parent)?;
        }
        let serial = CLONE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = source
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("source");
        let staging =
            source.with_file_name(format!(".{name}.clone-{}-{serial}", std::process::id()));
        if staging.exists() {
            fs::remove_dir_all(&staging)
                .context("could not clear previous clone staging folder")?;
        }
        let url = self.upstream.url.as_str();
        let branch = self.upstream.branch.as_str();
        let result = Command::new("git")
            .args(["clone", "--filter=blob:none", "--branch", branch, "--", url])
            .arg(&staging)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .env("GIT_ASKPASS", "")
            .output()
            .context("could not start git clone")?;
        if !result.status.success() {
            let stderr = String::from_utf8_lossy(&result.stderr);
            let tail = stderr
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            let _ = fs::remove_dir_all(&staging);
            bail!(
                "git clone failed{}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                }
            );
        }
        if source.exists() {
            fs::remove_dir(&source)
                .context("could not replace empty source folder after cloning")?;
        }
        fs::rename(&staging, &source)
            .with_context(|| format!("could not install cloned source at {}", source.display()))?;
        Ok(())
    }

    /// Fetch the configured branch and tags from origin.
    pub fn fetch(&self) -> Result<()> {
        self.ensure_cloned()?;
        let source = self.paths.source();
        let branch_ref = format!(
            "+refs/heads/{}:refs/remotes/origin/{}",
            self.upstream.branch, self.upstream.branch
        );
        let result = Command::new("git")
            .arg("-C")
            .arg(&source)
            .args(["fetch", "--prune", "--tags", "origin"])
            .arg(&branch_ref)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .env("GIT_ASKPASS", "")
            .output()
            .context("could not start git fetch")?;
        if !result.status.success() {
            let git_dir = git_available(&source, &["rev-parse", "--absolute-git-dir"])
                .map(PathBuf::from)
                .unwrap_or_else(|| source.join(".git"));
            let locks = ["index.lock", "shallow.lock"]
                .into_iter()
                .filter(|lock| git_dir.join(lock).exists())
                .collect::<Vec<_>>();
            let stderr = String::from_utf8_lossy(&result.stderr);
            let tail = stderr
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n");
            let lock_failure = locks.iter().any(|lock| stderr.contains(lock))
                || stderr.contains("could not lock")
                || stderr.contains("Unable to create");
            let lock_note = if locks.is_empty() || !lock_failure {
                String::new()
            } else {
                format!(
                    "; blocked by existing .git/{} lock (check that no git process is running, then remove the stale lock)",
                    locks.join(" and .git/")
                )
            };
            bail!(
                "git fetch failed{lock_note}{}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                }
            );
        }
        Ok(())
    }

    pub fn state(&self, feed_limit: usize) -> Result<SourceState> {
        let source = self.paths.source();
        if !source.exists() {
            return Ok(SourceState::default());
        }
        let head = git_available(&source, &["rev-parse", "--verify", "HEAD^{commit}"]);
        let remote_ref = format!("refs/remotes/origin/{}", self.upstream.branch);
        let upstream_head = git_available(
            &source,
            &["rev-parse", "--verify", &format!("{remote_ref}^{{commit}}")],
        );
        let behind = if head.is_some() && upstream_head.is_some() {
            let count = feed_limit.to_string();
            let range = format!("HEAD..{remote_ref}");
            let log = git_text(
                &source,
                &[
                    "log",
                    "--format=%H%x1f%s%x1f%an%x1f%ct",
                    "-n",
                    &count,
                    &range,
                ],
            )?;
            parse_commits(&log)?
        } else {
            Vec::new()
        };
        let dirty = dirty_paths(&source)?;
        Ok(SourceState {
            head,
            upstream_head,
            behind,
            dirty,
        })
    }

    /// Recent commits of `origin/<branch>` for the pin picker, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<Commit>> {
        let source = self.paths.source();
        let count = limit.to_string();
        let remote_ref = format!("refs/remotes/origin/{}", self.upstream.branch);
        let log = git_text(
            &source,
            &[
                "log",
                "--format=%H%x1f%s%x1f%an%x1f%ct",
                "-n",
                &count,
                &remote_ref,
            ],
        )?;
        parse_commits(&log)
    }

    /// `sha` and the commits before it, newest first, at most `limit` (the Home feed's installed build and what came
    /// before). Empty when the checkout does not have it.
    pub fn history_from(&self, sha: &str, limit: usize) -> Result<Vec<Commit>> {
        if !is_hex_sha(sha) {
            return Ok(Vec::new());
        }
        let source = self.paths.source();
        if !source.is_dir() {
            return Ok(Vec::new());
        }
        let count = limit.to_string();
        let spec = format!("{sha}^{{commit}}");
        let Some(log) = git_available(
            &source,
            &[
                "log",
                "--format=%H%x1f%s%x1f%an%x1f%ct",
                "-n",
                &count,
                &spec,
            ],
        ) else {
            return Ok(Vec::new());
        };
        parse_commits(&log)
    }

    /// What a build should check out. A pin must be a hexadecimal commit SHA, full or abbreviated.
    pub fn target(&self, pin: Option<&str>) -> Result<String> {
        let source = self.paths.source();
        let revision = if let Some(pin) = pin {
            if !is_hex_sha(pin) {
                bail!("pin must be a hexadecimal commit SHA of at least 7 characters");
            }
            format!("{pin}^{{commit}}")
        } else {
            format!("refs/remotes/origin/{}^{{commit}}", self.upstream.branch)
        };
        let resolved = git_text(&source, &["rev-parse", "--verify", &revision])
            .map_err(|error| anyhow!("could not resolve target commit {revision}: {error}"))?;
        if !is_hex_sha(&resolved) {
            bail!("git resolved target to an invalid commit SHA");
        }
        Ok(resolved)
    }

    /// Detach at a commit, refusing to discard any reported working tree changes.
    pub fn checkout(&self, sha: &str) -> Result<()> {
        let source = self.paths.source();
        if !is_hex_sha(sha) {
            bail!("checkout target must be a hexadecimal commit SHA");
        }
        let dirty = dirty_paths(&source)?;
        if !dirty.is_empty() {
            let listed = dirty.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if dirty.len() > 5 {
                format!(" and {} more", dirty.len() - 5)
            } else {
                String::new()
            };
            bail!("cannot checkout while source is dirty: {listed}{more}");
        }
        git(&source, &["checkout", "--detach", "--quiet", sha])?;
        Ok(())
    }
}

fn dirty_paths(source: &Path) -> Result<Vec<String>> {
    let output = git(
        source,
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    let mut records = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty());
    let mut paths = Vec::new();
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        // The launcher's own files: run.conf, and `local`, the symlink to the profile's state. Upstream's .gitignore
        // has `/local/`, which matches only a directory, so git still reports the symlink.
        if path == "run.conf" || path == "local" {
            continue;
        }
        paths.push(path);
        if (record[0] == b'R' || record[1] == b'R' || record[0] == b'C' || record[1] == b'C')
            && let Some(original) = records.next()
        {
            paths.push(String::from_utf8_lossy(original).into_owned());
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{TempHome, fake_upstream};

    fn git_test(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Author",
                "-c",
                "user.email=author@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn append_commit(repo: &Path, n: usize) {
        fs::write(repo.join("CHANGES"), format!("extra {n}\n")).unwrap();
        git_test(repo, &["add", "CHANGES"]);
        git_test(repo, &["commit", "-m", &format!("extra {n}")]);
    }

    #[test]
    fn clones_fetches_feed_and_resolves_pins() {
        let home = TempHome::new();
        let remote = fake_upstream(home.dir.path(), 1);
        let upstream = Upstream {
            url: remote.to_string_lossy().into_owned(),
            branch: "main".into(),
        };
        let source = Source {
            paths: &home.paths,
            upstream: &upstream,
        };
        source.ensure_cloned().unwrap();
        let initial = source.state(20).unwrap();
        assert_eq!(initial.behind, Vec::<Commit>::new());
        append_commit(&remote, 1);
        append_commit(&remote, 2);
        source.fetch().unwrap();
        let state = source.state(20).unwrap();
        assert_eq!(
            state
                .behind
                .iter()
                .map(|c| c.title.as_str())
                .collect::<Vec<_>>(),
            ["extra 2", "extra 1"]
        );
        assert!(state.behind.iter().all(|c| c.author == "Author"));
        assert_eq!(source.history(1).unwrap()[0].title, "extra 2");
        let before = source.history_from(&state.behind[0].sha, 5).unwrap();
        assert_eq!(
            before.iter().map(|c| c.title.as_str()).collect::<Vec<_>>()[..2],
            ["extra 2", "extra 1"]
        );
        assert!(before.len() <= 5);
        assert!(source.history_from("deadbee", 5).unwrap().is_empty());
        assert_eq!(before[0].author, "Author");
        let abbreviated = &state.behind[0].sha[..7];
        assert_eq!(
            source.target(Some(abbreviated)).unwrap(),
            state.behind[0].sha
        );
        assert_eq!(source.target(None).unwrap(), state.upstream_head.unwrap());
        assert!(source.target(Some("nope")).is_err());
    }

    #[test]
    fn checkout_refuses_dirty_files_but_ignores_upstream_ignored_paths() {
        let home = TempHome::new();
        let remote = fake_upstream(home.dir.path(), 2);
        let upstream = Upstream {
            url: remote.to_string_lossy().into_owned(),
            branch: "main".into(),
        };
        let source = Source {
            paths: &home.paths,
            upstream: &upstream,
        };
        source.ensure_cloned().unwrap();
        source.fetch().unwrap();
        let prior = source.target(None).unwrap();
        fs::write(home.paths.source().join("run.conf"), "GAME='fixture'\n").unwrap();
        // `local` is a symlink to the profile's state, as the launcher makes it; upstream's `/local/` does not
        // cover a symlink.
        let state = home.dir.path().join("profile-state");
        fs::create_dir_all(&state).unwrap();
        std::os::unix::fs::symlink(&state, home.paths.source().join("local")).unwrap();
        fs::create_dir_all(home.paths.source().join("deps")).unwrap();
        fs::write(home.paths.source().join("deps/data"), "data").unwrap();
        assert!(source.state(10).unwrap().dirty.is_empty());
        fs::write(home.paths.source().join("edited"), "dirty").unwrap();
        let error = source.checkout(&prior).unwrap_err().to_string();
        assert!(error.contains("edited"));
    }

    #[test]
    fn updates_origin_and_preserves_non_git_source() {
        let home = TempHome::new();
        let first = fake_upstream(home.dir.path(), 1);
        let upstream = Upstream {
            url: first.to_string_lossy().into_owned(),
            branch: "main".into(),
        };
        let source = Source {
            paths: &home.paths,
            upstream: &upstream,
        };
        source.ensure_cloned().unwrap();
        let second = home.dir.path().join("second");
        git_test(&first, &["clone", "--bare", ".", second.to_str().unwrap()]);
        let changed = Upstream {
            url: second.to_string_lossy().into_owned(),
            branch: "main".into(),
        };
        Source {
            paths: &home.paths,
            upstream: &changed,
        }
        .ensure_cloned()
        .unwrap();
        assert_eq!(
            git_text(&home.paths.source(), &["remote", "get-url", "origin"]).unwrap(),
            changed.url
        );

        fs::remove_dir_all(home.paths.source()).unwrap();
        fs::create_dir_all(home.paths.source()).unwrap();
        fs::write(home.paths.source().join("keep"), "preserve").unwrap();
        assert!(
            Source {
                paths: &home.paths,
                upstream: &changed
            }
            .ensure_cloned()
            .is_err()
        );
        assert_eq!(
            fs::read_to_string(home.paths.source().join("keep")).unwrap(),
            "preserve"
        );
    }
}
