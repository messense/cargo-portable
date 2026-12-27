//! Subprocess execution and failure diagnostics for clang and `rust-lld`.

use std::io::{Read, Write};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result};
use cross_sysroot::Libc;

use super::CompileSettings;
use crate::wrapper::Config;

pub(super) const MACOS_SDK_HINT: &str = "Set SDKROOT to a full macOS SDK and retry. \
     To download one, run `cargo portable fetch-macos-sdk` and use the path it prints.";

#[doc(hidden)]
pub fn warn_fallback(err: &anyhow::Error, path: &std::path::Path) {
    eprintln!(
        "warning: embedded clang unavailable: {err:#}; falling back to {}",
        path.display()
    );
}

pub(super) fn trace_args<I, S>(program: &std::ffi::OsStr, args: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    if crate::env_vars::is_verbose() {
        let joined = args
            .into_iter()
            .map(|a| a.as_ref().to_owned())
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!(
            "cargo-portable: {} {joined}",
            std::path::Path::new(program).display()
        );
    }
}

pub(super) fn trace_command(cmd: &Command) {
    if crate::env_vars::is_verbose() {
        trace_args(
            cmd.get_program(),
            cmd.get_args().map(|a| a.to_string_lossy()),
        );
    }
}

/// Whether `rust-lld` stderr indicates an LLVM bitcode/LTO incompatibility
/// between clang and rustc's bundled LLVM.
pub(super) fn is_lto_bitcode_error(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("bitcode")
        || stderr.contains("LLVM ERROR:")
        || stderr.contains("Invalid record")
        || stderr.contains("Unknown attribute kind")
        || stderr.contains("Malformed block")
}

fn is_macos_sdk_error(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        if let Some((_, symbol)) = line.split_once("undefined symbol: _") {
            // A framework stub can resolve even if it lacks a particular API.
            return [
                "CF", "kCF", "Sec", "kSec", "SC", "kSC", "IO", "kIO", "FSEvent", "NS", "OBJC_",
                "objc_", "OD", "kOD", "iconv", "CG", "kCG", "CT", "kCT", "Audio", "kAudio", "UT",
            ]
            .iter()
            .any(|prefix| symbol.starts_with(prefix));
        }
        line.contains("framework not found for -framework ")
            || line.ends_with("library not found for -lobjc")
    })
}

/// A static link for a glibc target, which fails first on `-lc`: the
/// sysroot has glibc's shared libraries only.
pub(super) fn is_static_glibc_error(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let line = line.trim_end();
        line.ends_with("unable to find library -lc")
            || line.ends_with("unable to find library -lgcc_eh")
    })
}

/// Recognize framework headers and known gaps in the bundled system headers.
/// Missing project headers like config.h do not call for a different SDK.
pub(super) fn missing_sdk_header(stderr: &str) -> Option<&str> {
    stderr.lines().find_map(|line| {
        // Clang inserts color resets between the severity and the quote.
        let message = line.split_once("fatal error: ")?.1;
        let header = message.split_once('\'')?.1;
        let (header, _) = header.split_once("' file not found")?;
        let (dir, _) = header.split_once('/')?;
        (matches!(header, "sys/syscall.h" | "mach/mach_vm.h")
            || dir.starts_with(|c: char| c.is_ascii_uppercase()))
        .then_some(header)
    })
}

/// Run `cmd`, passing its stderr through once it exits, and return its
/// status with that stderr.
fn run_capturing_stderr(mut cmd: Command) -> Result<(std::process::ExitStatus, Vec<u8>)> {
    let mut child = cmd
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to run {:?}", cmd.get_program()))?;
    let mut stderr = Vec::new();
    if let Some(mut err) = child.stderr.take() {
        err.read_to_end(&mut stderr)?;
    }
    let status = child
        .wait()
        .with_context(|| format!("failed to wait on {:?}", cmd.get_program()))?;
    if !stderr.is_empty() {
        let _ = std::io::stderr().write_all(&stderr);
    }
    Ok((status, stderr))
}

/// With the generated macOS SDK, explain how to get missing SDK headers.
pub(super) fn exec_compile(
    mut cmd: Command,
    config: &CompileSettings<'_>,
    replace_process: bool,
) -> Result<ExitCode> {
    if config.target.libc != Libc::Darwin || config.sdkroot.is_some() {
        return crate::run_child(&mut cmd, replace_process);
    }
    // Clang colors only diagnostics written to a terminal.
    if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        cmd.arg("-fcolor-diagnostics");
    }
    let (status, stderr) = run_capturing_stderr(cmd)?;
    if !status.success()
        && let Some(header) = missing_sdk_header(&String::from_utf8_lossy(&stderr))
    {
        eprintln!(
            "cargo-portable: note: the default macOS SDK does not include {header}. \
             {MACOS_SDK_HINT}"
        );
    }
    Ok(crate::child_exit_code(status.code()))
}

fn archive_symbols<'a>(
    stderr: &'a str,
    archive: &std::path::Path,
    aliases: &[std::path::PathBuf],
) -> std::collections::BTreeSet<&'a str> {
    let mut symbols = std::collections::BTreeSet::new();
    let mut symbol = None;
    for line in stderr.lines() {
        if let Some((_, name)) = line.split_once("undefined symbol: ") {
            symbol = Some(name.trim());
        } else if !line.starts_with(">>>") {
            symbol = None;
        } else if let Some(name) = symbol
            && let Some((_, path)) = line.rsplit_once(" in archive ")
            && (std::path::Path::new(path) == archive
                || aliases
                    .iter()
                    .any(|dir| dir.join("libstdc++.a") == std::path::Path::new(path)))
        {
            symbols.insert(name);
        }
    }
    symbols
}

