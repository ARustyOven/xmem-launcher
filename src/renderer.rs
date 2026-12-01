//! Default FemtoVG/OpenGL startup with a single software-renderer retry, informed by
//! Longshot Launcher `src/renderer.rs` (GPL-3.0-or-later).
use anyhow::{Context, Result, ensure};
use std::process::Command;

const RETRY: &str = "XMEM_LAUNCHER_SOFTWARE_RETRY";

pub fn should_retry(default_backend: bool, already_retried: bool) -> bool {
    default_backend && !already_retried
}

pub fn retry_requested() -> bool {
    std::env::var_os(RETRY).is_some()
}

pub fn log_choice(paths: &crate::paths::Paths, software: bool) {
    let message = if software {
        "Window: software renderer (CPU)"
    } else {
        "Window: default renderer (FemtoVG/OpenGL)"
    };
    eprintln!("{message}");
    let path = crate::logbook::job_log(paths, "launcher");
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&paths.logs()));
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{message}");
    }
}

pub fn restart_software() -> Result<()> {
    let status = Command::new(std::env::current_exe().context("find launcher executable")?)
        .args(std::env::args_os().skip(1))
        .env("SLINT_BACKEND", "winit-software")
        .env(RETRY, "1")
        .status()
        .context("start launcher with software renderer")?;
    ensure!(
        status.success(),
        "software-renderer launcher exited with {status}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::should_retry;
    #[test]
    fn retries_only_a_default_renderer_failure_once() {
        assert!(should_retry(true, false));
        assert!(!should_retry(false, false));
        assert!(!should_retry(true, true));
    }
}
