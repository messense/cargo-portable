//! Library API for `cargo-portable`: prepare cross-compilation sysroots and
//! wrapper executables (`cc`, `c++`, `ar`, `ranlib`, `nm`), run them when invoked
//! under those names, and merge universal2 macOS artifacts.

#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout))]

// Tool drivers write their own output and diagnostics when invoked by argv[0].
mod apple_targets;
#[allow(clippy::print_stdout)]
mod archive;
mod argv0;
mod atomic_file;
pub mod audit;
#[allow(clippy::print_stderr)]
mod cc;
mod cmake;
mod dlltool;
pub mod env_vars;
mod libstdcxx;
#[cfg(target_os = "linux")]
#[allow(clippy::print_stderr)]
mod libtool;
#[allow(clippy::print_stderr)]
mod link;
#[doc(hidden)]
pub mod link_evidence;
mod native_prefix;
#[allow(clippy::print_stdout)]
pub mod nm;
mod objcopy;
#[allow(clippy::print_stderr)]
mod pkg_config;
mod setup;
mod universal2;
pub mod wrapper;

#[doc(hidden)]
pub use archive::standalone as run_archive_cli;
#[doc(hidden)]
pub use argv0::run_wrapper_or_alias;
pub(crate) use argv0::strip_exe;
pub use argv0::{run_tool, run_wrapper_cli, try_run_from_argv0};
pub use audit::{apple, ios, macho, pe};
#[doc(hidden)]
pub use cc::{DriverArgs, warn_fallback as warn_clang_fallback};
pub use libstdcxx::Libstdcxx;
#[doc(hidden)]
pub use link::run_ld_cli;
#[doc(hidden)]
pub use native_prefix::lib_dirs as native_lib_dirs;
#[doc(hidden)]
pub use objcopy::standalone as run_objcopy_cli;
pub use pkg_config::{find_real as find_pkg_config, libdir as pkg_config_libdir};
pub use setup::{RustTarget, Setup, expand_targets, target_env_keys};
pub use universal2::{UNIVERSAL2, merge_universal2, merge_universal2_pair};

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};

pub use cross_sysroot::{self, GlibcVersion, Libc, Sysroot, Target, Toolchain};

/// Preserve ordinary child exit codes without turning Windows exceptions
/// (negative as i32) or Unix signals into success.
pub fn child_exit_code(code: Option<i32>) -> ExitCode {
    match code {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => ExitCode::from(code.clamp(1, 255) as u8),
        None => ExitCode::FAILURE,
    }
}

/// One of the toolchain wrapper executables provided by `cargo-portable`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Cc,
    Cxx,
    ClangCl,
    Ar,
    Ranlib,
    Nm,
    WasmLd,
    /// `lld-link`, the linker rustc runs for `*-pc-windows-msvc`. rustc
    /// passes it link.exe-style arguments, as the name tells it to.
    LldLink,
    /// `pkg-config`, which `PKG_CONFIG_<target>` names where host libraries
    /// are kept out; it explains a library it cannot find.
    PkgConfig,
    /// `<arch>-w64-mingw32-dlltool`, which rustc looks up on `PATH`; it needs
    /// no target config, so it is not in [`Tool::ALL`].
    Dlltool,
}

impl Tool {
    /// The tools in each target's wrapper directory.
    pub const ALL: [Tool; 9] = [
        Tool::Cc,
        Tool::Cxx,
        Tool::ClangCl,
        Tool::Ar,
        Tool::Ranlib,
        Tool::Nm,
        Tool::WasmLd,
        Tool::LldLink,
        Tool::PkgConfig,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cc => "cc",
            Self::Cxx => "c++",
            Self::ClangCl => "clang-cl",
            Self::Ar => "ar",
            Self::Ranlib => "ranlib",
            Self::Nm => "nm",
            Self::WasmLd => "wasm-ld",
            Self::LldLink => "lld-link",
            Self::PkgConfig => "pkg-config",
            Self::Dlltool => "dlltool",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let name = argv0::strip_exe(name);
        if name.rsplit('-').next()?.eq_ignore_ascii_case("dlltool") {
            return Some(Self::Dlltool);
        }
        Self::ALL
            .into_iter()
            .find(|tool| name.eq_ignore_ascii_case(tool.as_str()))
    }

