//! MSVC `clang-cl` and `lld-link` driver helpers.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;
use cross_sysroot::{Libc, Target};

use super::diagnostics::exec_lld;
use crate::link::{self, LinkEnv};
use crate::wrapper::Config;

/// Use Clang's native CL frontend for cc-rs and CMake. Pass our GNU-only
/// SDK flags through /clang: without reinterpreting the caller's CL flags.
pub fn run_clang_cl(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    let clang = config.clang()?;
    let mut cmd = clang.command();
    cmd.arg("--driver-mode=cl");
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
/// rustc's link.exe-style arguments go to `rust-lld -flavor link`, with the
/// SDK's library directories after its own. Response files pass through, as
/// lld-link reads rustc's UTF-16 ones itself.
pub fn run_lld_link(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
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
    let rest = match args.as_slice() {
        [f, l, rest @ ..] if f == "-flavor" && l == "link" => rest,
        _ => &args[..],
    };
    let mut cmd = cross_sysroot::toolchain::lld_command(&config.rust_lld);
    cmd.args(["-flavor", "link"])
        .args(rest)
        .args(
            config
                .native_lib_dirs()
                .map(|p| format!("/libpath:{}", p.display())),
        )
        // LNK4099: Microsoft's static runtime names PDBs it does not ship.
        .args(["/Brepro", "/ignore:4099"])
        .args(link::msvc_libpaths(&env)?);
    if crate::env_vars::is_verbose() {
        let rendered: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy()).collect();
        eprintln!(
            "cargo-portable: {} {}",
            Path::new(cmd.get_program()).display(),
            rendered.join(" ")
        );
    }
    exec_lld(cmd, config)
}
