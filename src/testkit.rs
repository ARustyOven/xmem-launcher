//! Test helpers: a throwaway launcher home and a fake upstream whose scripts replay fixtures.
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::paths::{InstallMode, Paths};

/// tests/fixtures/<name>.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// A launcher home in a temporary folder, removed on drop.
pub struct TempHome {
    pub dir: tempfile::TempDir,
    pub paths: Paths,
}

impl TempHome {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        let paths = Paths::new(
            dir.path().join("data"),
            dir.path().join("cache"),
            InstallMode::Development,
        );
        Self { dir, paths }
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

/// A script that prints the fixture named by `$FAKE_FIXTURE` (stdout) and exits with `$FAKE_EXIT` (default 0). It
/// also prints its arguments as `args: …` first, so tests can check what was called.
const FAKE_SCRIPT: &str = "#!/bin/bash\necho \"args: $*\"\nif [ -n \"${FAKE_FIXTURE:-}\" ]; then cat \"$FAKE_FIXTURE\"; fi\nexit \"${FAKE_EXIT:-0}\"\n";

/// A git repository standing in for upstream: `setup.sh`, `run.sh`, `env.sh` (all fake) and a .gitignore like
/// upstream's, with `commits` commits on `main`. Returns its path (use it as the upstream URL).
pub fn fake_upstream(root: &Path, commits: usize) -> PathBuf {
    let repo = root.join("upstream");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for name in ["setup.sh", "run.sh", "env.sh"] {
        let p = repo.join(name);
        std::fs::write(&p, FAKE_SCRIPT).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        repo.join(".gitignore"),
        "/deps/\n/local/\n/run.conf\n/target*/\n",
    )
    .unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "scripts"]);
    for n in 1..commits {
        std::fs::write(repo.join("CHANGES"), format!("{n}\n")).unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", &format!("change {n}")]);
    }
    repo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_upstream_replays_a_fixture() {
        let home = TempHome::new();
        let repo = fake_upstream(home.dir.path(), 3);
        let out = Command::new(repo.join("setup.sh"))
            .arg("mesa")
            .env("FAKE_FIXTURE", fixture("setup-missing-tools.txt"))
            .env("FAKE_EXIT", "1")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text, "args: mesa\ninstall first: clang-cl lld-link widl\n");
        let log = Command::new("git")
            .args(["rev-list", "--count", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(log.stdout).unwrap().trim(), "3");
    }
}
