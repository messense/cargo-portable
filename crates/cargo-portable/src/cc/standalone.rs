//! Standalone command-line compatibility. Generated wrappers already have a
//! pinned target and must never reinterpret the build system's target flags.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::Target;

use super::args;
use crate::link;

fn native_target() -> String {
    let build = env!("RELEASE_TARGET");
    if !cfg!(all(
        target_os = "linux",
        target_env = "musl",
        target_feature = "crt-static"
    )) {
        return build.into();
    }
    host_gnu_target(build, |loader| match std::fs::metadata(loader) {
        Ok(meta) if meta.is_file() => Some(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        _ => None,
    })
    .unwrap_or_else(|| build.into())
}

// A static release runs on either libc. A GNU loader alone is not sufficient
// evidence if musl is also present (e.g. Alpine with gcompat).
fn host_gnu_target(build: &str, loader: impl Fn(&str) -> Option<bool>) -> Option<String> {
    let (arch, abi) = build.split_once("-unknown-linux-musl")?;
    let musl = Target::parse(build).ok()?;
    if loader(&cross_sysroot::musl::ldso(&musl).ok()?)? {
        return None;
    }
    let gnu = Target::parse(&format!("{arch}-unknown-linux-gnu{abi}")).ok()?;
    loader(cross_sysroot::glibc::ldso(&gnu).ok()?)?.then_some(gnu.triple)
}

#[derive(Debug, PartialEq, Eq, Default)]
pub struct DriverArgs {
    pub offline: bool,
    pub native_prefix: Option<PathBuf>,
    pub args: Vec<String>,
}

impl DriverArgs {
    pub fn parse(raw: Vec<OsString>) -> Result<(String, Self)> {
        // The target may itself be inside a response file. Preserve Darwin
        // dyld tokens until we know the target and never read a pipe twice.
        let args = link::expand_args(raw, true)?;
        let mut driver = Self::default();
        let mut selected: Option<String> = None;
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            if arg == "--" {
                driver.args.push(arg);
                driver.args.extend(it);
                break;
            } else if arg == "--offline" {
                driver.offline = true;
            } else if arg == "--native-prefix" || arg.starts_with("--native-prefix=") {
                let value = arg
                    .strip_prefix("--native-prefix=")
                    .map(str::to_owned)
                    .or_else(|| it.next())
                    .filter(|s| !s.is_empty() && !s.starts_with("--"))
                    .context("--native-prefix needs a directory")?;
                ensure!(
                    driver.native_prefix.replace(value.into()).is_none(),
                    "pass --native-prefix only once"
                );
            } else if link::takes_target_value(&arg) || arg.starts_with("--target=") {
                let value = arg
                    .strip_prefix("--target=")
                    .map(str::to_owned)
                    .or_else(|| it.next())
                    .filter(|s| !s.is_empty() && !s.starts_with('-'))
                    .context("--target needs a target")?;
                // `canonical` is also used by archive commands, which keep
                // the executable's own ABI for `native`.
                let spec = if value == "native" {
                    native_target()
                } else {
                    canonical(&value)?
                };
                if let Some(prev) = &selected {
                    // An unversioned Android triple needs its partner's API
                    // level before Target::parse can accept it.
                    fn base(s: &str) -> &str {
                        let arch = s.split('-').next().unwrap();
                        s[arch.len()..]
                            .find('.')
                            .map_or(s, |i| &s[..arch.len() + i])
                    }
                    // cc-rs appends LLVM's unversioned ARM spelling for these
                    // ARMv7 targets. Keep the driver's CPU and deployment pin.
                    if prev == &spec
                        || base(prev) == spec
                        || matches!(
                            (base(prev), spec.as_str()),
                            (
                                "armv7-unknown-linux-gnueabihf",
                                "arm-unknown-linux-gnueabihf"
                            ) | (
                                "armv7-unknown-linux-musleabihf",
                                "arm-unknown-linux-musleabihf"
                            )
                        )
                    {
                        continue;
                    }
                    let compatible = if base(&spec) == prev {
                        true
                    } else if crate::ios::matches_spec(prev) || crate::ios::matches_spec(&spec) {
                        base(prev) == base(&spec)
                            && crate::ios::Target::parse(prev)? == crate::ios::Target::parse(&spec)?
                    } else {
                        Target::parse(prev)? == Target::parse(&spec)?
                    };
                    if !compatible {
                        bail!("conflicting deployment targets `{prev}` and `{spec}`");
                    }
                }
                selected = Some(spec);
            } else {
                let n = args::operands(&arg);
                driver.args.push(arg);
                driver.args.extend(it.by_ref().take(n));
            }
        }
        Ok((selected.unwrap_or_else(native_target), driver))
    }

    pub fn run(mut self, target: &Target, cxx: bool) -> Result<ExitCode> {
        self.normalize_cpu(target.arch());
        super::standalone(
            None,
            target,
            self.args,
            cxx,
            self.native_prefix.as_deref(),
            true,
        )
    }

    pub(super) fn normalize_cpu(&mut self, arch: &str) {
        args::end_options(&mut self.args);
        args::retain_flags(&mut self.args, |arg| {
            if arg == "-mcpu=baseline" {
                return false;
            }
            if arch == "x86_64" {
                if let Some(v @ ("2" | "3" | "4")) = arg.strip_prefix("-mcpu=x86_64_v") {
                    *arg = format!("-march=x86-64-v{v}");
                } else if arg == "-mcpu=x86_64" {
                    *arg = "-march=x86-64".into();
                }
            }
            true
        });
    }
}

