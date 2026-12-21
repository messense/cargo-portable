//! Single-target Rust builds without cargo-portable's native wrappers.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Toolchain, env_vars};
use cross_sysroot::toolchain::which;

use super::cargo;
use crate::cargo_config::CargoConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Target {
    pub triple: &'static str,
    sdk: Sdk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sdk {
    Fortanix,
    OpenHarmony(&'static str),
    Fuchsia(&'static str),
    Redox,
    Emscripten,
}

pub(crate) const TARGETS: [Target; 8] = [
    Target {
        triple: "x86_64-fortanix-unknown-sgx",
        sdk: Sdk::Fortanix,
    },
    Target {
        triple: "aarch64-unknown-linux-ohos",
        sdk: Sdk::OpenHarmony("aarch64-linux-ohos"),
    },
    Target {
        triple: "armv7-unknown-linux-ohos",
        sdk: Sdk::OpenHarmony("arm-linux-ohos"),
    },
    Target {
        triple: "x86_64-unknown-linux-ohos",
        sdk: Sdk::OpenHarmony("x86_64-linux-ohos"),
    },
    Target {
        triple: "aarch64-unknown-fuchsia",
        sdk: Sdk::Fuchsia("arm64"),
    },
    Target {
        triple: "x86_64-unknown-fuchsia",
        sdk: Sdk::Fuchsia("x64"),
    },
    Target {
        triple: "x86_64-unknown-redox",
        sdk: Sdk::Redox,
    },
    Target {
        triple: "wasm32-unknown-emscripten",
        sdk: Sdk::Emscripten,
    },
];

pub(crate) fn find(triple: &str) -> Option<Target> {
    TARGETS.into_iter().find(|t| t.triple == triple)
}

impl Target {
    pub fn requirement(self) -> &'static str {
        match self.sdk {
            Sdk::Fortanix => "enclave ELF",
            Sdk::OpenHarmony(_) => env_vars::OHOS_NDK_HOME,
            Sdk::Fuchsia(_) => env_vars::FUCHSIA_SDK,
            Sdk::Redox => env_vars::REDOX_TOOLCHAIN,
            Sdk::Emscripten => "emcc on PATH",
        }
    }

    pub fn build(self, args: &[OsString], config: &CargoConfig) -> Result<ExitCode> {
        let triple = self.triple;
        let mut flags = self
            .link_flags()
            .with_context(|| format!("{triple} requires {}", self.requirement()))?;
        let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
        tc.prepare_std(triple)?;
        let mut cmd = Command::new(cargo::cargo());
        cmd.args(["build", "--target", triple]).args(args);
        if !flags.is_empty() {
            // With one explicit target Cargo keeps encoded flags off host builds.
            let cfgs = config.matching_cfgs(&tc.rustc, triple, &["rustflags"])?;
            let user = config.user_flags(triple, &cfgs, &cargo::target_prefix(triple), "rustflags");
            flags.extend(user.effective.flags);
            cmd.env(
                env_vars::CARGO_ENCODED_RUSTFLAGS,
                cargo_config2::Flags::from(flags).encode()?,
            );
        }
        let status = cmd.status().context("failed to run cargo")?;
        Ok(cargo_portable::child_exit_code(status.code()))
    }

    fn link_flags(self) -> Result<Vec<String>> {
        let root = || -> Result<PathBuf> {
            let var = self.requirement();
            let path = std::env::var_os(var)
                .filter(|v| !v.is_empty())
                .with_context(|| format!("set {var} to the local SDK directory"))?;
            Ok(std::path::absolute(path)?)
        };
        match self.sdk {
            Sdk::Fortanix => Ok(vec![]),
            Sdk::Emscripten => {
                let name = if cfg!(windows) { "emcc.bat" } else { "emcc" };
                let emcc = which(name).context("activate emsdk before building")?;
                Ok(vec![format!(
                    "-Clinker={}",
                    std::path::absolute(emcc)?.display()
                )])
            }
            Sdk::Fuchsia(arch) => {
                let dir = root()?.join("arch").join(arch);
                let lib = dir.join("lib");
                let sys = dir.join("sysroot/lib");
                require(&lib, "libfdio.so")?;
                for name in ["Scrt1.o", "libc.so", "libzircon.so"] {
                    require(&sys, name)?;
                }
                Ok(vec![
                    format!("-Lnative={}", lib.display()),
                    format!("-Lnative={}", sys.display()),
                ])
            }
            Sdk::OpenHarmony(arch) => {
                let dir = root()?;
                let clang = require(
                    &dir.join("llvm/bin"),
                    &format!("clang{}", std::env::consts::EXE_SUFFIX),
                )?;
                let sys = dir.join("sysroot");
                require(&sys.join("usr/lib").join(arch), "libc.so")?;
                let mut flags = vec![
                    format!("-Clinker={}", clang.display()),
                    format!("-Clink-arg=--target={arch}"),
                    format!("-Clink-arg=--sysroot={}", sys.display()),
                ];
                if arch == "arm-linux-ohos" {
                    for arg in [
                        "-march=armv7-a",
                        "-mfloat-abi=softfp",
                        "-mtune=generic-armv7-a",
                        "-mthumb",
                    ] {
                        flags.push(format!("-Clink-arg={arg}"));
                    }
                }
                Ok(flags)
            }
            Sdk::Redox => redox_flags(&root()?, self.triple),
        }
    }
}

fn require(dir: &Path, name: &str) -> Result<PathBuf> {
    let path = dir.join(name);
    ensure!(path.is_file(), "missing {}", path.display());
    Ok(path)
}

// Use only the target libraries from gcc-install, never its host executables.
fn redox_flags(root: &Path, triple: &str) -> Result<Vec<String>> {
    let lib = root.join(triple).join("lib");
    require(&lib, "libc.a")?;
    let versions = root.join("lib/gcc").join(triple);
    let mut dirs = std::fs::read_dir(&versions)
        .with_context(|| format!("reading {}", versions.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    dirs.retain(|d| d.join("libgcc.a").is_file());
    let [gcc] = dirs.as_slice() else {
        anyhow::bail!("expected one GCC runtime under {}", versions.display())
    };
    require(gcc, "libgcc_eh.a")?;
    let mut flags = vec![
        "-Clinker=rust-lld".into(),
        "-Clinker-flavor=ld.lld".into(),
        format!("-Lnative={}", lib.display()),
        format!("-Lnative={}", gcc.display()),
    ];
    for (dir, name) in [
        (&lib, "crt0.o"),
        (&lib, "crti.o"),
        (gcc, "crtbegin.o"),
        (gcc, "crtend.o"),
        (&lib, "crtn.o"),
    ] {
        flags.push(format!("-Clink-arg={}", require(dir, name)?.display()));
    }
    Ok(flags)
}
