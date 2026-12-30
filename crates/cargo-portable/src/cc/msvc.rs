//! MSVC `clang-cl` and `lld-link` driver helpers.

use std::ffi::OsString;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::{Libc, Target};

use super::diagnostics::{exec_lld, trace_command};
use crate::link::{self, LinkEnv, Linker};
use crate::wrapper::Config;

mod response;

/// Use Clang's native CL frontend for cc-rs and CMake. Pass our GNU-only
/// SDK flags through /clang: without reinterpreting the caller's CL flags.
pub fn run_clang_cl(config: &Config, locked: bool, args: Vec<OsString>) -> Result<ExitCode> {
    let mut link_dir = None;
    if locked && let Some(prefix) = &config.native_prefix {
        // clang-cl may invoke the system linker directly. Inspect a copy of
        // its inputs without removing driver options or rewriting @files.
        let mut inputs = Vec::new();
        for arg in &args {
            let arg = arg
                .to_str()
                .context("non-UTF-8 argument in locked clang-cl")?;
            if let Some(path) = arg.strip_prefix('@') {
                let text = link::response_text(path)?;
                inputs.extend(response::words(&text).map(|s| s.replace('"', "")));
            } else {
                inputs.push(arg.to_owned());
            }
        }
        // clang-cl collects /clang: arguments into a separate driver command
        // line. Everything after /link already uses native linker syntax.
        let mut driver = inputs
            .iter()
            .map(String::as_str)
            .take_while(|a| !matches!(*a, "/link" | "-link"));
        let forwarded: Vec<_> = driver
            .clone()
            .filter_map(|arg| arg.strip_prefix(['/', '-'])?.strip_prefix("clang:"))
            .map(str::to_owned)
            .collect();
        let compile_only = driver.any(|a| {
            matches!(a, "-fsyntax-only" | "--version")
                || matches!(
                    a.strip_prefix(['/', '-']),
                    Some("c" | "E" | "EP" | "P" | "Zs" | "?" | "help")
                )
        }) || super::args::groups(&forwarded)
            .any(|(_, group)| group[0] == "-c" || super::args::no_object(&group[0]));
        if !compile_only {
            crate::native_prefix::reject_msvc_flags(crate::env_vars::MSVC_CL_FLAGS)?;
            for (_, group) in super::args::groups(&forwarded) {
                // Only driver -l requests become import libraries. A forwarded
                // -Xlinker -libpath:... already uses native linker syntax.
                if let Some(name) = group[0].strip_prefix("-l") {
                    let name = if name.is_empty() {
                        group.get(1).context("-l needs a value")?
                    } else {
                        name
                    };
                    inputs.push(format!("{}.lib", name.strip_suffix(".lib").unwrap_or(name)));
                } else {
                    inputs.extend(link::options(group).map(|(flag, _)| flag.to_owned()));
                }
            }
            crate::native_prefix::check_msvc_link(prefix, &inputs)?;
            link_dir = Some(prefix.join("lib"));
        }
    }
    let clang = config.clang_for_driver()?;
    let mut cmd = clang.command();
    cmd.arg("--driver-mode=cl");
    if let Some(dir) = link_dir {
        // /link consumes all remaining arguments, including any driver flags.
        cmd.arg("/clang:-Xlinker")
            .arg(format!("/clang:/libpath:{}", dir.display()));
    }
    if let Some(prefix) = &config.native_prefix {
        cmd.arg("/external:I").arg(prefix.join("include"));
    }
    for flag in clang.target_flags(&config.target, None)? {
        if flag.starts_with("--") {
            cmd.arg(flag);
        } else {
            cmd.arg(format!("/clang:{flag}"));
        }
    }
    // Keep the GNU driver's default C++ exception support. Explicit CL
    // options from the build script take precedence over these defaults.
    cmd.arg("/EHsc");
    cmd.arg(if link::msvc_static_crt(&[]) {
        "/MT"
    } else {
        "/MD"
    });
    for arg in args {
        if let Some(flag) = arg.to_str()
            && (flag.starts_with("-std=") || flag.starts_with("-march="))
        {
            cmd.arg(format!("/clang:{flag}"));
        } else {
            cmd.arg(arg);
        }
    }
    crate::run_child(&mut cmd, false)
}

