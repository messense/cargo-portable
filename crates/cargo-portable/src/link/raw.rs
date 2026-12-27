//! Standalone `ld`: select an LLD driver without building a compiler link line.

use std::ffi::OsString;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::{Bsd, Libc, Target, Toolchain};

use super::{args, darwin, mingw};
use crate::{DriverArgs, apple, cc, ios, run_child};

pub fn run_ld_cli(raw: Vec<OsString>) -> Result<ExitCode> {
    let (spec, args) = parse(raw)?;
    let rust = Toolchain::probe_for_driver()?;
    let mut cmd = command(rust.toolchain(), &spec)?;
    run_child(cmd.args(args), true)
}

// Leave @files, non-UTF-8 paths and linker operands to LLD itself.
fn parse(raw: Vec<OsString>) -> Result<(String, Vec<OsString>)> {
    let mut selected = None;
    let mut args = Vec::new();
    let mut it = raw.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            args.push(arg);
            args.extend(it);
            break;
        }
        let flag = arg.to_str().unwrap_or_default();
        let value = if args::takes_target_value(flag) {
            it.next().and_then(|s| s.into_string().ok())
        } else if let Some(value) = flag
            .strip_prefix("--target=")
            .or_else(|| flag.strip_prefix("-target="))
        {
            Some(value.to_owned())
        } else {
            let n = args::link_operands(flag).max(usize::from(args::takes_linker_value(flag)));
            args.push(arg);
            args.extend(it.by_ref().take(n));
            continue;
        };
        let value = value
            .filter(|s| !s.is_empty() && !s.starts_with('-'))
            .context("--target needs a target")?;
        let spec = cc::canonical(&value)?;
        if let Some(prev) = &selected {
            ensure!(
                prev == &spec,
                "conflicting linker targets `{prev}` and `{spec}`"
            );
        }
        selected = Some(spec);
    }
    Ok((
        selected.unwrap_or_else(|| env!("RELEASE_TARGET").into()),
        args,
    ))
}

fn command(tc: &Toolchain, spec: &str) -> Result<Command> {
    let darwin = |cpu: &str, platform: &str, min: String| {
        let mut cmd = tc.lld("darwin");
        cmd.args([
            "-arch",
            darwin::arch_name(cpu),
            "-platform_version",
            platform,
            &min,
            &min,
        ]);
        cmd
    };
    if matches!(spec, DriverArgs::WASM | "wasm32v1-none") {
        return Ok(tc.lld("wasm"));
    }
    if ios::matches_spec(spec) {
        let t = apple::Target::parse(spec)?;
        return Ok(darwin(
            t.platform.arch(),
            darwin::ios_platform(&t),
            t.version.to_string(),
        ));
    }
    let t = Target::parse(spec)?;
    Ok(match t.libc {
        Libc::Darwin => darwin(t.arch(), "macos", t.macos_deployment_target()),
        Libc::Wasi => tc.lld("wasm"),
        Libc::Msvc => {
            let mut cmd = tc.lld("link");
            cmd.arg(match t.arch() {
                "x86_64" => "/machine:x64",
                "i686" | "i586" => "/machine:x86",
                "aarch64" => "/machine:arm64",
                "arm64ec" => "/machine:arm64ec",
                _ => bail!("unsupported MSVC linker target `{spec}`"),
            });
            cmd
        }
        _ => {
            let mut cmd = tc.lld("gnu");
            if t.libc == Libc::Mingw {
                cmd.args(["-m", mingw::emulation(&t)?]);
            } else {
                let emulation = elf_emulation(&t)
                    .with_context(|| format!("rust-lld has no GNU emulation for `{t}`"))?;
                cmd.arg("-m");
                if matches!(t.libc, Libc::Bsd(Bsd::FreeBsd, ..)) {
                    cmd.arg(format!("{emulation}_fbsd"));
                } else {
                    cmd.arg(emulation);
                }
            }
            cmd
        }
    })
}

pub(super) fn elf_emulation(t: &Target) -> Option<&'static str> {
    Some(match t.arch_family() {
        "x86_64" if t.is_64_bit() => "elf_x86_64",
        "x86_64" => "elf32_x86_64",
        "x86" => "elf_i386",
        "aarch64" if t.arch() == "aarch64_be" => "aarch64linuxb",
        "aarch64" => "aarch64linux",
        "hexagon" => "hexagonelf",
        "loongarch64" => "elf64loongarch",
        "arm" if t.arch() == "armeb" => "armelfb_linux_eabi",
        "arm" => "armelf_linux_eabi",
        "riscv32" => "elf32lriscv",
        "riscv64" => "elf64lriscv",
        "mips" if t.arch().ends_with("el") => "elf32ltsmip",
        "mips" => "elf32btsmip",
        "mips64" if t.arch().ends_with("el") => "elf64ltsmip",
        "mips64" => "elf64btsmip",
        "powerpc" => "elf32ppc",
        "powerpc64" if t.arch() == "powerpc64le" => "elf64lppc",
        "powerpc64" => "elf64ppc",
        "s390x" => "elf64_s390",
        "sparc64" => "elf64_sparc",
        _ => return None,
    })
}
