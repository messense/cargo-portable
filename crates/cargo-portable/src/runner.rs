//! Supply a target runner to Cargo, which owns executable selection and argv.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Result, bail, ensure};
use cargo_portable::{env_vars, native_lib_dirs, resolve_native_prefix};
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
            ("qemu", Libc::Glibc(_) | Libc::Musl | Libc::Ohos) if !target.is_hurd() => {
                match target.arch() {
                    "x86_64" if !target.triple.ends_with("gnux32") => "qemu-x86_64",
                    "i586" | "i686" => "qemu-i386",
                    "aarch64" => "qemu-aarch64",
                    "aarch64_be" => "qemu-aarch64_be",
                    "mips" | "mipsisa32r6" => "qemu-mips",
                    "mipsel" | "mipsisa32r6el" => "qemu-mipsel",
                    "mips64" | "mipsisa64r6" => "qemu-mips64",
                    "mips64el" | "mipsisa64r6el" => "qemu-mips64el",
                    "riscv32gc" => "qemu-riscv32",
                    "arm" | "armv4t" | "armv5te" | "armv7" | "thumbv7neon" => "qemu-arm",
                    "armeb" => "qemu-armeb",
                    "powerpc" => "qemu-ppc",
                    "powerpc64le" => "qemu-ppc64le",
                    "powerpc64" => "qemu-ppc64",
                    "sparc" => "qemu-sparc32plus",
                    "sparc64" => "qemu-sparc64",
                    "s390x" => "qemu-s390x",
                    "riscv64" | "riscv64gc" | "riscv64a23" => "qemu-riscv64",
                    "loongarch64" => "qemu-loongarch64",
                    _ => bail!("no QEMU runner for `{}`", target.triple),
                }
            }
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
        native_prefix: Option<&Path>,
        pixi_subdir: Option<&str>,
    ) -> Result<()> {
        let triple = &target.triple;
        let automatic = self.runtime.is_none() && target.glibc().is_some();
        let runtime = if automatic {
            let installed = pixi_subdir
                .zip(native_prefix)
                .and_then(|(subdir, prefix)| crate::pixi::sysroot(prefix, subdir, target));
            Some(match installed {
                Some(root) => root,
                None => glibc::provision_runtime(target)?,
            })
        } else {
            self.runtime
        };
        if let Some(root) = runtime {
            let root = std::path::absolute(root)?;
            let interpreter = match target.libc {
                Libc::Glibc(_) => glibc::ldso(target)?.to_owned(),
                Libc::Musl | Libc::Ohos => musl::ldso(target)?,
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
            cargo.env(env_vars::QEMU_LD_PREFIX, &root);
            if target.glibc().is_some()
                && (automatic || native_prefix.is_some())
                && let Some(paths) =
                    guest_library_path(&root, native_prefix, automatic, glibc::multiarch(target)?)?
            {
                // Cargo splits runner environment variables on spaces. An inline
                // array preserves each argument, including the driver path.
                let runner = serde_json::to_string(&(
                    std::env::current_exe()?,
                    "__qemu-runner",
                    self.program,
                    paths,
                ))?;
                cargo
                    .arg("--config")
                    .arg(format!("target.{triple}.runner={runner}"));
                return Ok(());
            }
        } else if target.libc == Libc::Ohos {
            bail!(
                "--runner qemu for `{triple}` requires --runtime <root> with the OpenHarmony loader"
            );
        }
        let prefix = env_vars::cargo_target_prefix(triple);
        cargo.env(format!("{prefix}_RUNNER"), self.program);
        Ok(())
    }
}

// Keep target libraries out of Cargo's and QEMU's own loader search paths.
fn guest_library_path(
    root: &Path,
    prefix: Option<&Path>,
    automatic: bool,
    multiarch: &str,
) -> Result<Option<String>> {
    let set = std::env::var_os(env_vars::QEMU_SET_ENV).unwrap_or_default();
    let unset = std::env::var_os(env_vars::QEMU_UNSET_ENV).unwrap_or_default();
    if set
        .to_string_lossy()
        .split(',')
        .any(|v| v.starts_with("LD_LIBRARY_PATH="))
        || unset
            .to_string_lossy()
            .split(',')
            .any(|v| v == "LD_LIBRARY_PATH")
    {
        return Ok(None);
    }

    let prefix = prefix.map(resolve_native_prefix).transpose()?;
    let mut libs = native_lib_dirs(prefix.as_deref())
        .filter(|p| p.is_dir())
        .peekable();
    if !automatic && libs.peek().is_none() {
        return Ok(None);
    }
    // Prefer the runtime's libc and libgcc_s over copies in the native prefix.
    // QEMU translates guest /lib to <root>/lib. A native child must
    // resolve /lib on the host instead of loading the guest's libc.
    let mut paths = [
        "/lib".to_owned(),
        "/lib64".to_owned(),
        "/usr/lib".to_owned(),
        "/usr/lib64".to_owned(),
        format!("/lib/{multiarch}"),
        format!("/usr/lib/{multiarch}"),
    ]
    .into_iter()
    .filter(|dir| root.join(&dir[1..]).is_dir())
    .collect::<Vec<_>>();
    for dir in libs {
        // QEMU separates assignments with commas; glibc splits on ':' and ';'
        // and expands dynamic string tokens such as $ORIGIN.
        ensure!(
            !dir.to_string_lossy().contains([',', ':', ';', '$']),
            "unsupported character in QEMU library path: {}",
            dir.display()
        );
        paths.push(dir.to_string_lossy().into_owned());
    }
    Ok(Some(paths.join(":")))
}

// Cargo adds target/deps and build-script search paths only when it launches
// the runner. Preserve them without exposing guest libraries to QEMU itself.
pub(super) fn launch_qemu(program: &OsStr, paths: &OsStr, guest: &[OsString]) -> Result<ExitCode> {
    let mut set = std::env::var_os(env_vars::QEMU_SET_ENV).unwrap_or_default();
    if !set.is_empty() {
        set.push(",");
    }
    set.push("LD_LIBRARY_PATH=");
    set.push(paths);
    if let Some(cargo) = std::env::var_os(env_vars::LD_LIBRARY_PATH).filter(|s| !s.is_empty()) {
        ensure!(
            !cargo.to_string_lossy().contains(','),
            "unsupported comma in QEMU library path"
        );
        set.push(":");
        set.push(cargo);
    }
    cargo_portable::run_child(
        Command::new(program)
            .env(env_vars::QEMU_SET_ENV, set)
            .args(guest),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_runner_by_target() {
        let hurd = Target::parse("x86_64-unknown-hurd-gnu").unwrap();
        assert!(Runner::new("qemu", &[hurd], None).is_err());
        for (spec, name, program) in [
            ("armv4t-unknown-linux-gnueabi", "qemu", "qemu-arm"),
            ("armeb-unknown-linux-gnueabi", "qemu", "qemu-armeb"),
            ("riscv64-oe-linux-gnu", "qemu", "qemu-riscv64"),
            ("armv7-unknown-linux-musleabihf", "qemu", "qemu-arm"),
            ("i686-unknown-linux-gnu", "qemu", "qemu-i386"),
            ("powerpc-unknown-linux-gnu", "qemu", "qemu-ppc"),
            ("powerpc64le-unknown-linux-gnu", "qemu", "qemu-ppc64le"),
            ("powerpc64-unknown-linux-musl", "qemu", "qemu-ppc64"),
            ("sparc-unknown-linux-gnu", "qemu", "qemu-sparc32plus"),
            ("sparc64-unknown-linux-gnu", "qemu", "qemu-sparc64"),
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
