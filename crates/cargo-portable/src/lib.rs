//! Library API for `cargo-portable`: prepare cross-compilation sysroots and
//! wrapper executables (`cc`, `c++`, `ar`, `ranlib`), run them when invoked
//! under those names, and merge universal2 macOS artifacts.

mod archive;
mod cc;
mod link;
pub mod wrapper;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};

pub use cross_sysroot::{self, GlibcVersion, Libc, Sysroot, Target, Toolchain};

/// Builds for both macOS architectures, then merges them with `fat-macho`.
pub const UNIVERSAL2: &str = "universal2-apple-darwin";

/// One of the toolchain wrapper executables provided by `cargo-portable`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Cc,
    Cxx,
    Ar,
    Ranlib,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Cc, Tool::Cxx, Tool::Ar, Tool::Ranlib];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cc => "cc",
            Self::Cxx => "c++",
            Self::Ar => "ar",
            Self::Ranlib => "ranlib",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "cc" => Some(Self::Cc),
            "c++" => Some(Self::Cxx),
            "ar" => Some(Self::Ar),
            "ranlib" => Some(Self::Ranlib),
            _ => None,
        }
    }

    pub fn exe_name(self) -> String {
        if cfg!(windows) {
            format!("{}.exe", self.as_str())
        } else {
            self.as_str().to_string()
        }
    }
}

/// Run a wrapper tool using the config written in `config_dir`.
pub fn run_tool(tool: Tool, config_dir: &Path, args: Vec<OsString>) -> Result<ExitCode> {
    let config = wrapper::Config::read(config_dir)?;
    match tool {
        Tool::Cc => cc::run(&config, args, false),
        Tool::Cxx => cc::run(&config, args, true),
        Tool::Ar => archive::ar(&config, args),
        Tool::Ranlib => archive::ranlib(&config, args),
    }
}

/// If the current process was invoked via one of the wrapper links (`cc`,
/// `c++`, `ar`, `ranlib`), run that tool and return `Ok(Some(code))`.
pub fn try_run_from_argv0() -> Result<Option<ExitCode>> {
    let mut args = std::env::args_os();
    let Some(argv0) = args.next() else {
        return Ok(None);
    };
    let argv0 = PathBuf::from(argv0);
    let Some(tool) = argv0
        .file_stem()
        .and_then(|s| s.to_str())
        .and_then(Tool::from_name)
    else {
        return Ok(None);
    };
    // Resolve the wrapper directory from the link itself, not its target.
    let dir = argv0
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    run_tool(tool, dir, args.collect()).map(Some)
}

/// Parse target specs, expanding `universal2-apple-darwin` into both macOS
/// targets and deduplicating by triple while preserving order.
pub fn expand_targets<S: AsRef<str>>(specs: &[S]) -> Result<(Vec<Target>, bool)> {
    let mut universal = false;
    let mut targets: Vec<Target> = Vec::new();
    for spec in specs {
        let spec = spec.as_ref();
        let expanded: &[&str] = if spec == UNIVERSAL2 {
            universal = true;
            &["aarch64-apple-darwin", "x86_64-apple-darwin"]
        } else {
            &[spec]
        };
        for &s in expanded {
            let t = Target::parse(s)?;
            if !targets.iter().any(|x| x.triple == t.triple) {
                targets.push(t);
            }
        }
    }
    Ok((targets, universal))
}

/// Everything plain cargo needs to build for a set of targets.
#[derive(Clone, Debug)]
pub struct Setup {
    pub env: Vec<(String, String)>,
    pub rustflags: Vec<String>,
}

impl Setup {
    /// Prepare sysroots and wrappers under `wrapper_root`, linking to the
    /// current executable.
    pub fn prepare(tc: &Toolchain, targets: &[Target], wrapper_root: &Path) -> Result<Self> {
        let exe = std::env::current_exe().context("cannot locate the cargo-portable executable")?;
        Self::prepare_with_exe(tc, targets, wrapper_root, &exe)
    }

    /// Prepare sysroots and wrappers under `wrapper_root`, linking to `exe`.
    pub fn prepare_with_exe(
        tc: &Toolchain,
        targets: &[Target],
        wrapper_root: &Path,
        exe: &Path,
    ) -> Result<Self> {
        let mut env = Vec::new();
        let mut rustflags = Vec::new();
        for t in targets {
            let sysroot = cross_sysroot::prepare(tc, t)?;
            let dir = wrapper_root.join(t.spec());
            let config = wrapper::Config::new(tc, &sysroot);
            wrapper::create_for_exe(&dir, &config, exe)?;
            let tool_path = |tool: Tool| dir.join(tool.exe_name()).display().to_string();
            let upper = t.triple.to_uppercase().replace(['-', '.'], "_");
            let lower = t.triple.replace('-', "_");
            env.push((format!("CARGO_TARGET_{upper}_LINKER"), tool_path(Tool::Cc)));
            env.push((format!("CC_{lower}"), tool_path(Tool::Cc)));
            env.push((format!("CXX_{lower}"), tool_path(Tool::Cxx)));
            env.push((format!("AR_{lower}"), tool_path(Tool::Ar)));
            env.push((format!("RANLIB_{lower}"), tool_path(Tool::Ranlib)));
            // We build and ship libc++ for every target.
            env.push((format!("CXXSTDLIB_{lower}"), "c++".into()));
            match t.libc {
                Libc::Musl | Libc::Mingw => {
                    rustflags.push("-Clink-self-contained=yes".to_string());
                }
                Libc::Darwin
                    if std::env::var_os("SDKROOT").is_none()
                        && !env.iter().any(|(k, _)| k == "SDKROOT") =>
                {
                    // Use the generated SDK on every host. Otherwise rustc asks
                    // xcrun, which fails off macOS, and on macOS picks Xcode's
                    // SDK, whose .tbd files rust-lld may not be able to read.
                    // A user-set SDKROOT (needed for frameworks) wins.
                    env.push((
                        "SDKROOT".into(),
                        sysroot.dir.as_ref().unwrap().display().to_string(),
                    ));
                }
                _ => {}
            }
        }
        rustflags.dedup();
        Ok(Self { env, rustflags })
    }

