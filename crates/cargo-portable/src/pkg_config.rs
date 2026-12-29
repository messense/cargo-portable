//! The `pkg-config` wrapper that cross builds and glibc builds name in
//! `PKG_CONFIG_<target>`. They search no host directories, so a library the
//! target has no `.pc` file for ends in pkg-config-rs's generic "not found";
//! locked prefixes answer queries internally. Otherwise run the real tool
//! and explain how to supply target libraries when it fails.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::{Libc, Target};

use crate::wrapper::Config;
use crate::{Tool, env_vars, target_env_keys};

pub fn libdir(prefix: &Path) -> Result<String> {
    let paths = ["lib/pkgconfig", "lib64/pkgconfig", "share/pkgconfig"].map(|dir| prefix.join(dir));
    Ok(std::env::join_paths(paths)
        .context("invalid --native-prefix for pkg-config")?
        .to_string_lossy()
        .into_owned())
}

/// Keep host libraries out of cross builds and pinned glibc sysroots.
/// Even on the host triple, glibc builds use the pack's headers, so finding
/// a system library can leave its consumers without the matching headers.
pub(crate) fn env_for_target(
    host: &str,
    target: &Target,
    sysroot: Option<&Path>,
    wrapper_dir: &Path,
    native_libdir: Option<String>,
    is_env_set: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let native = target.triple == host;
    if native_libdir.is_none() && native && !matches!(target.libc, Libc::Glibc(_)) {
        return Vec::new();
    }
    let lower = env_vars::tool_target_suffix(&target.triple);
    let configured = |key| {
        target_env_keys(key, target, native)
            .iter()
            .any(|k| is_env_set(k))
    };
    let custom_libdir = configured(env_vars::PKG_CONFIG_LIBDIR);
    if custom_libdir && native_libdir.is_none() {
        return Vec::new();
    }
    // Only LIBDIR replaces pkg-config's default host search directories.
    let overlay = native_libdir.is_some();
    let libdir = (
        format!("{}_{lower}", env_vars::PKG_CONFIG_LIBDIR),
        native_libdir.unwrap_or_default(),
    );
    if !overlay
        && (configured(env_vars::PKG_CONFIG_PATH) || configured(env_vars::PKG_CONFIG_SYSROOT_DIR))
    {
        return vec![libdir];
    }
    let mut env = Vec::new();
    // Installed .pc files already contain the final absolute prefix.
    if !overlay {
        env.push((
            format!("{}_{lower}", env_vars::PKG_CONFIG_SYSROOT_DIR),
            sysroot.unwrap_or(wrapper_dir).display().to_string(),
        ));
    }
    if !custom_libdir {
        env.push(libdir);
    }
    // Our pkg-config explains a library it cannot find, unless the user
    // chose another pkg-config.
    if !configured(env_vars::PKG_CONFIG) {
        env.push((
            format!("{}_{lower}", env_vars::PKG_CONFIG),
            wrapper_dir
                .join(Tool::PkgConfig.exe_name())
                .display()
                .to_string(),
        ));
    }
    env
}

