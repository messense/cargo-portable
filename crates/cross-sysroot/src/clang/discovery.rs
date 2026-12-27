//! Clang and `zig clang` discovery and version parsing.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::Clang;
use crate::{Libc, Target, toolchain::Probe};

/// zig's lib directory, from `zig env` (JSON before zig 0.14, ZON since).
pub(super) fn zig_lib_dir(zig: &Path) -> Result<PathBuf> {
    let out = crate::toolchain::output(Command::new(zig).arg("env"))?;
    match parse_zig_lib_dir(&out) {
        Some(dir) => Ok(dir),
        None => bail!("`{} env` printed no lib_dir:\n{out}", zig.display()),
    }
}

pub(super) fn parse_zig_lib_dir(env: &str) -> Option<PathBuf> {
    let line = env.lines().find(|l| l.contains("lib_dir"))?;
    let (_, rest) = line.split_once(['=', ':'])?;
    let value = rest
        .trim()
        .trim_end_matches(',')
        .strip_prefix('"')?
        .strip_suffix('"')?;
    Some(PathBuf::from(value.replace("\\\\", "\\")))
}

/// The `zig` executable of the `ziglang` Python package, if `python3` has it.
fn python_ziglang() -> Option<PathBuf> {
    let python = ["python3", "python"]
        .into_iter()
        .find_map(crate::toolchain::which)?;
    let dir = crate::toolchain::output(Command::new(python).args([
        "-c",
        "import os, ziglang; print(os.path.dirname(ziglang.__file__))",
    ]))
    .ok()?;
    let dir = PathBuf::from(dir.trim());
    ["zig", "zig.exe"]
        .into_iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
}

