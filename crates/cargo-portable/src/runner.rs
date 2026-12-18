//! Supply a target runner to Cargo, which owns executable selection and argv.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use cross_sysroot::{Libc, Target, glibc, musl};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Runner {
    program: &'static str,
    runtime: Option<PathBuf>,
}

impl Runner {
    pub(super) fn new(name: &str, targets: &[Target], runtime: Option<PathBuf>) -> Result<Self> {
        let [target] = targets else {
            bail!("--runner requires exactly one target");
        };
        if runtime.is_some() && name != "qemu" {
            bail!("--runtime requires --runner qemu");
        }
        let program = match (name, target.libc) {
            ("wine", Libc::Mingw | Libc::Msvc) => "wine",
            ("wasmtime", Libc::Wasi) => "wasmtime",
            ("qemu", Libc::Glibc(_) | Libc::Musl) => match target.arch() {
                "x86_64" if !target.triple.ends_with("gnux32") => "qemu-x86_64",
                "i586" | "i686" => "qemu-i386",
                "aarch64" => "qemu-aarch64",
                "aarch64_be" => "qemu-aarch64_be",
                "mips" | "mipsisa32r6" => "qemu-mips",
                "mipsel" | "mipsisa32r6el" => "qemu-mipsel",
                "mips64" | "mipsisa64r6" => "qemu-mips64",
                "mips64el" | "mipsisa64r6el" => "qemu-mips64el",
                "riscv32gc" => "qemu-riscv32",
                "arm" | "armv5te" | "armv7" | "thumbv7neon" => "qemu-arm",
                "powerpc" => "qemu-ppc",
                "powerpc64le" => "qemu-ppc64le",
                "powerpc64" => "qemu-ppc64",
                "s390x" => "qemu-s390x",
                "riscv64gc" | "riscv64a23" => "qemu-riscv64",
                "loongarch64" => "qemu-loongarch64",
                _ => bail!("no QEMU runner for `{}`", target.triple),
            },
            ("wine" | "wasmtime" | "qemu", _) => {
                bail!("--runner {name} does not support `{}`", target.triple)
            }
            _ => bail!("unknown --runner `{name}` (expected qemu, wine, or wasmtime)"),
        };
        Ok(Self { program, runtime })
    }

    pub(super) fn apply(
        self,
        cargo: &mut Command,
        target: &Target,
        args: &[OsString],
    ) -> Result<()> {
        let triple = &target.triple;
        if cargo_config2::Config::load()?
            .runner(triple.as_str())?
            .is_some()
            || config_runner(args, triple)?
        {
            return Ok(());
        }
        if let Some(root) = self.runtime {
            let root = std::path::absolute(root)?;
            let interpreter = match target.libc {
                Libc::Glibc(_) => glibc::ldso(target)?.to_owned(),
                Libc::Musl => musl::ldso(target)?,
                _ => unreachable!(),
            };
            let loader = root.join(interpreter.trim_start_matches('/'));
            if !loader.is_file() {
                bail!(
                    "--runtime needs the target loader at {}; generated link stubs cannot run programs",
                    loader.display()
                );
            }
            // Equivalent to qemu -L, without Cargo splitting a path at spaces.
            cargo.env("QEMU_LD_PREFIX", root);
        } else if target.glibc().is_some() {
            bail!(
                "--runner qemu for `{triple}` requires --runtime <root> with a real Linux loader and libraries; generated link stubs cannot run programs"
            );
        }
        let key = triple.to_ascii_uppercase().replace(['-', '.'], "_");
        cargo.env(format!("CARGO_TARGET_{key}_RUNNER"), self.program);
        Ok(())
    }
}

// cargo-config2 reads Cargo's environment and discovered files, but not
// --config. Leave explicit cfg runners to Cargo to resolve as well.
fn config_runner(args: &[OsString], triple: &str) -> Result<bool> {
    let mut args = args.iter().take_while(|a| *a != "--");
    while let Some(arg) = args.next() {
        let value = if arg == "--config" {
            args.next().context("--config needs a value")?.as_os_str()
        } else if let Some(value) = super::strip_os_prefix(arg, "--config=") {
            value
        } else {
            continue;
        };
        let config = if Path::new(value).is_file() {
            cargo_config2::de::Config::load_file(value)?
        } else {
            toml::from_str(value.to_str().context("non-UTF-8 --config")?)?
        };
        if config
            .target
            .iter()
            .any(|(key, t)| (key == triple || key.starts_with("cfg(")) && t.runner.is_some())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_runner_by_target() {
        for (spec, name, program) in [
            ("armv7-unknown-linux-musleabihf", "qemu", "qemu-arm"),
            ("i686-unknown-linux-gnu", "qemu", "qemu-i386"),
            ("powerpc-unknown-linux-gnu", "qemu", "qemu-ppc"),
            ("powerpc64le-unknown-linux-gnu", "qemu", "qemu-ppc64le"),
            ("powerpc64-unknown-linux-musl", "qemu", "qemu-ppc64"),
            ("riscv64gc-unknown-linux-gnu", "qemu", "qemu-riscv64"),
            ("riscv64a23-unknown-linux-gnu", "qemu", "qemu-riscv64"),
            ("x86_64-pc-windows-gnu", "wine", "wine"),
            ("wasm32-wasip2", "wasmtime", "wasmtime"),
        ] {
            let runner = Runner::new(name, &[Target::parse(spec).unwrap()], None).unwrap();
            assert_eq!(runner.program, program);
        }
    }
}
