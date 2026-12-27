//! The rustup toolchain: `rustc` as the assembler and compiler for every
//! target, and `rust-lld` as the linker.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

#[cfg(unix)]
mod driver;
mod process;
mod rust_std;

pub(crate) use process::output;
pub use process::{find_bfd, lld_command, run, supports_bfd_emulation, which, which_versioned};
pub use rust_std::RustStd;

#[derive(Clone, Debug)]
pub struct Toolchain {
    pub rustc: PathBuf,
    /// `rustc --print sysroot`.
    pub sysroot: PathBuf,
    /// Private rustlib when the target needs build-std. Host tools stay in sysroot.
    pub target_root: Option<PathBuf>,
    /// The host triple rustc runs on.
    pub host: String,
    /// `1.100.1`, `1.101.0-beta.3` or `1.102.0-nightly`.
    pub release: String,
    /// The commit date, `2026-11-25`, used to find nightly dist artifacts.
    pub commit_date: Option<String>,
}

/// Keep the version details from this invocation's `rustc -vV` alongside the
/// selected toolchain without changing the public `Toolchain` layout.
pub struct Probe<'a> {
    tc: Cow<'a, Toolchain>,
    versions: std::sync::OnceLock<CompilerVersions>,
}

pub(crate) struct CompilerVersions {
    pub commit: Option<String>,
    pub llvm: Option<String>,
}

impl CompilerVersions {
    pub(crate) fn parse(vv: &str) -> Self {
        let known = |key| version_field(vv, key).filter(|s| !s.is_empty() && s != "unknown");
        Self {
            commit: known("commit-hash:"),
            llvm: known("LLVM version:"),
        }
    }
}

/// Target library directory (`<root>/lib/rustlib/<triple>/lib`).
pub fn rustlib_dir(root: &Path, triple: &str) -> PathBuf {
    root.join("lib/rustlib").join(triple).join("lib")
}

impl Probe<'_> {
    pub fn toolchain(&self) -> &Toolchain {
        &self.tc
    }

    pub fn into_toolchain(self) -> Toolchain {
        self.tc.into_owned()
    }

    pub(crate) fn versions(&self) -> Result<&CompilerVersions> {
        if let Some(versions) = self.versions.get() {
            return Ok(versions);
        }
        let vv = output(self.tc.rustc_command().arg("-vV"))?;
        Ok(self.versions.get_or_init(|| CompilerVersions::parse(&vv)))
    }
}

fn version_field(vv: &str, key: &str) -> Option<String> {
    vv.lines()
        .find_map(|line| line.strip_prefix(key))
        .map(|v| v.trim().to_owned())
}

impl<'a> From<&'a Toolchain> for Probe<'a> {
    fn from(tc: &'a Toolchain) -> Self {
        Self {
            tc: Cow::Borrowed(tc),
            versions: Default::default(),
        }
    }
}

impl Toolchain {
    /// Use `$RUSTC`, or `rustc` from `PATH`.
    pub fn detect() -> Result<Self> {
        Self::with_rustc(Self::compiler()?)
    }

    fn compiler() -> Result<PathBuf> {
        if let Some(config) = crate::env_vars::DRIVER_CONFIG.get() {
            return (config.rustc)();
        }
        Ok(std::env::var_os(crate::env_vars::RUSTC)
            .map(PathBuf::from)
            .unwrap_or_else(|| "rustc".into()))
    }

    /// Inspect the selected compiler without asking rustup to install it.
    pub fn detect_read_only() -> Result<Self> {
        Ok(Self::probe_read_only()?.into_toolchain())
    }

