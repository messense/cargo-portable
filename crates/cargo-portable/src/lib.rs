//! Library API for `cargo-portable`: prepare cross-compilation sysroots and
//! wrapper executables (`cc`, `c++`, `ar`, `ranlib`, `nm`), run them when invoked
//! under those names, and merge universal2 macOS artifacts.

#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout))]

// Tool drivers write their own output and diagnostics when invoked by argv[0].
#[allow(clippy::print_stdout)]
mod archive;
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
pub use audit::{apple, ios, macho, pe};
#[doc(hidden)]
pub use cc::DriverArgs;
pub use libstdcxx::Libstdcxx;
#[doc(hidden)]
pub use link::run_ld_cli;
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
        let name = strip_exe(name);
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

/// Run a wrapper tool using the config written in `config_dir`.
pub fn run_tool(tool: Tool, config_dir: &Path, args: Vec<OsString>) -> Result<ExitCode> {
    dispatch(tool, config_dir, args, false)
}

fn dispatch(
    tool: Tool,
    config_dir: &Path,
    args: Vec<OsString>,
    replace_process: bool,
) -> Result<ExitCode> {
    if tool == Tool::Dlltool {
        return dlltool::run(args);
    }
    let (config, runtime_root) = wrapper::Config::read_for_tool(config_dir)?;
    if matches!(config.target.libc, Libc::Android(_))
        && !config.portable_android
        && matches!(tool, Tool::Ar | Tool::Ranlib)
    {
        let root = config.sysroot.as_deref().context("missing NDK sysroot")?;
        let name = if tool == Tool::Ar {
            "llvm-ar"
        } else {
            "llvm-ranlib"
        };
        let status = Command::new(cross_sysroot::android::tool(root, name))
            .args(args)
            .status()?;
        return Ok(child_exit_code(status.code()));
    }
    match tool {
        Tool::Cc | Tool::Cxx => cc::run(
            config,
            runtime_root.as_deref(),
            args,
            tool == Tool::Cxx,
            replace_process,
        ),
        Tool::ClangCl => cc::run_clang_cl(&config, args),
        Tool::Ar | Tool::Ranlib => archive::wrapper(&config, tool, args),
        Tool::Nm => nm::run(args),
        Tool::WasmLd => cc::run_wasm_ld(&config, args),
        Tool::LldLink => cc::run_lld_link(&config, args),
        Tool::PkgConfig => pkg_config::run(&config, args),
        Tool::Dlltool => unreachable!(),
    }
}

/// Run the `cc` (or, with `cxx`, `c++`) driver for `target` without a
/// wrapper directory. It prepares the same sysroot and resolves the same
/// clang as [`Setup::prepare`], so it builds what the wrapper would.
pub fn run_cc(tc: &Toolchain, target: &Target, args: Vec<OsString>, cxx: bool) -> Result<ExitCode> {
    run_cc_with_native_prefix(tc, target, args, cxx, None)
}

#[allow(clippy::print_stderr)]
fn warn_fallback(err: &anyhow::Error, path: &Path) {
    eprintln!(
        "warning: embedded clang unavailable: {err:#}; falling back to {}",
        path.display()
    );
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

/// If the current process was invoked via one of the wrapper links (`cc`,
/// `c++`, `ar`, `ranlib`, `nm`), run that tool and return `Ok(Some(code))`.
pub fn try_run_from_argv0() -> Result<Option<ExitCode>> {
    dispatch_argv0(false, None)
}

/// CLI entry point for wrapper links. May replace the process on Unix.
pub fn run_wrapper_cli() -> Result<Option<ExitCode>> {
    dispatch_argv0(true, None)
}

/// Run a configured wrapper or supply the implicit standalone CLI arguments.
#[doc(hidden)]
pub fn run_wrapper_or_alias(prefix: &mut Vec<OsString>) -> Result<Option<ExitCode>> {
    dispatch_argv0(true, Some(prefix))
}

fn strip_exe(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem,
        _ => name,
    }
}

