//! Where the build tools come from. v1: the host (`HostToolchain`). Wave 5 adds a packed toolchain downloaded into
//! the cache (Longshot's model), behind the same trait, so the builder does not change.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub trait Toolchain: Send + Sync {
    fn name(&self) -> &str;
    /// Tools setup.sh needs that this toolchain cannot provide.
    fn missing(&self) -> Vec<String>;
    /// Environment for script calls (`PATH` additions, `RUSTUP_HOME`…).
    fn env(&self) -> Vec<(OsString, OsString)>;
}

/// What upstream setup.sh's `step_tools` checks, in its order. `wine` is not here: the launcher always has a Proton.
pub const SETUP_TOOLS: &[&str] = &[
    "git",
    "curl",
    "unzip",
    "tar",
    "xz",
    "python3",
    "ninja",
    "glslangValidator",
    "clang-cl",
    "lld-link",
    "llvm-lib",
    "x86_64-w64-mingw32-gcc",
    "x86_64-w64-mingw32-strip",
    "widl",
    "cargo",
    "rustup",
    "make",
    "flex",
    "bison",
    "systemd-run",
    "unshare",
];

/// The host's own tools, found on `PATH`.
pub struct HostToolchain {
    pub path: Option<OsString>,
}

impl HostToolchain {
    pub fn from_env() -> Self {
        Self {
            path: std::env::var_os("PATH"),
        }
    }

    fn find(&self, tool: &str) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        std::env::split_paths(path)
            .map(|dir| dir.join(tool))
            .find(|p| is_executable(p))
    }
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

impl Toolchain for HostToolchain {
    fn name(&self) -> &str {
        "host"
    }

    fn missing(&self) -> Vec<String> {
        SETUP_TOOLS
            .iter()
            .filter(|t| self.find(t).is_none())
            .map(|t| t.to_string())
            .collect()
    }

    fn env(&self) -> Vec<(OsString, OsString)> {
        Vec::new()
    }
}

/// The Arch packages that provide `tools`, for the `yay -S …` line (task 1C fills the table).
pub fn arch_packages(tools: &[String]) -> Vec<&'static str> {
    let mut packages = Vec::new();
    for tool in tools {
        let package = match tool.as_str() {
            "git" => "git",
            "curl" => "curl",
            "unzip" => "unzip",
            "tar" => "tar",
            "xz" => "xz",
            "python3" => "python",
            "ninja" => "ninja",
            "glslangValidator" => "glslang",
            "clang-cl" => "clang",
            "lld-link" => "lld",
            "llvm-lib" => "llvm",
            "x86_64-w64-mingw32-gcc" => "mingw-w64-gcc",
            "x86_64-w64-mingw32-strip" => "mingw-w64-binutils",
            "widl" => "wine",
            "cargo" | "rustup" => "rustup",
            "make" => "make",
            "flex" => "flex",
            "bison" => "bison",
            "systemd-run" => "systemd",
            "unshare" => "util-linux",
            _ => continue,
        };
        if !packages.contains(&package) {
            packages.push(package);
        }
    }
    packages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tools_on_path() {
        let dir = tempfile::tempdir().unwrap();
        for tool in SETUP_TOOLS.iter().filter(|t| **t != "widl") {
            let p = dir.path().join(tool);
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        let host = HostToolchain {
            path: Some(dir.path().as_os_str().to_owned()),
        };
        assert_eq!(host.missing(), ["widl"]);
        assert_eq!(
            HostToolchain { path: None }.missing().len(),
            SETUP_TOOLS.len()
        );
    }

    #[test]
    fn arch_package_mapping_is_ordered_deduplicated_and_skips_unknown_tools() {
        let tools = [
            "clang-cl",
            "cargo",
            "rustup",
            "widl",
            "unknown",
            "lld-link",
            "clang-cl",
            "x86_64-w64-mingw32-gcc",
            "x86_64-w64-mingw32-strip",
            "systemd-run",
            "unshare",
        ]
        .map(str::to_owned);
        assert_eq!(
            arch_packages(&tools),
            [
                "clang",
                "rustup",
                "wine",
                "lld",
                "mingw-w64-gcc",
                "mingw-w64-binutils",
                "systemd",
                "util-linux"
            ]
        );
    }
}
