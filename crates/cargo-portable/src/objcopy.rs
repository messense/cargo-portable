//! Rust ships LLVM's multi-call object editor alongside the host linker.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Result, ensure};

pub fn standalone(strip: bool, args: Vec<OsString>) -> Result<ExitCode> {
    let tc = crate::Toolchain::detect_read_only()?;
    let name = if strip { "llvm-strip" } else { "llvm-objcopy" };
    run(&tc.sysroot, &tc.rust_lld(), name, args, true)
}

pub(crate) fn run(
    sysroot: &Path,
    rust_lld: &Path,
    name: &str,
    args: Vec<OsString>,
    replace_process: bool,
) -> Result<ExitCode> {
    let exe = rust_lld.with_file_name(format!("rust-objcopy{}", std::env::consts::EXE_SUFFIX));
    ensure!(exe.is_file(), "missing host Rust tool: {}", exe.display());
    #[cfg(unix)]
    let (mut cmd, key, mut paths) = {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new(exe);
        cmd.arg0(name);
        let key = if cfg!(target_os = "macos") {
            "DYLD_FALLBACK_LIBRARY_PATH"
        } else {
            "LD_LIBRARY_PATH"
        };
        (cmd, key, vec![sysroot.join("lib")])
    };
    // Windows has no CommandExt::arg0. Keep the private alias alive until
    // the child exits and let its DLL loader find the original toolchain.
    #[cfg(windows)]
    let staging;
    #[cfg(windows)]
    let (mut cmd, key, mut paths) = {
        let cmd = if name == "llvm-strip" {
            staging = tempfile::tempdir()?;
            let alias = staging.path().join("llvm-strip.exe");
            crate::wrapper::link_exe(&exe, &alias)?;
            Command::new(alias)
        } else {
            Command::new(exe)
        };
        (
            cmd,
            "PATH",
            vec![sysroot.join("bin"), rust_lld.parent().unwrap().to_owned()],
        )
    };
    if let Some(existing) = std::env::var_os(key) {
        paths.extend(std::env::split_paths(&existing));
    }
    cmd.env(key, std::env::join_paths(paths)?).args(args);
    crate::run_child(&mut cmd, replace_process)
}
