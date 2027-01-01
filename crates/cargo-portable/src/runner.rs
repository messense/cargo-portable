//! Supply a target runner to Cargo, which owns executable selection and argv.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{env_vars, native_lib_dirs, resolve_native_prefix};
use cross_sysroot::{Libc, Target, glibc, musl};
use tempfile::TempDir;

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
    ) -> Result<Option<TempDir>> {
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
                && let Some((overlay, paths)) =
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
                    .env(env_vars::QEMU_LD_PREFIX, overlay.path().join("root"))
                    .arg("--config")
                    .arg(format!("target.{triple}.runner={runner}"));
                return Ok(Some(overlay));
            }
        } else if target.libc == Libc::Ohos {
            bail!(
                "--runner qemu for `{triple}` requires --runtime <root> with the OpenHarmony loader"
            );
        }
        let prefix = env_vars::cargo_target_prefix(triple);
        cargo.env(format!("{prefix}_RUNNER"), self.program);
        Ok(None)
    }
}

fn overridden(set: &OsStr) -> bool {
    let unset = std::env::var_os(env_vars::QEMU_UNSET_ENV).unwrap_or_default();
    set.to_string_lossy()
        .split(',')
        .any(|v| v.starts_with("LD_LIBRARY_PATH="))
        || unset
            .to_string_lossy()
            .split(',')
            .any(|v| v == "LD_LIBRARY_PATH")
}

fn link(source: &Path, dest: &Path) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, dest)?;
    #[cfg(windows)]
    if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, dest)?;
    } else {
        std::os::windows::fs::symlink_file(source, dest)?;
    }
    Ok(())
}

fn guest_library_path(
    root: &Path,
    prefix: Option<&Path>,
    automatic: bool,
    multiarch: &str,
) -> Result<Option<(TempDir, String)>> {
    if overridden(&std::env::var_os(env_vars::QEMU_SET_ENV).unwrap_or_default()) {
        return Ok(None);
    }

    let prefix = prefix.map(resolve_native_prefix).transpose()?;
    let mut libs = native_lib_dirs(prefix.as_deref())
        .filter(|p| p.is_dir())
        .peekable();
    if !automatic && libs.peek().is_none() {
        return Ok(None);
    }
    // QEMU falls back to the host for every missing file under -L. Searching
    // /lib first can therefore select host zlib before the requested prefix.
    // Give only runtime SONAMEs priority under a guest-only directory. Keep
    // the original root visible for the loader, configuration and defaults.
    // Some QEMU versions pass statx through without translating the path.
    // glibc drops a directory after the first lookup miss if statx fails.
    // Mirror an empty host directory so that only guest opens see the DSOs.
    // Use a fixed guest parent so TMPDIR cannot introduce QEMU separators.
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let overlay = builder.prefix(".cargo-portable-").tempdir_in("/tmp")?;
    let guest = overlay.path().join("runtime");
    fs::create_dir(&guest)?;
    let merged = overlay.path().join("root");
    let private = merged.join(guest.strip_prefix("/")?);
    fs::create_dir_all(&private)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name() == "tmp" {
            // QEMU already falls back to host /tmp for a native root.
            if entry.path().canonicalize()? != Path::new("/tmp").canonicalize()? {
                for child in fs::read_dir(entry.path())? {
                    let child = child?;
                    link(&child.path(), &merged.join("tmp").join(child.file_name()))?;
                }
            }
            continue;
        }
        link(&entry.path(), &merged.join(entry.file_name()))?;
    }
    let usr = root.join("usr");
    let dirs = native_lib_dirs(Some(root))
        .chain(native_lib_dirs(Some(&usr)))
        .chain([
            root.join("lib").join(multiarch),
            usr.join("lib").join(multiarch),
        ])
        .collect::<Vec<_>>();
    for name in glibc::RUNTIME_LIBS {
        if let Some(src) = dirs.iter().map(|dir| dir.join(name)).find(|p| p.is_file()) {
            link(&src, &private.join(name))?;
        }
    }
    let mut paths = vec![guest.to_string_lossy().into_owned()];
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
    Ok(Some((overlay, paths.join(":"))))
}

// Cargo adds target/deps and build-script search paths only when it launches
// the runner. Preserve them without exposing guest libraries to QEMU itself.
pub(super) fn launch_qemu(program: &OsStr, paths: &OsStr, guest: &[OsString]) -> Result<ExitCode> {
    let mut set = std::env::var_os(env_vars::QEMU_SET_ENV).unwrap_or_default();
    let mut cmd = Command::new(program);
    cmd.args(guest);
    // Cargo's [env] table only takes effect after the parent configures Cargo.
    if overridden(&set) {
        return cargo_portable::run_child(&mut cmd, true);
    }
    if !set.is_empty() {
        set.push(",");
    }
    set.push("LD_LIBRARY_PATH=");
    set.push(paths);
    if let Some(cargo) = std::env::var_os(env_vars::LD_LIBRARY_PATH) {
        for dir in std::env::split_paths(&cargo).filter(|p| !p.as_os_str().is_empty()) {
            set.push(":");
            if dir.as_os_str().as_encoded_bytes().contains(&b',') {
                // QEMU splits assignments on commas. Use a unique alias for
                // this invocation, cleaned up with the parent Cargo overlay.
                let root =
                    std::env::var_os(env_vars::QEMU_LD_PREFIX).context("missing QEMU root")?;
                let overlay = Path::new(&root).parent().context("missing QEMU overlay")?;
                let alias = tempfile::tempdir_in(overlay)?.keep();
                link(&std::path::absolute(&dir)?, &alias.join("lib"))
                    .with_context(|| format!("cannot alias QEMU library path {}", dir.display()))?;
                set.push(alias.join("lib"));
            } else {
                set.push(dir);
            }
        }
    }
    cargo_portable::run_child(cmd.env(env_vars::QEMU_SET_ENV, set), true)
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