#[allow(clippy::print_stdout)]
fn dispatch_argv0(
    replace_process: bool,
    prefix: Option<&mut Vec<OsString>>,
) -> Result<Option<ExitCode>> {
    let mut args = std::env::args_os();
    let Some(argv0) = args.next() else {
        return Ok(None);
    };
    let argv0 = PathBuf::from(argv0);
    let Some(filename) = argv0.file_name().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    // A deployment floor such as .2.17 is part of the target, not an extension.
    let name = strip_exe(filename);
    if let Some(tool) = Tool::from_name(name) {
        return dispatch(
            tool,
            argv0.parent().unwrap(),
            args.collect(),
            replace_process,
        )
        .map(Some);
    }
    // Tools in <target>/bin may be invoked by bare name through PATH.
    // Resolve the link itself, not its target (the cargo-portable binary).
    let cross_bin = || -> Result<PathBuf> {
        let link = if argv0.components().count() == 1 {
            cross_sysroot::toolchain::which(filename).context("cannot locate cross tool on PATH")?
        } else {
            argv0.clone()
        };
        // A PATH entry may itself be a symlink to a generated bin directory.
        std::path::absolute(link)?
            .parent()
            .context("missing cross tool directory")?
            .canonicalize()
            .context("cannot resolve cross tool directory")
    };
    #[cfg(target_os = "linux")]
    if matches!(name, "xcrun" | "libtool") {
        let mut args = args.peekable();
        if name == "xcrun" && args.next_if_eq("libtool").is_none() {
            let args: Vec<_> = args.collect();
            let query = match args.as_slice() {
                [query] => query,
                [flag, sdk, query] | [query, flag, sdk] if flag == "--sdk" && sdk == "macosx" => {
                    query
                }
                _ => anyhow::bail!("expected a macOS SDK query or `xcrun libtool -static`"),
            };
            let sdk =
                std::env::var(env_vars::SDKROOT).context("macOS SDK query requires SDKROOT")?;
            match query.to_str() {
                Some("--show-sdk-path") => println!("{sdk}"),
                Some("--show-sdk-version") => {
                    println!("{}", cross_sysroot::darwin_sdk_version(Path::new(&sdk))?)
                }
                _ => anyhow::bail!("unsupported xcrun query: {query:?}"),
            }
            return Ok(Some(ExitCode::SUCCESS));
        }
        if let Some(tool) = cross_sysroot::toolchain::which_versioned("llvm-libtool-darwin") {
            return run_child(Command::new(tool).args(args), replace_process).map(Some);
        }
        return libtool::run(args.collect()).map(Some);
    }
    #[cfg(target_os = "linux")]
    if name == "install_name_tool" {
        let bin = cross_bin()?;
        let config = wrapper::Config::read(bin.parent().context("missing wrapper directory")?)?;
        return objcopy::run(
            &config.rust_sysroot,
            &config.rust_lld,
            name,
            args.collect(),
            replace_process,
        )
        .map(Some);
    }
    if let Some((spec, suffix)) = name.rsplit_once('-')
        && let Some(tool) = ["strip", "objcopy", "ld"]
            .into_iter()
            .find(|t| suffix.eq_ignore_ascii_case(t))
        && let Some(prefix) = prefix
    {
        prefix.push(tool.into());
        if tool == "ld" && !spec.eq_ignore_ascii_case("portable") {
            prefix.push(format!("--target={}", spec.to_ascii_lowercase()).into());
        }
        return Ok(None);
    }
    if let Some((spec, suffix)) = name.rsplit_once('-')
        && let Some(&(_, tool)) = wrapper::PREFIXED_TOOLS
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(suffix))
    {
        let bin = cross_bin()?;
        let dir = bin.parent().unwrap_or(&bin);
        if let Some(prefix) = prefix {
            // Only generated bin/ links use ../config. Never suppress a broken
            // config, or mistake an unrelated ancestor's config for a wrapper.
            let portable = spec.eq_ignore_ascii_case("portable");
            if portable
                || !bin
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case("bin"))
                || dir
                    .join("config")
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                if !portable && matches!(tool, Tool::Ar | Tool::Ranlib) {
                    return archive::prefixed(&spec.to_ascii_lowercase(), tool, args.collect())
                        .map(Some);
                }
                prefix.push(tool.as_str().into());
                if !portable && matches!(tool, Tool::Cc | Tool::Cxx) {
                    prefix.push(format!("--target={}", spec.to_ascii_lowercase()).into());
                }
                return Ok(None);
            }
        }
        return dispatch(tool, dir, args.collect(), replace_process).map(Some);
    }
    Ok(None)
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
