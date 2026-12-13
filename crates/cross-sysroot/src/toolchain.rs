//! The rustup toolchain: `rustc` as the assembler and compiler for every
//! target, and `rust-lld` as the linker.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

#[derive(Clone, Debug)]
pub struct Toolchain {
    pub rustc: PathBuf,
    /// `rustc --print sysroot`.
    pub sysroot: PathBuf,
    /// The host triple rustc runs on.
    pub host: String,
    /// `1.100.1`, `1.101.0-beta.3` or `1.102.0-nightly`.
    pub release: String,
    /// The commit date, `2026-11-25`, used to find nightly dist artifacts.
    pub commit_date: Option<String>,
}

impl Toolchain {
    /// Use `$RUSTC`, or `rustc` from `PATH`.
    pub fn detect() -> Result<Self> {
        let rustc = std::env::var_os("RUSTC")
            .map(PathBuf::from)
            .unwrap_or_else(|| "rustc".into());
        Self::with_rustc(rustc)
    }

    pub fn with_rustc(rustc: PathBuf) -> Result<Self> {
        let vv = output(Command::new(&rustc).arg("-vV"))
            .with_context(|| format!("failed to run `{}`; is Rust installed?", rustc.display()))?;
        let field = |k: &str| {
            vv.lines()
                .find_map(|l| l.strip_prefix(k))
                .map(|v| v.trim().to_string())
        };
        let host = field("host:").context("`rustc -vV` printed no host")?;
        let release = field("release:").context("`rustc -vV` printed no release")?;
        let commit_date = field("commit-date:").filter(|d| d != "unknown");
        let sysroot = PathBuf::from(output(Command::new(&rustc).arg("--print=sysroot"))?.trim());
        Ok(Self {
            rustc,
            sysroot,
            host,
            release,
            commit_date,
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

    /// The target's standard library directory (`lib/rustlib/<target>/lib`).
    pub fn target_libdir(&self, triple: &str) -> PathBuf {
        self.sysroot.join("lib/rustlib").join(triple).join("lib")
    }

    /// Check that `rustup target add <triple>` has been run.
    pub fn check_target_installed(&self, triple: &str) -> Result<()> {
        if !self.target_libdir(triple).is_dir() {
            bail!(
                "the Rust standard library for `{triple}` is not installed; run `rustup target add {triple}`"
            );
        }
        Ok(())
    }

    /// Compile a `#![no_std]` Rust source to an object file for `triple`.
    /// Assembly goes through `core::arch::global_asm!`, which makes rustc a
    /// full assembler for every architecture Rust supports.
    pub fn compile_obj(&self, triple: &str, src: &str, dir: &Path, name: &str) -> Result<PathBuf> {
        let rs = dir.join(format!("{name}.rs"));
        std::fs::write(&rs, src)?;
        let obj = dir.join(format!("{name}.o"));
        run(Command::new(&self.rustc)
            .args([
                "--crate-type=lib",
                "--emit=obj",
                "--edition=2024",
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
        let mut c = Command::new(self.rust_lld());
        c.args(["-flavor", flavor]);
        c
    }
}

/// Run a command and fail with its output if it fails.
pub fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("failed to start {cmd:?}"))?;
    if !out.status.success() {
        bail!(
            "{cmd:?} failed ({}):\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

pub(crate) fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("failed to start {cmd:?}"))?;
    if !out.status.success() {
        bail!("{cmd:?} failed:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// Find an executable on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).find_map(|dir| {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
        let exe = dir.join(format!("{name}.exe"));
        exe.is_file().then_some(exe)
    })
}