pub fn run(config: &Config, locked: bool, args: Vec<OsString>) -> Result<ExitCode> {
    if locked {
        let prefix = config
            .native_prefix
            .as_deref()
            .context("missing locked native prefix")?;
        let output = cross_sysroot::native::pkg_config(
            prefix,
            &args
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            cross_sysroot::native::Platform::for_target(&config.target)?.format(),
        )?;
        writeln!(std::io::stdout().lock(), "{output}")?;
        return Ok(ExitCode::SUCCESS);
    }
    // CMake invokes the wrapper directly, without pkg-config-rs to
    // translate the target-specific variables.
    let native = std::env::var("HOST").is_ok_and(|h| h == config.target.triple);
    let setting = |key| {
        target_env_keys(key, &config.target, native)
            .iter()
            .find_map(std::env::var_os)
    };
    let custom = config
        .native_prefix
        .as_ref()
        .and_then(|_| setting(env_vars::PKG_CONFIG));
    let code = match find_real(custom) {
        Some(exe) => {
            let mut cmd = Command::new(&exe);
            if let Some(prefix) = &config.native_prefix {
                for key in [
                    env_vars::PKG_CONFIG_LIBDIR,
                    env_vars::PKG_CONFIG_PATH,
                    env_vars::PKG_CONFIG_SYSROOT_DIR,
                ] {
                    if let Some(value) = setting(key) {
                        cmd.env(key, value);
                    } else if key == env_vars::PKG_CONFIG_LIBDIR {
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
    let lower = env_vars::tool_target_suffix(triple);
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
    let path = std::env::var_os(env_vars::PATH).unwrap_or_default();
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

    #[test]
    fn pkg_config_guard_handles_host_cross_and_user_overrides() {
        let host = "x86_64-unknown-linux-gnu";
        let cross = Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap();
        let host_target = Target::parse(host).unwrap();
        let sysroot = Path::new("/cache/sysroot");
        let wrapper_dir = Path::new("/target/cargo-portable/aarch64-unknown-linux-gnu.2.17");
        let pkg_config = wrapper_dir
            .join(Tool::PkgConfig.exe_name())
            .display()
            .to_string();

        // The host triple still uses a generated glibc sysroot, even when
        // the caller leaves the glibc version at its default.
        for spec in [host, "x86_64-unknown-linux-gnu.2.17"] {
            let target = Target::parse(spec).unwrap();
            assert_eq!(
                env_for_target(host, &target, Some(sysroot), wrapper_dir, None, |_| false),
                vec![
                    (
                        "PKG_CONFIG_SYSROOT_DIR_x86_64_unknown_linux_gnu".into(),
                        "/cache/sysroot".into()
                    ),
                    (
                        "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu".into(),
                        String::new()
                    ),
                    (
                        "PKG_CONFIG_x86_64_unknown_linux_gnu".into(),
                        pkg_config.clone()
                    ),
                ]
            );
        }
        assert_eq!(
            env_for_target(host, &host_target, Some(sysroot), wrapper_dir, None, |k| {
                k == "HOST_PKG_CONFIG_PATH"
            }),
            vec![(
                "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu".into(),
                String::new()
            )]
        );
        assert!(
            env_for_target(host, &host_target, Some(sysroot), wrapper_dir, None, |k| {
                k == "PKG_CONFIG_LIBDIR_x86_64-unknown-linux-gnu"
            })
            .is_empty()
        );
        let mac = Target::parse("aarch64-apple-darwin").unwrap();
        assert!(
            env_for_target(&mac.triple, &mac, Some(sysroot), wrapper_dir, None, |_| {
                false
            })
            .is_empty()
        );

        // Cross builds with a sysroot export SYSROOT_DIR=<sysroot> and LIBDIR="".
        assert_eq!(
            env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |_| false),
            vec![
                (
                    "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu".into(),
                    "/cache/sysroot".into(),
                ),
                (
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new(),
                ),
                (
                    "PKG_CONFIG_aarch64_unknown_linux_gnu".into(),
                    pkg_config.clone()
                ),
            ]
        );

        // Cross builds without a sysroot fall back to the wrapper directory.
        assert_eq!(
            env_for_target(host, &cross, None, wrapper_dir, None, |_| false),
            vec![
                (
                    "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu".into(),
                    wrapper_dir.display().to_string(),
                ),
                (
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new(),
                ),
                (
                    "PKG_CONFIG_aarch64_unknown_linux_gnu".into(),
                    pkg_config.clone()
                ),
            ]
        );

        // PATH adds to the default directories and SYSROOT_DIR only rewrites paths.
        for key in [
            "PKG_CONFIG_PATH_aarch64_unknown_linux_gnu",
            "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu",
            "PKG_CONFIG_PATH",
            "PKG_CONFIG_SYSROOT_DIR",
        ] {
            assert_eq!(
                env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| k == key),
                vec![(
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new()
                )],
                "{key}"
            );
        }
        for key in [
            "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu",
            "TARGET_PKG_CONFIG_LIBDIR",
            "PKG_CONFIG_LIBDIR",
        ] {
            assert!(
                env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| k == key
                    || k == "PKG_CONFIG_PATH")
                .is_empty(),
                "expected {key} to suppress pkg-config guard"
            );
        }

        // An unrelated target's pkg-config var does not suppress this target's guard.
        assert_eq!(
            env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| {
                k == "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_musl"
            })
            .len(),
            3
        );

        // Choosing another pkg-config keeps the guard but not ours.
        for key in [
            "PKG_CONFIG",
            "TARGET_PKG_CONFIG",
            "PKG_CONFIG_aarch64-unknown-linux-gnu",
            "PKG_CONFIG_aarch64_unknown_linux_gnu",
        ] {
            let env = env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| k == key);
            assert_eq!(env.len(), 2, "{key}");
            assert!(
                env.iter()
                    .all(|(k, _)| k.starts_with("PKG_CONFIG_SYSROOT_DIR_")
                        || k.starts_with("PKG_CONFIG_LIBDIR_"))
            );
        }
    }
}