pub(super) fn exec_lld(
    cmd: Command,
    config: &Config,
    aliases: &[std::path::PathBuf],
) -> Result<ExitCode> {
    let (status, stderr) = run_capturing_stderr(cmd)?;
    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr);
        if let Some(lib) = &config.libstdcxx
            && matches!(config.target.libc, Libc::Glibc(_))
            && let missing = archive_symbols(&stderr, &lib.archive, aliases)
            && !missing.is_empty()
        {
            if let Ok(exports) = cross_sysroot::glibc::newer_exports(&config.target, missing) {
                for (name, version) in exports {
                    eprintln!(
                        "cargo-portable: note: {} references {name}, first exported in the target ABI database at glibc {version}",
                        lib.archive.display()
                    );
                }
            }
            eprintln!(
                "cargo-portable: note: the selected libstdc++.a may require newer glibc symbols. Set CARGO_PORTABLE_GXX to a toolchain built for {} or earlier.",
                config.target
            );
        }
        if is_lto_bitcode_error(&stderr) {
            eprintln!(
                "cargo-portable: note: LTO link failed while reading LLVM bitcode; \
                 ensure clang and rustc use compatible LLVM versions (or disable C/C++ -flto)"
            );
        }
        if config.target.libc == Libc::Darwin && config.sdkroot.is_none() {
            let min = config.target.macos_deployment_target();
            let minimum = min.parse::<cross_sysroot::target::MacosVersion>()?;
            let gated = stderr
                .lines()
                .filter_map(|line| {
                    let (_, symbol) = line.split_once("undefined symbol: ")?;
                    let since = cross_sysroot::MACOS_ADDITIONS
                        .iter()
                        .filter(|(path, _)| path.starts_with("/System/Library/Frameworks/"))
                        .find_map(|(_, rules)| rules.get(symbol))?
                        .parse::<cross_sysroot::target::MacosVersion>()
                        .ok()?;
                    Some((since, symbol))
                })
                .max();
            if let Some((since, symbol)) = gated
                && since > minimum
            {
                eprintln!(
                    "cargo-portable: note: the default macOS SDK provides {symbol} starting at macOS {since}. Use `--target {}.{since}` or avoid the system import, for example by bundling the dependency.",
                    crate::macho::hint_triple(&config.target)
                );
            } else if config
                .sysroot
                .as_ref()
                .is_some_and(|root| root.join(cross_sysroot::DARWIN_WEAK_UTI).is_file())
                && stderr.lines().any(|line| {
                    line.contains("undefined symbol: _UTType")
                        || line.ends_with("undefined symbol: _OBJC_CLASS_$_UTType")
                        || line.ends_with("undefined symbol: _OBJC_METACLASS_$_UTType")
                        || line
                            .ends_with("framework not found for -framework UniformTypeIdentifiers")
                })
            {
                eprintln!(
                    "cargo-portable: note: UniformTypeIdentifiers requires macOS 11.0 or later. \
                    If you can drop support for macOS {min}, use `--target x86_64-apple-darwin.11.0`; \
                    otherwise avoid direct imports from this framework."
                );
            } else if is_macos_sdk_error(&stderr) {
                eprintln!(
                    "cargo-portable: note: the default macOS SDK provides a subset of framework APIs for macOS {min}. \
                     If the API requires a newer macOS release, raise the deployment target. {MACOS_SDK_HINT}"
                );
            }
        }
        if matches!(config.target.libc, Libc::Glibc(_)) && is_static_glibc_error(&stderr) {
            eprintln!(
                "cargo-portable: note: glibc targets link glibc dynamically, and the generated glibc sysroot has no static libc. \
                 For a static binary, build for a musl target such as `{}`, which links statically by default.",
                config.target.triple.replacen("-gnu", "-musl", 1)
            );
        }
    }
    Ok(crate::child_exit_code(status.code()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc_hints_only_cover_newer_exports_referenced_by_the_selected_archive() {
        let target = cross_sysroot::Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap();
        let stderr = "rust-lld: error: undefined symbol: getentropy\n>>> referenced by main.o\n\n\
            rust-lld: error: undefined symbol: arc4random\n>>> referenced by obj in archive other/libstdc++.a\n\n\
            rust-lld: error: undefined symbol: malloc\n>>> referenced by obj in archive gcc 14/libstdc++.a\n\n\
            rust-lld: error: undefined symbol: __libc_single_threaded\n>>> referenced by obj in archive gcc 14/libstdc++.a\n\n\
            rust-lld: error: undefined symbol: __isoc23_strtoul\n>>> referenced by obj in archive cache/stub/libstdc++.a";
        let symbols = archive_symbols(
            stderr,
            std::path::Path::new("gcc 14/libstdc++.a"),
            &["cache/stub".into()],
        );
        let newer = cross_sysroot::glibc::newer_exports(&target, symbols).unwrap();
        assert_eq!(newer.len(), 2);
        assert_eq!(newer["__libc_single_threaded"].to_string(), "2.32");
        assert_eq!(newer["__isoc23_strtoul"].to_string(), "2.38");
    }
}
