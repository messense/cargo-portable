//! Embedded Clang driver bundle validation, extraction, and LLVM sharing.

/// Resource directory version of the bundled driver for this host.
pub const EMBEDDED_MAJOR: u8 = if cfg!(any(
    target_os = "macos",
    all(target_os = "linux", target_env = "gnu")
)) {
    23
} else {
    22
};

#[cfg(feature = "embedded-clang")]
use std::path::{Path, PathBuf};
#[cfg(feature = "embedded-clang")]
use std::sync::OnceLock;

#[cfg(feature = "embedded-clang")]
use anyhow::{Context, Result, bail};

#[cfg(feature = "embedded-clang")]
use super::Clang;
#[cfg(feature = "embedded-clang")]
use super::discovery::{Discovery, fallback, probe};
#[cfg(feature = "embedded-clang")]
use crate::{Target, cache, toolchain::Probe};

// Only GNU/Linux and macOS rustup hosts ship a usable shared LLVM. Keep the
// link private to this driver: loader environment variables also affect child
// tools such as rust-lld, which may need a different library.
#[cfg(feature = "embedded-clang")]
fn shared_llvm(selected: Option<&Probe<'_>>, standalone: bool) -> Result<Option<PathBuf>> {
    if !cfg!(any(
        target_os = "macos",
        all(target_os = "linux", target_env = "gnu")
    )) {
        return Ok(None);
    }
    let detected;
    let rust = match selected {
        Some(rust) => rust,
        None => {
            detected = if standalone {
                crate::Toolchain::probe_for_driver()?
            } else {
                crate::Toolchain::probe_read_only()?
            };
            &detected
        }
    };
    let llvm = rust.versions()?.llvm.as_deref().context(
        "selected rustc did not report its LLVM version; embedded clang requires LLVM 23.1",
    )?;
    if !llvm.starts_with("23.1.") {
        bail!("selected rustc uses LLVM {llvm}, but embedded clang requires LLVM 23.1");
    }
    llvm_path(&rust.toolchain().sysroot)
}

#[cfg(feature = "embedded-clang")]
fn llvm_path(sysroot: &Path) -> Result<Option<PathBuf>> {
    let lib = sysroot.join("lib");
    if cfg!(target_os = "macos") {
        let name = "libLLVM.dylib";
        let path = lib.join(name);
        let resolved = path
            .canonicalize()
            .with_context(|| format!("cannot resolve {}", path.display()))?;
        return Ok(Some(resolved));
    }
    let path = std::fs::read_dir(&lib)?
        .filter_map(Result::ok)
        .find(|e| {
            e.file_name()
                .as_encoded_bytes()
                .starts_with(b"libLLVM.so.23.1-rust-")
        })
        .with_context(|| format!("no Rust LLVM 23.1 library in {}", lib.display()))?
        .path();
    Ok(Some(path.canonicalize()?))
}

#[cfg(feature = "embedded-clang")]
fn archive() -> tar::Archive<impl std::io::Read> {
    // Keep one payload even when validation and extraction inline this function.
    static BYTES: &[u8] = include_bytes!(env!("CLANG_ARCHIVE"));
    tar::Archive::new(lzma_rust2::XzReader::new(BYTES, false))
}

/// Read the payload once even when doctor checks several targets. Do not
/// unpack anything or execute a cached driver during read-only discovery.
#[cfg(feature = "embedded-clang")]
fn check_archive() -> Result<()> {
    static CHECK: OnceLock<Result<(), String>> = OnceLock::new();
    fn inspect() -> Result<()> {
        let mut required = vec![
            format!("lib/clang/{EMBEDDED_MAJOR}/include/stddef.h"),
            format!("lib/clang/{EMBEDDED_MAJOR}/include/stdarg.h"),
        ];
        required.extend(Embedded::FILES.iter().map(|&(name, _, _)| name.to_owned()));
        let mut tar = archive();
        for file in tar.entries()? {
            let file = file?;
            if file.header().entry_type().is_file() && file.size() > 0 {
                let path = file.path()?;
                required.retain(|p| path != Path::new(p));
            }
        }
        std::io::copy(&mut tar.into_inner(), &mut std::io::sink())?;
        if let Some(missing) = required.first() {
            bail!("missing or empty {missing}");
        }
        Ok(())
    }
    CHECK
        .get_or_init(|| inspect().map_err(|e| e.to_string()))
        .clone()
        .map_err(anyhow::Error::msg)
}