    pub fn probe_read_only() -> Result<Probe<'static>> {
        Self::probe_compiler(Self::compiler()?)
    }

    /// Standalone compiler invocations can reuse a managed toolchain probe.
    #[doc(hidden)]
    pub fn probe_for_driver() -> Result<Probe<'static>> {
        let rustc = Self::compiler()?;
        #[cfg(unix)]
        if let Some(probe) = driver::cached(rustc.clone()) {
            return Ok(probe);
        }
        Self::probe_compiler(rustc)
    }

    pub fn probe_compiler(rustc: PathBuf) -> Result<Probe<'static>> {
        Self::probe(rustc, |path| {
            let mut cmd = Command::new(path);
            cmd.env(crate::env_vars::RUSTUP_AUTO_INSTALL, "0");
            cmd
        })
    }

    pub fn with_rustc(rustc: PathBuf) -> Result<Self> {
        Ok(Self::probe(rustc, |path| Command::new(path))?.into_toolchain())
    }

    /// Return the LLVM version from the same `rustc -vV` used for linking.
    pub fn detect_with_llvm() -> Result<Probe<'static>> {
        Self::probe(Self::compiler()?, |path| Command::new(path))
    }

    fn probe(rustc: PathBuf, command: impl Fn(&Path) -> Command) -> Result<Probe<'static>> {
        let vv = output(command(&rustc).arg("-vV"))
            .with_context(|| format!("failed to run `{}`; is Rust installed?", rustc.display()))?;
        Self::from_version(rustc, &vv, |path| {
            Ok(PathBuf::from(
                output(command(path).arg("--print=sysroot"))?.trim(),
            ))
        })
    }

    fn from_version(
        rustc: PathBuf,
        vv: &str,
        sysroot: impl FnOnce(&Path) -> Result<PathBuf>,
    ) -> Result<Probe<'static>> {
        let host = version_field(vv, "host:").context("`rustc -vV` printed no host")?;
        let release = version_field(vv, "release:").context("`rustc -vV` printed no release")?;
        let commit_date = version_field(vv, "commit-date:").filter(|d| d != "unknown");
        let sysroot = sysroot(&rustc)?;
        Ok(Probe {
            tc: Cow::Owned(Self {
                rustc,
                sysroot,
                target_root: None,
                host,
                release,
                commit_date,
            }),
            versions: CompilerVersions::parse(vv).into(),
        })
    }

    pub fn rust_lld(&self) -> PathBuf {
        let exe = if self.host.contains("windows") {
            "rust-lld.exe"
        } else {
            "rust-lld"
        };
        self.sysroot
            .join("lib/rustlib")
            .join(&self.host)
            .join("bin")
            .join(exe)
    }

    pub(crate) fn rustc_command(&self) -> Command {
        let mut cmd = Command::new(&self.rustc);
        cmd.env(crate::env_vars::RUSTUP_AUTO_INSTALL, "0");
        cmd
    }

    /// The target's standard library directory (`lib/rustlib/<target>/lib`).
    pub fn target_libdir(&self, triple: &str) -> PathBuf {
        rustlib_dir(self.target_root.as_ref().unwrap_or(&self.sysroot), triple)
    }

    /// Compile a `#![no_std]` Rust source to an object file for `triple`.
    /// Assembly goes through `core::arch::global_asm!`, which makes rustc a
    /// full assembler for every architecture Rust supports.
    pub fn compile_obj(&self, triple: &str, src: &str, dir: &Path, name: &str) -> Result<PathBuf> {
        let rs = dir.join(format!("{name}.rs"));
        let mut cmd = self.rustc_command();
        // SPARC targets still gate global_asm!. Only enable the feature for
        // this generated object, never the user's build.
        if triple.starts_with("sparc") {
            cmd.env(crate::env_vars::RUSTC_BOOTSTRAP, name);
        }
        if triple.starts_with("mips") || triple.starts_with("sparc") {
            cmd.arg("-Zcrate-attr=feature(asm_experimental_arch)");
        }
        std::fs::write(&rs, src)?;
        let obj = dir.join(format!("{name}.o"));
        if let Some(root) = &self.target_root {
            cmd.arg("--sysroot").arg(root);
        }
        run(cmd
            .args([
                "--crate-type=lib",
                "--emit=obj",
                // The project's rustc may predate edition 2024 even when
                // cargo-portable itself was built with a newer toolchain.
                "--edition=2021",
                "--crate-name",
                name,
            ])
            .args([
                "-Cpanic=abort",
                "-Copt-level=2",
                "-Ccodegen-units=1",
                "-Cdebuginfo=0",
            ])
            .args(["-Crelocation-model=pic", "--target", triple, "-o"])
            .arg(&obj)
            .arg(&rs))?;
        Ok(obj)
    }

    /// Assemble a GNU assembler source by wrapping it in `global_asm!`.
    pub fn assemble(&self, triple: &str, asm: &str, dir: &Path, name: &str) -> Result<PathBuf> {
        let s = dir.join(format!("{name}.s"));
        std::fs::write(&s, asm)?;
        let src = format!(
            "#![no_std]\ncore::arch::global_asm!(include_str!({:?}), options(raw));\n",
            std::path::absolute(&s)?
        );
        self.compile_obj(triple, &src, dir, name)
    }

    /// Run `rust-lld -flavor <flavor> <args>`.
    pub fn lld(&self, flavor: &str) -> Command {
        let mut c = lld_command(&self.rust_lld());
        c.args(["-flavor", flavor]);
        c
    }
}

#[cfg(test)]
mod tests;