/// Clang compiles for MSVC's static runtime (`/MT`) unless told otherwise,
/// but Rust links the DLL one (`/MD`) unless `+crt-static` is set, as
/// cc-rs does for MSVC's `cl.exe`. Callers that choose one themselves,
/// such as CMake with `--dependent-lib=`, keep theirs.
pub(super) fn msvc_runtime(target: &Target, args: &[String]) -> Option<&'static str> {
    let chosen = args
        .iter()
        .any(|a| a.starts_with("-fms-runtime-lib") || a.starts_with("--dependent-lib="));
    (target.libc == Libc::Msvc && !chosen).then(|| {
        if link::msvc_static_crt(args) {
            "-fms-runtime-lib=static"
        } else {
            "-fms-runtime-lib=dll"
        }
    })
}

/// The `lld-link` wrapper for MSVC targets (`CARGO_TARGET_<T>_LINKER`):
/// Keep rustc's link.exe-style arguments ahead of the SDK library directories.
pub fn run_lld_link(config: &Config, locked: bool, mut args: Vec<OsString>) -> Result<ExitCode> {
    let rust_libdir = config.target_libdir();
    let env = LinkEnv {
        target: &config.target,
        android_runtime: None,
        sysroot: config.sysroot.as_deref(),
        sdkroot: None,
        rust_libdir: &rust_libdir,
        extra_lib_dirs: Vec::new(),
        late_lib_dirs: Vec::new(),
        cxx: false,
        libstdcxx: None,
    };
    // rustc passes `-flavor link` itself, taking `lld-link` for rust-lld.
    if matches!(args.as_slice(), [f, l, ..] if f == "-flavor" && l == "link") {
        args.drain(..2);
    }
    let mut selectors = Vec::new();
    let mut inputs = locked.then(Vec::new);
    let _files = response::extract(&mut args, &mut selectors, inputs.as_mut())?;
    if let (Some(prefix), Some(inputs)) = (&config.native_prefix, inputs) {
        crate::native_prefix::check_msvc_link(prefix, &inputs)?;
    }
    let (linker, note) = link::select_linker(&config.target, &selectors);
    if let Some(note) = note {
        eprintln!("cargo-portable: note: {note}");
    }
    let mut cmd = match linker {
        Linker::Mold(program) => link::mold_command(program, &config.target.libc)?,
        _ => cross_sysroot::toolchain::lld_command(&config.rust_lld),
    };
    cmd.args(linker.flavor("link"))
        .args(args)
        .args(
            config
                .native_lib_dirs()
                .map(|p| format!("/libpath:{}", p.display())),
        )
        // LNK4099: Microsoft's static runtime names PDBs it does not ship.
        .args(["/Brepro", "/ignore:4099"])
        .args(link::msvc_libpaths(&env, &linker)?);
    trace_command(&cmd);
    exec_link(cmd, config, &linker)
}

pub(super) fn exec_link(
    mut cmd: Command,
    config: &Config,
    linker: &Linker<'_>,
) -> Result<ExitCode> {
    // Unlike LLD, mold looks for llvm-mt, not mt.exe. Expose versioned
    // installations to the linker only, including standalone cc invocations.
    let alias;
    if matches!(linker, Linker::Mold(_))
        && cmd.get_args().any(|a| {
            let a = a.to_string_lossy();
            a.starts_with('@')
                || a.split_once(':').is_some_and(|(flag, _)| {
                    flag.eq_ignore_ascii_case("/manifestinput")
                        || flag.eq_ignore_ascii_case("-manifestinput")
                })
        })
        && cross_sysroot::toolchain::which("llvm-mt").is_none()
        && let Some(mt) = crate::wrapper::llvm_tool("llvm-mt")?
    {
        alias = tempfile::tempdir()?;
        let name = format!("llvm-mt{}", std::env::consts::EXE_SUFFIX);
        crate::wrapper::link_exe(&mt, &alias.path().join(name))?;
        let path = std::env::var_os(crate::env_vars::PATH);
        cmd.env(
            crate::env_vars::PATH,
            crate::setup::join_path_env(&[], path.as_deref(), &[alias.path().to_owned()])?,
        );
    }
    exec_lld(cmd, config, &[])
}
