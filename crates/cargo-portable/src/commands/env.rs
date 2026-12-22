//! `cargo portable env`: print shell or JSON environment setup for plain Cargo.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use cargo_portable::{Setup, Target, Toolchain, cross_sysroot, env_vars};

use super::cargo::{cargo_dirs, has_sysroot, multi_target_sysroot, profiler_flag, target_prefix};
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
    super::cargo::preflight_linkers(&tc, &targets, config)?;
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
    rustflags_env(&tc, &targets, config, &mut vars)?;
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
            Shell::Fish => println!("set -gx {k} {};", fish_quote(&v)),
            Shell::Powershell => println!("$env:{k} = \"{}\"", ps_escape(&v)),
            Shell::Sh => println!("export {k}={}", sh_quote(&v)),
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Cargo splits target variables on spaces. Only encoded global flags can
/// carry a path with spaces when we can't pass `--config` to Cargo ourselves.
fn rustflags_env(
    tc: &Toolchain,
    targets: &[Target],
    config: &CargoConfig,
    vars: &mut Vec<(String, String)>,
) -> Result<()> {
    let mut exports = Vec::new();
    let mut runtimes = Vec::new();
    let mut common = None;
    let mut differ = false;
    let mut encoded = cargo_config::global_flags("RUSTFLAGS").is_some();
    for t in targets {
        let prefix = target_prefix(&t.triple);
        let key = format!("{prefix}_RUSTFLAGS");
        let cfgs = config.matching_cfgs(&tc.rustc, &t.triple, &["rustflags"])?;
        let flags = config.user_flags(&t.triple, &cfgs, &prefix, "rustflags");
        let sysroot = vars
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str());
        let runtime = profiler_flag(tc, t, sysroot, &[], &flags.effective.flags)?;
        differ |=
            common.get_or_insert_with(|| flags.effective.clone()).flags != flags.effective.flags;
        if runtime.is_none() && sysroot.is_none() {
            continue;
        }
        let needs_root = !has_sysroot(&flags.effective);
        let mut export = flags.into_target_env();
        if needs_root && let Some(root) = sysroot {
            export.flags.push(root.to_owned());
        }
        export.flags.extend(runtime.clone());
        runtimes.extend(runtime);
        if let Ok(value) = export.encode_space_separated() {
            exports.push((key, value));
        } else {
            encoded = true;
        }
    }
    let source =
        |(k, _): &(String, String)| k.starts_with("CARGO_TARGET_") && k.ends_with("_RUSTFLAGS");
    if encoded && (vars.iter().any(source) || !runtimes.is_empty()) {
        if differ {
            bail!(
                "cannot export different target rustflags with spaces; run env separately for each target"
            );
        }
        let mut flags = common.unwrap();
        if !has_sysroot(&flags) {
            if targets.len() == 1 {
                flags
                    .flags
                    .extend(vars.iter().find(|v| source(v)).map(|(_, v)| v.clone()));
            } else if let Some(root) = multi_target_sysroot(tc, targets, vars)? {
                flags.flags.push(format!("--sysroot={}", root.display()));
            }
        }
        flags.flags.extend(runtimes);
        exports = vec![(env_vars::CARGO_ENCODED_RUSTFLAGS.into(), flags.encode()?)];
    }
    vars.retain(|v| !source(v));
    vars.extend(exports);
    Ok(())
}

fn format_path_lines(
    shell: Shell,
    sep: char,
    prepend: &[PathBuf],
    append: &[PathBuf],
) -> Vec<String> {
    let mut lines = Vec::with_capacity(prepend.len() + append.len());
    for dir in prepend.iter().rev() {
        let dir = dir.to_string_lossy();
        let line = match shell {
            Shell::Fish => format!("set -gx PATH {} $PATH;", fish_quote(&dir)),
            Shell::Powershell => format!("$env:PATH = \"{}{sep}\" + $env:PATH", ps_escape(&dir)),
            Shell::Sh => format!("export PATH={}\"$PATH\"", sh_quote(&format!("{dir}{sep}"))),
        };
        lines.push(line);
    }
    for dir in append {
        let dir = dir.to_string_lossy();
        let line = match shell {
            Shell::Fish => format!("set -gx PATH $PATH {};", fish_quote(&dir)),
            Shell::Powershell => format!("$env:PATH = $env:PATH + \"{sep}{}\"", ps_escape(&dir)),
            Shell::Sh => format!("export PATH=\"$PATH\"{}", sh_quote(&format!("{sep}{dir}"))),
        };
        lines.push(line);
    }
    lines
}

fn ps_escape(s: &str) -> String {
    s.replace('`', "``")
        .replace('"', "`\"")
        .replace('$', "`$")
        // Windows PowerShell 5.1 predates Unicode escape sequences.
        .replace('\x1f', "$([char]0x1f)")
}

fn fish_quote(s: &str) -> String {
    // Fish interprets escaped backslashes even inside single quotes.
    single_quote(&s.replace('\\', "\\\\"), "'\\x1f'")
}

fn sh_quote(s: &str) -> String {
    single_quote(s, "'\"$(printf '\\037')\"'")
}

fn single_quote(s: &str, separator: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./=:+,@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''").replace('\x1f', separator))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn powershell_only_interpolates_the_separator() {
        assert_eq!(
            ps_escape("--cfg\x1f$(value)"),
            "--cfg$([char]0x1f)`$(value)"
        );
    }

    #[test]
    #[cfg(unix)]
    fn shell_flags_round_trip() {
        let flags = "-Cinstrument-coverage\x1f-Lall=it's 100% \\here\\\\";
        for (shell, quoted) in [("sh", sh_quote(flags)), ("fish", fish_quote(flags))] {
            let result = std::process::Command::new(shell)
                .args(["-c", &format!("printf '%s' {quoted}")])
                .output();
            if shell == "fish"
                && matches!(&result, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            let out = result.unwrap();
            assert!(out.status.success(), "{out:?}");
            assert_eq!(out.stdout, flags.as_bytes(), "{shell}");
        }
    }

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