    /// Combine existing `CARGO_ENCODED_RUSTFLAGS`/`RUSTFLAGS` with our
    /// rustflags, encoded with `\x1f`. Returns `None` when we add no flags.
    pub fn merged_rustflags(&self) -> Option<String> {
        if self.rustflags.is_empty() {
            return None;
        }
        let mut flags = existing_rustflags();
        flags.extend(self.rustflags.iter().cloned());
        Some(flags.join("\x1f"))
    }

    /// All environment variables to export, including `CARGO_ENCODED_RUSTFLAGS`
    /// when rustflags are needed.
    pub fn env_vars(&self) -> Vec<(String, String)> {
        let mut vars = self.env.clone();
        if let Some(flags) = self.merged_rustflags() {
            vars.push(("CARGO_ENCODED_RUSTFLAGS".into(), flags));
        }
        vars
    }

    /// Apply this setup's environment variables to a command.
    pub fn apply(&self, cmd: &mut Command) {
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        if let Some(flags) = self.merged_rustflags() {
            cmd.env("CARGO_ENCODED_RUSTFLAGS", flags);
            cmd.env_remove("RUSTFLAGS");
        }
    }
}

fn existing_rustflags() -> Vec<String> {
    if let Ok(v) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
        return v
            .split('\x1f')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Ok(v) = std::env::var("RUSTFLAGS") {
        return v.split_whitespace().map(String::from).collect();
    }
    Vec::new()
}

/// Merge each `aarch64-apple-darwin` executable, dylib and static library with
/// its `x86_64-apple-darwin` twin into the same relative path under
/// `universal2-apple-darwin`, returning the written output paths.
pub fn merge_universal2<P: AsRef<Path>>(artifacts: &[P]) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for f in artifacts.iter().map(AsRef::as_ref) {
        let ext = f.extension().and_then(|e| e.to_str());
        if !matches!(ext, None | Some("dylib" | "a")) || !f.is_file() {
            continue;
        }
        let Some(arm_dir) = f
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "aarch64-apple-darwin"))
        else {
            continue;
        };
        let rel = f.strip_prefix(arm_dir)?;
        let target_dir = arm_dir.parent().context("target dir")?;
        let x86 = target_dir.join("x86_64-apple-darwin").join(rel);
        let out = target_dir.join(UNIVERSAL2).join(rel);
        let mut fat = fat_macho::FatWriter::new();
        fat.add_file(&x86)?;
        fat.add_file(f)?;
        std::fs::create_dir_all(out.parent().context("output dir")?)?;
        fat.write_to_file(&out)?;
        written.push(out);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_name_round_trip() {
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.as_str()), Some(tool));
            let exe = tool.exe_name();
            if cfg!(windows) {
                assert_eq!(exe, format!("{}.exe", tool.as_str()));
            } else {
                assert_eq!(exe, tool.as_str());
            }
        }
        assert_eq!(Tool::from_name("cargo-portable"), None);
        assert_eq!(Tool::from_name("ld"), None);
    }

    #[test]
    fn universal2_builds_both_macos_targets_once() {
        let (targets, universal) =
            expand_targets(&["universal2-apple-darwin", "x86_64-apple-darwin"]).unwrap();
        let triples: Vec<_> = targets.iter().map(|t| t.triple.as_str()).collect();
        assert_eq!(triples, ["aarch64-apple-darwin", "x86_64-apple-darwin"]);
        assert!(universal);
    }

    #[test]
    fn expand_targets_deduplicates_preserving_order() {
        let (targets, universal) = expand_targets(&[
            "x86_64-unknown-linux-gnu.2.17",
            "aarch64-unknown-linux-musl",
            "x86_64-unknown-linux-gnu.2.28",
        ])
        .unwrap();
        let triples: Vec<_> = targets.iter().map(|t| t.triple.as_str()).collect();
        assert_eq!(
            triples,
            ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-musl"]
        );
        assert_eq!(targets[0].glibc(), Some(GlibcVersion::new(2, 17, 0)));
        assert!(!universal);
    }
}