#[cfg(feature = "embedded-clang")]
pub(super) fn probe(exe: &Path) -> Result<String> {
    let version =
        crate::toolchain::output(Command::new(exe).env("LD_BIND_NOW", "1").arg("--version"))?;
    Ok(version
        .lines()
        .next()
        .context("empty clang version")?
        .to_owned())
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Discovery {
    Inspect,
    Setup,
    Execute { cache_version: bool },
}

fn discover(
    target: &Target,
    mode: Discovery,
    _rust: Option<&Probe<'_>>,
    _warn: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Option<Clang>> {
    if let Libc::Android(api) = target.libc
        && !crate::android::portable_for(target)?
    {
        return Clang::new(crate::android::tool(&crate::android::locate(api)?, "clang")).map(Some);
    }
    discover_host_driver(target, mode, _rust, _warn)
}

fn discover_host_driver(
    target: &impl std::fmt::Display,
    mode: Discovery,
    _rust: Option<&Probe<'_>>,
    _warn: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Option<Clang>> {
    let cache_version = mode
        == Discovery::Execute {
            cache_version: true,
        };
    if let Some(value) = std::env::var_os(crate::env_vars::CLANG).filter(|c| !c.is_empty()) {
        let mut path = PathBuf::from(value);
        if path.is_relative() && path.components().count() > 1 {
            path = std::path::absolute(path)?;
        }
        let clang =
            Clang::new(path.clone()).with_context(|| format!("CLANG={}", path.display()))?;
        if cache_version {
            clang.cache_version()
        } else {
            clang.version().map(|_| ())
        }
        .with_context(|| format!("CLANG={}", path.display()))?;
        return Ok(Some(clang));
    }
    #[cfg(feature = "embedded-clang")]
    let system = match super::embedded::discover_bundle(mode, _rust) {
        Ok(result) => return Ok(result),
        Err(err) => fallback(target, err, _warn),
    };
    #[cfg(not(feature = "embedded-clang"))]
    let system = find_system(target);
    // Rust-only builds can proceed without an automatically discovered compiler.
    if mode == Discovery::Setup {
        return Ok(system.ok());
    }
    let clang = system?;
    if cache_version {
        // A PATH launcher may compile even when it rejects --version.
        let _ = clang.cache_version();
    }
    Ok(Some(clang))
}

/// Inspect discovery without extracting the bundled driver. `None` means the
/// bundle's prerequisites are present, but the driver hasn't been tested.
/// Report why the bundle was skipped when a system compiler is found instead.
pub fn find_read_only(
    target: &Target,
    on_fallback: impl FnOnce(&anyhow::Error),
) -> Result<Option<Clang>> {
    find_read_only_with_probe(target, None, on_fallback)
}

/// Inspect the bundle against the same Rust installation as the other checks.
pub fn find_read_only_with_probe(
    target: &Target,
    rust: Option<&Probe<'_>>,
    on_fallback: impl FnOnce(&anyhow::Error),
) -> Result<Option<Clang>> {
    discover(target, Discovery::Inspect, rust, |err, _| on_fallback(err))
}

/// Prefer `$CLANG`, then the embedded driver, then system clang or zig.
pub fn find(target: &Target) -> Result<Clang> {
    find_with_probe(target, None)
}

/// Execute with the selected Rust installation without populating standalone driver metadata.
#[doc(hidden)]
pub fn find_with_probe(target: &Target, rust: Option<&Probe<'_>>) -> Result<Clang> {
    discover(
        target,
        Discovery::Execute {
            cache_version: false,
        },
        rust,
        |_, _| {},
    )?
    .context("missing clang")
}

/// Standalone commands can reuse the linker probe and cache native versions.
pub fn for_driver(
    target: &Target,
    rust: Option<&Probe<'_>>,
    on_fallback: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Clang> {
    discover(
        target,
        Discovery::Execute {
            cache_version: true,
        },
        rust,
        on_fallback,
    )?
    .context("missing clang")
}

/// Standalone platforms without a generated sysroot or `Target`.
pub fn for_triple_driver(
    triple: &str,
    rust: Option<&Probe<'_>>,
    on_fallback: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Clang> {
    discover_host_driver(
        &triple,
        Discovery::Execute {
            cache_version: true,
        },
        rust,
        on_fallback,
    )?
    .context("missing clang")
}

/// A missing compiler is fine for Rust-only builds, but an explicit override
/// must work. Pin the bundle without unpacking it. Check an existing driver
/// once here so a loader failure does not surprise every compiler wrapper.
pub fn for_setup(
    target: &Target,
    on_fallback: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Option<Clang>> {
    discover(target, Discovery::Setup, None, on_fallback)
}

/// Pin the compiler using the Rust installation already selected for linking.
pub fn for_toolchain(
    target: &Target,
    rust: &Probe<'_>,
    on_fallback: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Option<Clang>> {
    discover(target, Discovery::Setup, Some(rust), on_fallback)
}

#[cfg(feature = "embedded-clang")]
pub(super) fn fallback(
    target: &impl std::fmt::Display,
    err: anyhow::Error,
    warn: impl FnOnce(&anyhow::Error, &Path),
) -> Result<Clang> {
    let clang =
        find_system(target).with_context(|| format!("embedded clang unavailable: {err:#}"))?;
    warn(&err, &clang.exe);
    Ok(clang)
}

fn find_system(target: &impl std::fmt::Display) -> Result<Clang> {
    if let Some(p) = crate::toolchain::which_versioned("clang") {
        // The xcselect shim injects host include paths and a macOS SDK even
        // for cross targets. Only unwrap automatic discovery, never $CLANG.
        #[cfg(target_os = "macos")]
        if p == Path::new("/usr/bin/clang") {
            let path = crate::toolchain::output(
                Command::new("/usr/bin/xcrun")
                    .env_remove(crate::env_vars::SDKROOT)
                    .args(["--find", "clang"]),
            )?;
            let path = PathBuf::from(path.trim_end());
            anyhow::ensure!(
                path != p && path.is_file(),
                "xcrun did not locate the underlying clang"
            );
            return Clang::new(path);
        }
        return Clang::new(p);
    }
    if let Some(p) = crate::toolchain::which("zig").or_else(python_ziglang) {
        return Clang::new(p);
    }
    bail!(
        "compiling C or C++ for {target} needs clang, which was not found; install clang \
         (any version, for example `apt install clang` or `brew install llvm`) or zig \
         (for example `pip install ziglang`), or set CLANG to its path"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClangFlavor {
    Llvm,
    Apple,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClangVersion {
    pub flavor: ClangFlavor,
    pub major: u32,
}

impl ClangVersion {
    pub const fn is_apple(self) -> bool {
        matches!(self.flavor, ClangFlavor::Apple)
    }

    pub const fn supports_no_default_config(self) -> bool {
        match self.flavor {
            ClangFlavor::Apple => self.major >= 15,
            ClangFlavor::Llvm => self.major >= 16,
        }
    }

    pub const fn supports_bfloat16(self) -> bool {
        match self.flavor {
            ClangFlavor::Apple => self.major >= 16,
            ClangFlavor::Llvm => self.major >= 18,
        }
    }

    pub const fn supports_float16(self) -> bool {
        match self.flavor {
            ClangFlavor::Apple => self.major >= 14,
            ClangFlavor::Llvm => self.major >= 15,
        }
    }
}

/// Parsed flavor and major release from `clang --version`'s first line.
pub(crate) fn parse_version(line: &str) -> Option<ClangVersion> {
    let rest = line.split("clang version ").nth(1)?;
    let major = rest.split(['.', ' ']).next()?.parse().ok()?;
    let flavor = if line.contains("Apple") {
        ClangFlavor::Apple
    } else {
        ClangFlavor::Llvm
    };
    Some(ClangVersion { flavor, major })
}

pub(super) fn version_supports_no_default_config(line: &str) -> bool {
    parse_version(line).is_some_and(ClangVersion::supports_no_default_config)
}