/// Extract the bundled driver and builtin headers once per archive and LLVM path.
#[cfg(feature = "embedded-clang")]
pub fn embedded() -> Result<PathBuf> {
    Ok(Embedded::detect(None, false)?.extract(true)?.0)
}

/// Freeze the cache location and Rust LLVM at setup, even for wrappers
/// exported into a different shell with no rustc on PATH.
#[cfg(feature = "embedded-clang")]
#[derive(Clone, Debug)]
pub struct Embedded {
    pub root: PathBuf,
    pub llvm: Option<PathBuf>,
}

#[cfg(feature = "embedded-clang")]
impl Embedded {
    fn version() -> String {
        format!("clang version {EMBEDDED_MAJOR} (embedded)")
    }

    pub(crate) fn cached_driver(root: &Path, sysroot: &Path) -> Option<(PathBuf, String)> {
        let llvm = if cfg!(any(
            target_os = "macos",
            all(target_os = "linux", target_env = "gnu")
        )) {
            llvm_path(sysroot).ok()?
        } else {
            None
        };
        let bundle = Self {
            root: root.to_owned(),
            llvm,
        };
        Some((root.join(bundle.key()).join(Self::EXE), Self::version()))
    }

    fn detect(tc: Option<&Probe<'_>>, standalone: bool) -> Result<Self> {
        Ok(Self {
            root: cache::root()?,
            llvm: shared_llvm(tc, standalone)?,
        })
    }

    fn probe_key(&self, exe: &Path) -> Option<String> {
        if cache::loader_overridden() {
            return None;
        }
        let mut id = cache::file_id(exe)?;
        if let Some(lib) = Self::LIBRARY {
            id.push_str(&cache::file_id(&self.root.join(self.key()).join(lib))?);
        }
        if let Some(llvm) = &self.llvm {
            id.push_str(&cache::file_id(llvm)?);
        }
        // v1 recorded a probe without first checking the bundled digest.
        Some(format!("clang/embedded-version-v2-{id}"))
    }

    fn key(&self) -> String {
        let key = concat!("clang/", env!("CLANG_ARCHIVE_HASH"));
        match &self.llvm {
            Some(path) => format!("{key}-{}", cache::hash(path.as_os_str().as_encoded_bytes())),
            None => key.to_owned(),
        }
    }

    // build.rs records the driver first, followed by libclang when present.
    const FILES: &'static [(&'static str, u64, &'static str)] =
        include!(concat!(env!("OUT_DIR"), "/clang.rs"));
    const EXE: &str = Self::FILES[0].0;
    const LLVM: &str = if cfg!(target_os = "macos") {
        "lib/libLLVM.dylib"
    } else {
        "lib/libLLVM.so.23.1"
    };

