//! Per-target wrapper directories. Each holds links to this executable named
//! `cc`, `c++`, `ar` and `ranlib`, plus a `config` file that tells the driver
//! which target it serves, so the wrappers work from plain cargo, CI scripts
//! and maturin without any environment of their own.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::{Sysroot, Target, Toolchain};

use crate::Tool;

/// What a wrapper needs to know, written next to the links.
#[derive(Clone, Debug)]
pub struct Config {
    pub target: Target,
    pub sysroot: Option<PathBuf>,
    pub rustc: PathBuf,
    pub rust_lld: PathBuf,
}

impl Config {
    pub fn new(tc: &Toolchain, sysroot: &Sysroot) -> Self {
        Self {
            target: sysroot.target.clone(),
            sysroot: sysroot.dir.clone(),
            rustc: tc.rustc.clone(),
            rust_lld: tc.rust_lld(),
        }
    }

    fn write(&self, path: &Path) -> Result<()> {
        let mut s = format!(
            "target={}\nrustc={}\nrust_lld={}\n",
            self.target,
            self.rustc.display(),
            self.rust_lld.display()
        );
        if let Some(sr) = &self.sysroot {
            s.push_str(&format!("sysroot={}\n", sr.display()));
        }
        write_if_changed(path, s.as_bytes())
    }

    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join("config");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let get = |k: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
                .map(str::to_string)
        };
        Ok(Self {
            target: Target::parse(&get("target").context("config has no target")?)?,
            sysroot: get("sysroot").map(PathBuf::from),
            rustc: get("rustc").context("config has no rustc")?.into(),
            rust_lld: get("rust_lld").context("config has no rust_lld")?.into(),
        })
    }

    /// A toolchain description without running rustc again.
    pub fn toolchain(&self) -> Result<Toolchain> {
        Toolchain::with_rustc(self.rustc.clone())
    }
}

fn write_if_changed(path: &Path, data: &[u8]) -> Result<()> {
    if fs::read(path).ok().as_deref() != Some(data) {
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        fs::write(&tmp, data)?;
        fs::rename(&tmp, path)?;
    }
    Ok(())
}

/// Create (or refresh) the wrapper directory for one target using the current
/// executable.
pub fn create(dir: &Path, config: &Config) -> Result<()> {
    let exe = std::env::current_exe().context("cannot locate the cargo-portable executable")?;
    create_for_exe(dir, config, &exe)
}

/// Create (or refresh) the wrapper directory for one target, linking to `exe`.
pub fn create_for_exe(dir: &Path, config: &Config, exe: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    for tool in Tool::ALL {
        let link = dir.join(tool.exe_name());
        link_exe(exe, &link).with_context(|| format!("failed to create {}", link.display()))?;
    }
    config.write(&dir.join("config"))
}

#[cfg(unix)]
fn link_exe(exe: &Path, link: &Path) -> Result<()> {
    if fs::read_link(link).ok().as_deref() == Some(exe) {
        return Ok(());
    }
    let tmp = link.with_extension(format!("tmp{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(exe, &tmp)?;
    fs::rename(&tmp, link)?;
    Ok(())
}

#[cfg(not(unix))]
fn link_exe(exe: &Path, link: &Path) -> Result<()> {
    // argv[0] keeps the link's name for hard links and copies alike.
    let same = fs::metadata(link).ok().map(|m| m.len()) == fs::metadata(exe).ok().map(|m| m.len());
    if same {
        return Ok(());
    }
    let _ = fs::remove_file(link);
    if fs::hard_link(exe, link).is_err() {
        fs::copy(exe, link)?;
    }
    Ok(())
}