    pub fn exe_name(self) -> String {
        if cfg!(windows) {
            format!("{}.exe", self.as_str())
        } else {
            self.as_str().to_string()
        }
    }

    pub(crate) fn compilers(target: &Target) -> (Self, Self) {
        if target.libc == Libc::Msvc {
            (Self::ClangCl, Self::ClangCl)
        } else {
            (Self::Cc, Self::Cxx)
        }
    }
}

/// Run the `cc` (or, with `cxx`, `c++`) driver for `target` without a
/// wrapper directory. It prepares the same sysroot and resolves the same
/// clang as [`Setup::prepare`], so it builds what the wrapper would.
pub fn run_cc(tc: &Toolchain, target: &Target, args: Vec<OsString>, cxx: bool) -> Result<ExitCode> {
    run_cc_with_native_prefix(tc, target, args, cxx, None)
}

/// Like [`run_cc`], with an optional target dependency installation.
pub fn run_cc_with_native_prefix(
    tc: &Toolchain,
    target: &Target,
    args: Vec<OsString>,
    cxx: bool,
    prefix: Option<&Path>,
) -> Result<ExitCode> {
    let args = link::expand_args(args, target.libc == Libc::Darwin)?;
    cc::standalone(Some(tc), target, args, cxx, prefix, false)
}

/// CLI entry point. Unlike the library API this may replace the process.
pub fn run_cc_cli(
    target: &Target,
    args: Vec<OsString>,
    cxx: bool,
    prefix: Option<&Path>,
) -> Result<ExitCode> {
    let args = link::expand_args(args, target.libc == Libc::Darwin)?;
    cc::standalone(None, target, args, cxx, prefix, true)
}

/// Validate and absolutize a prefix as the build wrappers do.
pub fn resolve_native_prefix(p: &Path) -> Result<PathBuf> {
    anyhow::ensure!(
        p.is_dir(),
        "--native-prefix is not a directory: {}",
        p.display()
    );
    let p = std::path::absolute(p)?;
    let path = p.to_str().context("--native-prefix must be UTF-8")?;
    // Paths are serialized into both a line-based config and CMake lists.
    anyhow::ensure!(
        !path.contains(['\r', '\n', ';', '"']),
        "unsupported character in --native-prefix: {path:?}"
    );
    Ok(p)
}

#[doc(hidden)]
pub fn run_child(cmd: &mut Command, replace_process: bool) -> Result<ExitCode> {
    if replace_process {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            return Err(cmd.exec())
                .with_context(|| format!("failed to run {:?}", cmd.get_program()));
        }
    }
    let status = cmd
        .status()
        .with_context(|| format!("failed to run {:?}", cmd.get_program()))?;
    Ok(child_exit_code(status.code()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_zero_child_exit_code_succeeds() {
        assert_eq!(child_exit_code(Some(0)), ExitCode::SUCCESS);
        assert_eq!(child_exit_code(Some(37)), ExitCode::from(37));
        assert_eq!(child_exit_code(Some(256)), ExitCode::from(255));
        assert_eq!(child_exit_code(None), ExitCode::FAILURE);
        // Windows STATUS_ACCESS_VIOLATION.
        assert_eq!(
            child_exit_code(Some(0xc0000005u32 as i32)),
            ExitCode::FAILURE
        );
    }

    #[test]
    fn tool_name_round_trip() {
        for tool in Tool::ALL {
            assert_eq!(Tool::from_name(tool.as_str()), Some(tool));
            let upper = tool.as_str().to_ascii_uppercase();
            assert_eq!(Tool::from_name(&upper), Some(tool));
            assert_eq!(Tool::from_name(&format!("{upper}.EXE")), Some(tool));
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
}