    /// Relative path in combined bundles. Older archives only ship a driver.
    pub const LIBRARY: Option<&'static str> = match Self::FILES {
        [_, (name, _, _)] => Some(name),
        _ => None,
    };

    /// A build script may load libclang before any compiler wrapper runs.
    pub fn libclang_dir(&self) -> Result<Option<PathBuf>> {
        let Some(lib) = Self::LIBRARY else {
            return Ok(None);
        };
        // Setup already verified warm entries. Extraction verifies cold ones.
        self.extract(false)?;
        Ok(Some(
            self.root
                .join(self.key())
                .join(Path::new(lib).parent().unwrap()),
        ))
    }

    fn check(&self, dir: &Path, verify_digest: bool) -> Result<()> {
        for &(name, len, digest) in Self::FILES {
            let path = dir.join(name);
            let meta = path.symlink_metadata()?;
            anyhow::ensure!(
                path.parent().unwrap().symlink_metadata()?.is_dir()
                    && meta.is_file()
                    && meta.len() == len
                    && (!verify_digest || crate::digest::hex_sha256_file(&path)? == digest),
                "invalid embedded Clang file at {}",
                path.display()
            );
        }
        let include = dir.join(format!("lib/clang/{EMBEDDED_MAJOR}/include"));
        for header in ["stddef.h", "stdarg.h"] {
            anyhow::ensure!(
                include.join(header).is_file(),
                "missing Clang builtin {header}"
            );
        }
        if let Some(path) = &self.llvm {
            anyhow::ensure!(
                std::fs::read_link(dir.join(Self::LLVM))? == *path,
                "wrong LLVM link"
            );
        }
        Ok(())
    }

    // A freshly published driver has already passed the live loader probe.
    fn extract(&self, verify_digest: bool) -> Result<(PathBuf, Option<String>)> {
        let mut fresh = None;
        let dir = cache::checked_entry(
            &self.root,
            &self.key(),
            |dir| self.check(dir, verify_digest),
            |out| {
                archive().unpack(out)?;
                #[cfg(unix)]
                if let Some(path) = &self.llvm {
                    std::os::unix::fs::symlink(path, out.join(Self::LLVM))?;
                }
                self.check(out, true)?;
                let version = probe(&out.join(Self::EXE))?;
                std::fs::write(out.join("version"), &version)?;
                fresh = Some(version);
                Ok(())
            },
        )?;
        Ok((dir.join(Self::EXE), fresh))
    }

    /// Old entries predate the version file. Probe those in place.
    pub fn resolve(
        &self,
        target: &Target,
        on_fallback: impl FnOnce(&anyhow::Error, &Path),
    ) -> Result<Clang> {
        // Setup verified warm entries. Do not hash the driver per translation unit.
        self.extract(false)
            .and_then(|(exe, fresh)| {
                let version = match fresh {
                    Some(version) => version,
                    None => std::fs::read_to_string(self.root.join(self.key()).join("version"))
                        .or_else(|_| probe(&exe))?,
                };
                Ok(Clang::from_parts(exe, None, Some(version)))
            })
            .or_else(|err| fallback(target, err, on_fallback))
    }
}

#[cfg(feature = "embedded-clang")]
pub(super) fn discover_bundle(mode: Discovery, rust: Option<&Probe<'_>>) -> Result<Option<Clang>> {
    if mode == Discovery::Inspect {
        shared_llvm(rust, false)?;
        check_archive().context("invalid Clang archive")?;
        return Ok(None);
    }
    let standalone = matches!(
        mode,
        Discovery::Execute {
            cache_version: true
        }
    );
    let bundle = Embedded::detect(rust, standalone)?;
    // The executable path already identifies the archive and shared LLVM.
    // Standalone cc must use the same compiler-rt key as unextracted wrappers.
    let dir = bundle.root.join(bundle.key());
    let exe = dir.join(Embedded::EXE);
    if mode == Discovery::Setup {
        // Stay lazy on cold setup. Repair a damaged owned entry under its
        // publication lock before handing the path to lightweight wrappers.
        if dir.try_exists()? && bundle.extract(true)?.1.is_none() {
            probe(&exe)?;
        }
        let mut clang = Clang::from_parts(exe, None, Some(Embedded::version()));
        clang.embedded = Some(bundle);
        return Ok(Some(clang));
    }
    let cached = if standalone {
        bundle
            .probe_key(&exe)
            .and_then(|key| cache::read_metadata::<String>(&key))
            .filter(|v| super::parse_version(v).is_some())
    } else {
        None
    };
    let (exe, fresh) = bundle.extract(cached.is_none())?;
    let version = match (fresh, cached) {
        (None, Some(version)) => version,
        (fresh, _) => {
            let version = fresh.map_or_else(|| probe(&exe), Ok)?;
            // Repair may have replaced the executable, changing its identity.
            if standalone && let Some(key) = bundle.probe_key(&exe) {
                cache::store_metadata(&key, &version);
            }
            version
        }
    };
    let mut clang = Clang::from_parts(exe, None, Some(version));
    clang.runtime_version = Some(Embedded::version());
    Ok(Some(clang))
}
