//! The `cc`/`c++` driver. Link lines go to `rust-lld`; anything that
//! compiles goes to clang with the header pack's include directories.

use std::ffi::OsString;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::Libc;

use crate::link::{self, LinkEnv};
use crate::wrapper::Config;

const SOURCE_EXTS: &[&str] = &[
    "c", "cc", "cpp", "cxx", "c++", "C", "m", "mm", "s", "S", "asm", "i", "ii",
];

/// Whether this invocation compiles or preprocesses rather than links.
fn is_compile(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-c" | "-E" | "-S" | "-M" | "-MM" | "--version" | "-v" | "-###" | "-"
        ) || a.starts_with("-print-")
            || a.starts_with("--print-")
            || (!a.starts_with('-')
                && std::path::Path::new(a)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| SOURCE_EXTS.contains(&e)))
    })
}

pub fn run(config: &Config, args: Vec<OsString>, cxx: bool) -> Result<ExitCode> {
    let args = link::expand_response_files(args)?;
    if is_compile(&args) {
        let tc = config.toolchain()?;
        let mut cmd = cross_sysroot::clang::command(&tc, &config.target, cxx)?;
        cmd.args(&args);
        return exec(cmd);
    }
    let mut extra_lib_dirs = Vec::new();
    // Prepare libc++ only when the link asks for it.
    if args.iter().any(|a| a == "-lc++" || a == "-lc++abi") || cxx {
        let tc = config.toolchain()?;
        extra_lib_dirs.push(cross_sysroot::libcxx::prepare(&tc, &config.target)?);
    }
    let env = LinkEnv {
        target: &config.target,
        sysroot: config.sysroot.as_deref(),
        extra_lib_dirs,
    };
    let lld_args = link::lld_args(&env, &args)?;
    if std::env::var_os("CARGO_PORTABLE_VERBOSE").is_some_and(|v| !v.is_empty()) {
        eprintln!(
            "cargo-portable: {} {}",
            config.rust_lld.display(),
            lld_args.join(" ")
        );
    }
    let mut cmd = Command::new(&config.rust_lld);
    if lld_args.iter().map(|a| a.len() + 1).sum::<usize>() < 4096 {
        cmd.args(lld_args);
        return exec(cmd);
    }
    // Windows limits a command line to 32K characters, which a link line
    // easily exceeds, so pass long ones in a response file. `-flavor` and
    // MinGW's `-m` must stay on the command line, where lld looks for them.
    let mingw = config.target.libc == Libc::Mingw;
    let (head, rest) = lld_args.split_at(if mingw { 4 } else { 2 });
    cmd.args(head);
    // lld reads response files with Windows quoting on Windows hosts; ELF
    // can be told otherwise, and Mach-O always uses GNU quoting.
    let windows_quoting = cfg!(windows) && mingw;
    if config.target.is_elf() {
        cmd.arg("--rsp-quoting=posix");
    }
    let rsp = std::env::temp_dir().join(format!(
        "cargo-portable-{}-{}.rsp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::write(&rsp, link::response_file(rest, windows_quoting))
        .with_context(|| format!("failed to write {}", rsp.display()))?;
    cmd.arg(format!("@{}", rsp.display()));
    let code = exec(cmd);
    let _ = std::fs::remove_file(&rsp);
    code
}

fn exec(mut cmd: Command) -> Result<ExitCode> {
    let status = cmd
        .status()
        .with_context(|| format!("failed to run {:?}", cmd.get_program()))?;
    Ok(ExitCode::from(
        status.code().unwrap_or(1).clamp(0, 255) as u8
    ))
}