/// Reject unsupported runtime requests before downloading or compiling musl.
pub(super) fn check_hexagon_link(target: &Target, inputs: &[String], cxx: bool) -> Result<()> {
    ensure!(
        !cxx && !args::requests_libcxx(inputs, target)
            && !link::requested_libraries(inputs)
                .any(|lib| matches!(lib, "stdc++" | ":libstdc++.a" | "gcc_s" | "unwind")),
        "Hexagon musl supports standalone C links only, without a C++ runtime or unwinder"
    );
    for (arg, value) in link::options(inputs) {
        ensure!(
            !arg.starts_with('@') && !value.is_some_and(|v| v.starts_with('@')),
            "Hexagon musl cannot inspect linker response files; pass flags directly to cc"
        );
        let Some(flag) = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')) else {
            continue;
        };
        ensure!(
            !matches!(
                flag,
                "shared"
                    | "Bshareable"
                    | "pie"
                    | "pic-executable"
                    | "static-pie"
                    | "dynamic"
                    | "Bdynamic"
                    | "call_shared"
                    | "dy"
                    | "dynamic-linker"
            ) && !flag.starts_with("dynamic-linker="),
            "Hexagon musl supports only static non-PIE executables, not `{arg}`"
        );
    }
    Ok(())
}

pub(crate) fn canonical(spec: &str) -> Result<String> {
    match spec {
        "native" => return Ok(env!("RELEASE_TARGET").into()),
        "wasm32-freestanding" => return Ok(DriverArgs::WASM.into()),
        "wasm32-wasi" | "wasm32-wasi-musl" => return Ok("wasm32-wasip1".into()),
        "hexagon-linux-musl" => return Ok(cross_sysroot::musl::HEXAGON.into()),
        _ => {}
    }
    let Some((original, rest)) = spec.split_once('-') else {
        return Ok(spec.into());
    };
    let arch = match original {
        "arm64" => "aarch64",
        "x86" => "i686",
        "armv7a" => "armv7",
        "riscv64" if rest.starts_with("linux-gnu") || rest.starts_with("linux-musl") => "riscv64gc",
        "riscv32" if rest.starts_with("linux-gnu") || rest.starts_with("linux-musl") => "riscv32gc",
        a => a,
    };
    let rest = rest
        .strip_prefix("unknown-linux-android")
        .map_or_else(|| rest.to_owned(), |s| format!("linux-android{s}"));
    for abi in ["linux-androideabi", "linux-android"] {
        if rest == abi || rest.starts_with(&format!("{abi}.")) {
            return Ok(format!("{arch}-{rest}"));
        }
        if let Some(api) = rest.strip_prefix(abi)
            && !api.is_empty()
            && api.bytes().all(|b| b.is_ascii_digit())
        {
            return Ok(format!("{arch}-{abi}.{api}"));
        }
    }
    let rest = match rest.as_str() {
        // Zig's short spelling selects UCRT. Keep MinGW prefixes and full
        // Rust triples on their existing runtimes.
        "windows-gnu" => "windows-gnullvm",
        "w64-mingw32" => "windows-gnu",
        "macos-none" => "macos",
        other => other,
    };
    let normalized = if let Some(ios) = rest
        .strip_prefix("apple-")
        .unwrap_or(rest)
        .strip_prefix("ios")
    {
        let (sim, version) = if let Some(v) = ios.strip_suffix("-simulator") {
            (true, v)
        } else if let Some(v) = ios.strip_prefix("-sim") {
            (true, v)
        } else {
            (false, ios)
        };
        let suffix = if sim && arch != "x86_64" { "-sim" } else { "" };
        let sep = if version.starts_with(|c: char| c.is_ascii_digit()) {
            "."
        } else {
            ""
        };
        format!("{arch}-apple-ios{suffix}{sep}{version}")
    } else if let Some(version) = rest
        .strip_prefix("apple-macosx")
        .or_else(|| rest.strip_prefix("apple-macos"))
        .or_else(|| rest.strip_prefix("macos"))
    {
        let version = version.strip_prefix('.').unwrap_or(version);
        if version.is_empty() {
            format!("{arch}-apple-darwin")
        } else {
            format!("{arch}-apple-darwin.{version}")
        }
    } else if rest.starts_with("linux-gnu")
        || rest.starts_with("linux-musl")
        || matches!(
            rest.split('.').next(),
            Some("linux-ohos" | "freebsd" | "netbsd" | "openbsd")
        )
    {
        format!("{arch}-unknown-{rest}")
    } else if let Some(abi) = rest
        .strip_prefix("windows-")
        .or_else(|| rest.strip_prefix("w64-windows-"))
    {
        let abi = if arch == "aarch64" && abi == "gnu" {
            "gnullvm"
        } else {
            abi
        };
        format!("{arch}-pc-windows-{abi}")
    } else if arch != original {
        format!("{arch}-{rest}")
    } else {
        return Ok(spec.into());
    };
    if crate::ios::matches_spec(&normalized) {
        return Ok(normalized);
    }
    let target = Target::parse(&normalized)?;
    ensure!(
        Target::supported_triples().any(|t| t == target.triple),
        "unsupported target alias `{spec}`"
    );
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_requires_only_the_matching_gnu_loader() {
        let build = "x86_64-unknown-linux-musl";
        for (musl, gnu) in [
            (Some(false), Some(false)),
            (Some(true), Some(false)),
            (Some(true), Some(true)),
            (None, Some(true)),
            (Some(false), None),
            (Some(false), Some(true)),
        ] {
            let found = host_gnu_target(build, |path| match path {
                "/lib/ld-musl-x86_64.so.1" => musl,
                "/lib64/ld-linux-x86-64.so.2" => gnu,
                _ => panic!("unexpected loader {path}"),
            });
            assert_eq!(
                found.as_deref(),
                (musl == Some(false) && gnu == Some(true)).then_some("x86_64-unknown-linux-gnu")
            );
        }
    }

    #[test]
    fn native_preserves_architecture_and_abi() {
        let glibc = |path: &str| Some(!path.contains("ld-musl-"));
        for arch in [
            "aarch64",
            "armv7",
            "i686",
            "loongarch64",
            "powerpc64le",
            "riscv64gc",
        ] {
            let abi = if arch == "armv7" { "eabihf" } else { "" };
            assert_eq!(
                host_gnu_target(&format!("{arch}-unknown-linux-musl{abi}"), glibc),
                Some(format!("{arch}-unknown-linux-gnu{abi}"))
            );
        }
        assert_eq!(host_gnu_target("hexagon-unknown-linux-musl", glibc), None);
        assert_eq!(canonical("native").unwrap(), env!("RELEASE_TARGET"));
    }
}
