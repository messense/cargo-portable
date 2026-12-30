//! Replay pinned conda-forge packages as a build-only target prefix.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{GlibcVersion, Libc, Target, cache, digest, target::MacosVersion};

mod archive;
mod coff;
mod macho;
mod pc;

pub use archive::{ArchiveInputs, Archives, MissingDevelopment, libraries};
pub use pc::{DevelopmentInput, MissingModules};

pub const CHANNEL: &str = "https://conda.anaconda.org/conda-forge";

/// Target facts shared by the resolver, offline lock checks and archive replay.
#[derive(Clone, Copy)]
pub struct Platform {
    pub subdir: &'static str,
    archspec: &'static str,
    machine: object::Architecture,
    abi: Abi,
}

#[derive(Clone, Copy)]
enum Abi {
    Linux(GlibcVersion),
    Macos(MacosVersion),
    Msvc,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum LibraryFormat {
    #[default]
    Elf,
    MachO,
    Coff,
}

impl LibraryFormat {
    pub fn filename(self, lib: &str) -> String {
        format!("{}{lib}{}", self.prefix(), self.suffix())
    }

    fn prefix(self) -> &'static str {
        if self == Self::Coff { "" } else { "lib" }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Self::Elf => ".so",
            Self::MachO => ".dylib",
            Self::Coff => ".lib",
        }
    }
}

impl Platform {
    pub fn for_target(target: &Target) -> Result<Self> {
        let (subdir, archspec, machine) = match target.triple.as_str() {
            "x86_64-pc-windows-msvc" => ("win-64", "x86_64", object::Architecture::X86_64),
            "aarch64-pc-windows-msvc" => ("win-arm64", "arm64", object::Architecture::Aarch64),
            "aarch64-apple-darwin" => ("osx-arm64", "arm64", object::Architecture::Aarch64),
            "x86_64-apple-darwin" => ("osx-64", "x86_64", object::Architecture::X86_64),
            "aarch64-unknown-linux-gnu" => {
                ("linux-aarch64", "aarch64", object::Architecture::Aarch64)
            }
            "x86_64-unknown-linux-gnu" => ("linux-64", "x86_64", object::Architecture::X86_64),
            "powerpc64le-unknown-linux-gnu" => {
                ("linux-ppc64le", "ppc64le", object::Architecture::PowerPc64)
            }
            "riscv64gc-unknown-linux-gnu" => {
                ("linux-riscv64", "riscv64", object::Architecture::Riscv64)
            }
            _ => anyhow::bail!("unsupported native lock target {}", target.spec()),
        };
        let abi = if target.libc == Libc::Msvc {
            Abi::Msvc
        } else if target.libc == Libc::Darwin {
            Abi::Macos(
                target
                    .macos_version
                    .unwrap_or_else(|| MacosVersion::floor(target.arch())),
            )
        } else {
            let glibc = target.glibc().context("native locks require glibc")?;
            ensure!(
                glibc >= GlibcVersion::new(2, 17, 0),
                "native locks require glibc 2.17 or newer"
            );
            Abi::Linux(glibc)
        };
        Ok(Self {
            subdir,
            archspec,
            machine,
            abi,
        })
    }

    pub fn format(self) -> LibraryFormat {
        match self.abi {
            Abi::Linux(_) => LibraryFormat::Elf,
            Abi::Macos(_) => LibraryFormat::MachO,
            Abi::Msvc => LibraryFormat::Coff,
        }
    }

    /// Declarations never inherit the lock writer's MACOSX_DEPLOYMENT_TARGET.
    pub fn declared_spec(target: &Target) -> Result<String> {
        Ok(match Self::for_target(target)?.abi {
            Abi::Macos(v) => format!("{}.{v}", target.triple),
            Abi::Linux(_) | Abi::Msvc => target.spec(),
        })
    }

    pub fn virtual_packages(self) -> Vec<String> {
        let mut packages = match self.abi {
            Abi::Linux(v) => vec![format!("__glibc={v}=0"), "__linux=5.10=0".into()],
            Abi::Macos(v) => vec![format!("__osx={v}=0")],
            Abi::Msvc => vec!["__win=0=0".into()],
        };
        if !matches!(self.abi, Abi::Msvc) {
            packages.push("__unix=0=0".into());
        }
        packages.push(format!("__archspec=1={}", self.archspec));
        packages
    }

    pub fn check_packages(self, packages: &[Package]) -> Result<()> {
        ensure!(
            (1..=64).contains(&packages.len()),
            "expected 1–64 native packages"
        );
        for pin in packages {
            pin.validate()?;
            ensure!(
                pin.subdir == self.subdir || pin.subdir == "noarch",
                "unexpected {} package {} for {}",
                pin.subdir,
                pin.filename,
                self.subdir
            );
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub subdir: String,
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

/// The lock pins upstream archives. The versioned local projection and its
/// verified digest identify the tool wrappers, not the portable lock.
pub fn prepare(
    platform: Platform,
    packages: &[Package],
    modules: &[String],
) -> Result<(PathBuf, String)> {
    prepare_with(platform, packages, modules, |out, prefix| {
        Archives::replay(platform)?.project(out, prefix, packages, modules)
    })
}

impl Archives {
    pub fn prepare(&self, packages: &[Package], modules: &[String]) -> Result<(PathBuf, String)> {
        prepare_with(self.platform, packages, modules, |out, prefix| {
            self.project(out, prefix, packages, modules)
        })
    }
}

fn prepare_with(
    platform: Platform,
    packages: &[Package],
    modules: &[String],
    project: impl FnOnce(&Path, &Path) -> Result<()>,
) -> Result<(PathBuf, String)> {
    platform.check_packages(packages)?;
    ensure!(
        !modules.is_empty(),
        "expected at least one pkg-config module"
    );
    // Relocated C headers embed the published path. A restored cache at a
    // different destination needs a fresh projection, not a new lock.
    let root = cache::root()?;
    let id = digest::hex_sha256(&serde_json::to_vec(&(
        crate::VERSION,
        &root,
        platform.subdir,
        platform.virtual_packages(),
        packages,
        modules,
    ))?);
    let key = format!("{}/{id}", cache::Namespace::Native.as_str());
    let dir = cache::checked_entry(
        &root,
        &key,
        |_| Ok(()),
        |out| project(out, &root.join(&key)),
    )?;
    let entry = cache::Entry::read(dir.clone(), key)?.with_context(|| {
        format!(
            "missing native prefix receipt; remove {} and rebuild online",
            dir.display()
        )
    })?;
    entry.verify().with_context(|| {
        format!(
            "corrupt native prefix; remove {} and rebuild online",
            dir.display()
        )
    })?;
    Ok((dir, entry.digest().to_owned()))
}

/// Setup verifies the tree once. Wrappers must still fail if it was evicted.
pub fn check_receipt(prefix: &Path, tree: &str) -> Result<()> {
    let id = prefix
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid locked native prefix")?;
    let key = format!("{}/{id}", cache::Namespace::Native.as_str());
    let entry =
        cache::Entry::read(prefix.to_owned(), key)?.context("missing native prefix receipt")?;
    ensure!(
        crate::data::is_hex_len(tree, 64) && entry.digest() == tree,
        "locked native prefix receipt mismatch"
    );
    Ok(())
}

/// Query a locked prefix after the wrapper has validated its receipt.
pub fn pkg_config(prefix: &Path, args: &[String], format: LibraryFormat) -> Result<String> {
    Ok(pc::query(prefix, args, format)?.output)
}
