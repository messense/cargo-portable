//! `cargo portable env`: print shell or JSON environment setup for plain Cargo.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use cargo_portable::{Setup, Target, Toolchain, cross_sysroot, env_vars};

use super::cargo::{cargo_dirs, has_sysroot, profiler_flag, target_prefix};
use crate::cargo_config::{self, CargoConfig};
use crate::cli::{EnvFormat, Shell};

pub(crate) fn run(
    targets: Vec<Target>,
    native_prefix: Option<PathBuf>,
    format: EnvFormat,
    cmake: bool,
    bindgen: bool,
    manifest_path: Option<PathBuf>,
    config: &CargoConfig,
) -> Result<ExitCode> {
    if cmake
        && targets
            .iter()
            .any(|t| matches!(t.libc, cross_sysroot::Libc::Android(_)))
    {
        bail!("Android does not support env --cmake; use the NDK's CMake toolchain");
    }
    let loaded;
    let config = if config.has_layers() {
        config
    } else {
        loaded = CargoConfig::current()?;
        &loaded
    };
    let (tc, clang) =
        Setup::detect_with_probe(&targets, Toolchain::probe_compiler(config.rustc()?)?)?;
    let (root, _) = cargo_dirs(
        &tc,
        clang.as_ref(),
        manifest_path.as_deref(),
        true,
        None,
        &[],
    )?;
    let s = Setup::prepare_resolved(&tc, &targets, &root, native_prefix.as_deref(), clang)?;
    let mut vars = s.env_vars();
    profiler_env(&tc, &targets, config, &mut vars)?;
    if env_vars::parse_flag(std::env::var_os(env_vars::CARGO_NET_OFFLINE).as_deref()) {
        vars.push((env_vars::CARGO_NET_OFFLINE.into(), "true".into()));
    }
    if cmake {
        vars.extend(s.cmake_env.iter().cloned());
    }
    if bindgen {
        vars.extend(s.bindgen_env()?);
    }
    let EnvFormat::Shell(shell) = format else {
        let env: std::collections::BTreeMap<_, _> =
            vars.into_iter().filter(|(k, _)| k != "PATH").collect();
        let output = serde_json::json!({
            "env": env,
            "path_prepend": serde_json::to_value(&s.path_prepend)?,
            "path_append": serde_json::to_value(&s.path_append)?,
        });
        println!("{output}");
        return Ok(ExitCode::SUCCESS);
    };
    let sep = if cfg!(windows) { ';' } else { ':' };
    for (k, v) in vars {
        // PATH holds this process's PATH plus our directories. Print only the
        // additions against the shell's own PATH, so eval-ing the output never
        // replaces the PATH of the shell that runs it.
        if k == "PATH" {
            for line in format_path_lines(shell, sep, &s.path_prepend, &s.path_append) {
                println!("{line}");
            }
            continue;
        }
        match shell {
            Shell::Fish => println!("set -gx {k} {};", sh_quote(&v)),
            Shell::Powershell => println!(
                "$env:{k} = \"{}\"",
                v.replace('`', "``")
                    .replace('"', "`\"")
                    .replace('$', "`$")
                    .replace('\x1f', "`u{1f}")
            ),
            Shell::Sh => println!("export {k}={}", sh_quote(&v)),
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Add the profile runtime to the rustflags that instrument a target. Cargo
/// merges target variables with configured rustflags, but `RUSTFLAGS`
/// replaces them, so extend whichever applies.
fn profiler_env(
    tc: &Toolchain,
    targets: &[Target],
    config: &CargoConfig,
    vars: &mut Vec<(String, String)>,
) -> Result<()> {
    let mut global = cargo_config::global_flags("RUSTFLAGS");
    let mut extended = false;
    for t in targets {
        let prefix = target_prefix(&t.triple);
        let key = format!("{prefix}_RUSTFLAGS");
        let cfgs = config.matching_cfgs(&tc.rustc, &t.triple, &["rustflags"])?;
        let flags = config.user_flags(&t.triple, &cfgs, &prefix, "rustflags");
        let set = vars.iter().position(|(k, _)| *k == key);
        let sysroot = set.map(|i| vars[i].1.as_str());
        let Some(runtime) = profiler_flag(tc, t, sysroot, &[], &flags.effective.flags)? else {
            continue;
        };
        if let Some(global) = &mut global {
            global.flags.push(runtime);
            extended = true;
        } else {
            let mut export = flags.into_target_env();
            if let Some(i) = set
                && !has_sysroot(&export)
            {
                export.flags.push(vars[i].1.clone());
            }
            export.flags.push(runtime);
            let value = export.encode_space_separated()?;
            if let Some(i) = set {
                vars[i].1 = value;
            } else {
                vars.push((key, value));
            }
        }
    }
    if let Some(global) = global.filter(|_| extended) {
        if std::env::var_os(env_vars::CARGO_ENCODED_RUSTFLAGS).is_some() {
            vars.push((env_vars::CARGO_ENCODED_RUSTFLAGS.into(), global.encode()?));
        } else {
            vars.push(("RUSTFLAGS".into(), global.encode_space_separated()?));
        }
    }
    Ok(())
}

fn format_path_lines(
    shell: Shell,
    sep: char,
    prepend: &[PathBuf],
    append: &[PathBuf],
) -> Vec<String> {
    let ps_escape = |s: &str| s.replace('`', "``").replace('"', "`\"").replace('$', "`$");
    let mut lines = Vec::with_capacity(prepend.len() + append.len());
    for dir in prepend.iter().rev() {
        let dir = dir.to_string_lossy();
        let line = match shell {
            Shell::Fish => format!("set -gx PATH {} $PATH;", sh_quote(&dir)),
            Shell::Powershell => format!("$env:PATH = \"{}{sep}\" + $env:PATH", ps_escape(&dir)),
            Shell::Sh => format!("export PATH={}\"$PATH\"", sh_quote(&format!("{dir}{sep}"))),
        };
        lines.push(line);
    }
    for dir in append {
        let dir = dir.to_string_lossy();
        let line = match shell {
            Shell::Fish => format!("set -gx PATH $PATH {};", sh_quote(&dir)),
            Shell::Powershell => format!("$env:PATH = $env:PATH + \"{sep}{}\"", ps_escape(&dir)),
            Shell::Sh => format!("export PATH=\"$PATH\"{}", sh_quote(&format!("{sep}{dir}"))),
        };
        lines.push(line);
    }
    lines
}

fn sh_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./=:+,@".contains(c))
    {
        s.to_string()
    } else if s.contains('\x1f') {
        // POSIX shells cannot write \x1f literally in a readable way.
        format!(
            "\"$(printf '{}')\"",
            s.replace('\\', "\\\\")
                .replace('\'', "'\\''")
                .replace('%', "%%")
                .replace('\x1f', "\\037")
        )
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sh_quote_quotes_empty_string() {
        assert_eq!(sh_quote(""), "''");
        assert_eq!(sh_quote("/usr/bin/cc"), "/usr/bin/cc");
        assert_eq!(sh_quote("a b"), "'a b'");
    }

    #[test]
    fn format_path_lines_prepends_in_order_and_appends_for_all_shells() {
        let prepend = vec![
            PathBuf::from("/first with space/bin"),
            PathBuf::from("/second/bin"),
        ];
        let append = vec![PathBuf::from("/fallback/bin")];

        assert_eq!(
            format_path_lines(Shell::Sh, ':', &prepend, &append),
            vec![
                "export PATH=/second/bin:\"$PATH\"",
                "export PATH='/first with space/bin:'\"$PATH\"",
                "export PATH=\"$PATH\":/fallback/bin",
            ]
        );
        assert_eq!(
            format_path_lines(Shell::Fish, ':', &prepend, &append),
            vec![
                "set -gx PATH /second/bin $PATH;",
                "set -gx PATH '/first with space/bin' $PATH;",
                "set -gx PATH $PATH /fallback/bin;",
            ]
        );
        assert_eq!(
            format_path_lines(Shell::Powershell, ';', &prepend, &append),
            vec![
                "$env:PATH = \"/second/bin;\" + $env:PATH",
                "$env:PATH = \"/first with space/bin;\" + $env:PATH",
                "$env:PATH = $env:PATH + \";/fallback/bin\"",
            ]
        );
    }
}
