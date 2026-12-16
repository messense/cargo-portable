//! The `pkg-config` wrapper that cross builds and glibc builds name in
//! `PKG_CONFIG_<target>`. They search no host directories, so a library the
//! target has no `.pc` file for ends in pkg-config-rs's generic "not found";
//! this runs the real `pkg-config` and, when it fails, says why and what to
//! set instead.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};

use crate::wrapper::Config;

pub fn run(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    let code = match find_real() {
        Some(exe) => {
            let status = Command::new(&exe)
                .args(&args)
                .status()
                .with_context(|| format!("failed to run {}", exe.display()))?;
            if status.success() {
                return Ok(ExitCode::SUCCESS);
            }
            status.code().unwrap_or(1).clamp(1, 255) as u8
        }
        None => {
            eprintln!("cargo-portable: pkg-config was not found on PATH");
            1
        }
    };
    if let Some(note) = note(&config.target.triple, &args) {
        eprintln!("{note}");
    }
    Ok(ExitCode::from(code))
}

/// The packages a failed query asked for, such as `fontconfig` in
/// `--libs --cflags fontconfig` or `glib-2.0 >= 2.56`, and what to do.
fn note(triple: &str, args: &[OsString]) -> Option<String> {
    let mut packages: Vec<String> = Vec::new();
    for arg in args {
        let arg = arg.to_string_lossy();
        if arg.starts_with('-') {
            continue;
        }
        for name in arg.split_whitespace() {
            // Version comparisons such as `>= 2.56` follow a package name.
            if name.starts_with(|c: char| c.is_ascii_alphabetic())
                && !packages.iter().any(|p| p == name)
            {
                packages.push(name.to_string());
            }
        }
    }
    if packages.is_empty() {
        return None;
    }
    let lower = triple.replace('-', "_");
    let packages = packages
        .iter()
        .map(|p| format!("`{p}`"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        "cargo-portable: note: pkg-config looks for {packages} only in search paths you set for \
         {triple}, because the host's libraries may not match its sysroot. Enable the crate's \
         feature that builds the library from source (often `vendored`, `bundled` or `static`), \
         or set PKG_CONFIG_PATH_{lower} to the pkgconfig directory of a {triple} build of the \
         library and PKG_CONFIG_SYSROOT_DIR_{lower} to the sysroot it was built against."
    ))
}

/// The first `pkg-config` or `pkgconf` on `PATH` that is not this
/// executable.
fn find_real() -> Option<PathBuf> {
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).find_map(|dir| {
        ["pkg-config", "pkgconf"].iter().find_map(|name| {
            let exe = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            (exe.is_file() && !is_same_file(&exe, me.as_deref())).then_some(exe)
        })
    })
}

fn is_same_file(exe: &Path, me: Option<&Path>) -> bool {
    me.is_some_and(|me| exe.canonicalize().is_ok_and(|e| e == me))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn names_the_packages_a_query_asked_for() {
        let text = note(
            "x86_64-unknown-linux-gnu",
            &os(&[
                "--libs",
                "--cflags",
                "fontconfig",
                "glib-2.0 >= 2.56",
                "fontconfig",
            ]),
        )
        .unwrap();
        assert!(text.contains("`fontconfig`, `glib-2.0` only"), "{text}");
        assert!(text.contains("PKG_CONFIG_PATH_x86_64_unknown_linux_gnu"));
        assert!(text.contains("PKG_CONFIG_SYSROOT_DIR_x86_64_unknown_linux_gnu"));
        assert_eq!(note("x86_64-unknown-linux-gnu", &os(&["--version"])), None);
    }
}
