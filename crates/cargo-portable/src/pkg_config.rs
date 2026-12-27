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

pub fn libdir(prefix: &Path) -> Result<String> {
    let paths = ["lib/pkgconfig", "lib64/pkgconfig", "share/pkgconfig"].map(|dir| prefix.join(dir));
    Ok(std::env::join_paths(paths)
        .context("invalid --native-prefix for pkg-config")?
        .to_string_lossy()
        .into_owned())
}

pub fn run(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    // CMake invokes the wrapper directly, without pkg-config-rs to
    // translate the target-specific variables.
    let native = std::env::var("HOST").is_ok_and(|h| h == config.target.triple);
    let setting = |key| {
        crate::target_env_keys(key, &config.target, native)
            .iter()
            .find_map(std::env::var_os)
    };
    let custom = config
        .native_prefix
        .as_ref()
        .and_then(|_| setting(crate::env_vars::PKG_CONFIG));
    let code = match find_real(custom) {
        Some(exe) => {
            let mut cmd = Command::new(&exe);
            if let Some(prefix) = &config.native_prefix {
                for key in [
                    crate::env_vars::PKG_CONFIG_LIBDIR,
                    crate::env_vars::PKG_CONFIG_PATH,
                    crate::env_vars::PKG_CONFIG_SYSROOT_DIR,
                ] {
                    if let Some(value) = setting(key) {
                        cmd.env(key, value);
                    } else if key == crate::env_vars::PKG_CONFIG_LIBDIR {
                        cmd.env(key, libdir(prefix)?);
                    }
                }
            }
            let status = cmd
                .args(&args)
                .status()
                .with_context(|| format!("failed to run {}", exe.display()))?;
            if status.success() {
                return Ok(ExitCode::SUCCESS);
            }
            crate::child_exit_code(status.code())
        }
        None => {
            eprintln!("cargo-portable: pkg-config was not found on PATH");
            ExitCode::FAILURE
        }
    };
    if let Some(note) = note(&config.target.triple, &args) {
        eprintln!("{note}");
    }
    Ok(code)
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
    let lower = crate::env_vars::tool_target_suffix(triple);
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

/// Use an explicit tool or search PATH, skipping our own wrapper.
pub fn find_real(custom: Option<OsString>) -> Option<PathBuf> {
    let me = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    if let Some(exe) = custom.map(PathBuf::from)
        && !is_same_file(&exe, me.as_deref())
    {
        return Some(exe);
    }
    let path = std::env::var_os(crate::env_vars::PATH).unwrap_or_default();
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
