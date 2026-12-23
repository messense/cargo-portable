//! WASI `wasm-ld` and `wasm-component-ld` driver helpers.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::Result;

use super::args::requests_libcxx;
use crate::link;
use crate::wrapper::Config;

/// WASIp2 and WASIp3 require components. A missing linker must fail the link
/// rather than silently producing a core module.
pub(super) fn component_linker(config: &Config) -> Option<Command> {
    let wcld_name = if cfg!(windows) {
        "wasm-component-ld.exe"
    } else {
        "wasm-component-ld"
    };
    let wcld = config.rust_lld.with_file_name(wcld_name);
    matches!(
        config.target.triple.as_str(),
        "wasm32-wasip2" | "wasm32-wasip3"
    )
    .then(|| {
        let mut c = cross_sysroot::toolchain::lld_command(&wcld);
        if let Some(gcc_ld) = config
            .rust_lld
            .parent()
            .map(|d| d.join("gcc-ld"))
            .filter(|d| d.is_dir())
        {
            let mut paths = vec![gcc_ld];
            if let Some(existing) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                c.env("PATH", joined);
            }
        }
        c
    })
}

/// Insert `-L <libcxx_dir>` when C++ is linked while keeping `@rsp` files intact.
pub(super) fn build_wasm_ld_command(
    config: &Config,
    args: &[OsString],
    libcxx_dir: Option<&Path>,
) -> Command {
    let has_flavor = args.len() >= 2 && args[0] == "-flavor" && args[1] == "wasm";
    let rest = if has_flavor { &args[2..] } else { args };
    let mut cmd = if let Some(mut c) = component_linker(config) {
        if has_flavor {
            c.args(["-flavor", "wasm"]);
        }
        c
    } else {
        let mut c = cross_sysroot::toolchain::lld_command(&config.rust_lld);
        c.args(["-flavor", "wasm"]);
        c
    };

    if let Some(dir) = libcxx_dir {
        cmd.arg("-L").arg(dir);
    }
    cmd.args(rest);
    for dir in config.native_lib_dirs() {
        cmd.arg("-L").arg(dir);
    }
    cmd
}

/// The `wasm-ld` wrapper for WASI targets (`CARGO_TARGET_WASM32_WASIP*_LINKER`).
/// Pure Rust and C-only links pass straight through to `rust-lld` (or
/// `wasm-component-ld` on WASIp2 and WASIp3) without touching clang; links that
/// reference `-lc++` or `-lc++abi` lazily build and prepend `-L <libcxx_dir>`.
pub fn run_wasm_ld(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    let expanded = link::expand_response_files(args.clone())?;
    let libcxx_dir = if requests_libcxx(&expanded, &config.target) {
        let clang = config.clang()?;
        Some(cross_sysroot::libcxx::prepare(&clang, &config.target)?)
    } else {
        None
    };
    let mut cmd = build_wasm_ld_command(config, &args, libcxx_dir.as_deref());
    cmd.args(config.link_runtime(config.runtime_root().ok().as_deref(), &expanded, None));
    if crate::env_vars::is_verbose() {
        let rendered: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        eprintln!(
            "cargo-portable: {} {}",
            Path::new(cmd.get_program()).display(),
            rendered.join(" ")
        );
    }
    crate::run_child(&mut cmd, false)
}
