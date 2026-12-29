//! The cache directory. Each entry is built in a temporary directory under a
//! file lock and renamed into place, so concurrent builds (cargo runs many
//! linkers and build scripts at once) never see a half-written entry.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use crate::env_vars;

mod prune;
pub use prune::PruneOutcome;

pub(crate) const RECEIPT: &str = ".cargo-portable-v1";

/// `$CARGO_PORTABLE_CACHE_DIR`, or the platform cache dir + `cargo-portable`.
pub fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(env_vars::CARGO_PORTABLE_CACHE_DIR) {
        ensure!(!dir.is_empty(), "CARGO_PORTABLE_CACHE_DIR is empty");
        return Ok(std::path::absolute(dir)?);
    }
    Ok(dirs::cache_dir()
        .context("cannot determine the cache directory; set CARGO_PORTABLE_CACHE_DIR")?
        .join("cargo-portable"))
}

/// Return `root/<key>`, calling `build` to create it if it does not exist.
pub fn entry(key: &str, build: impl FnOnce(&Path) -> Result<()>) -> Result<PathBuf> {
    checked_entry(&root()?, key, |_| Ok(()), build)
}

/// Recheck an incomplete entry under the publication lock before rebuilding it.
pub(crate) fn checked_entry(
    root: &Path,
    key: &str,
    check: impl Fn(&Path) -> Result<()>,
    build: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    let dir = root.join(key);
    if dir.is_dir() && check(&dir).is_ok() {
        return Ok(dir);
    }
    fs::create_dir_all(dir.parent().unwrap())?;
    let lock_path = sibling(&dir, ".lock");
    let lock = File::create(&lock_path)
        .with_context(|| format!("failed to create {}", lock_path.display()))?;
    lock.lock()?;
    if dir.is_dir() {
        let Err(reason) = check(&dir) else {
            return Ok(dir);
        };
        // The cache override may be shared. Never delete an unowned directory.
        let receipt = dir.join(RECEIPT);
        ensure!(
            root.symlink_metadata()?.is_dir()
                && dir.parent().unwrap().symlink_metadata()?.is_dir()
                && dir.symlink_metadata()?.is_dir()
                && receipt.symlink_metadata().is_ok_and(|m| m.is_file())
                && fs::read_to_string(receipt)?
                    .split_once('\n')
                    .is_some_and(|(owner, _)| owner == key),
            "cannot repair unowned cache entry {}: {reason}",
            dir.display()
        );
        fs::remove_dir_all(&dir).with_context(|| format!("cannot repair {key}: {reason}"))?;
    }
    let tmp = sibling(&dir, &format!(".tmp{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let publish = || -> Result<()> {
        build(&tmp)?;
        check(&tmp)?;
        // Cached wrapper sets grow as more targets are requested.
        let digest = if key.starts_with("wrappers/") {
            "mutable".to_string()
        } else {
            fingerprint(&tmp)?
        };
        write!(File::create_new(tmp.join(RECEIPT))?, "{key}\n{digest}")?;
        fs::rename(&tmp, &dir)?;
        Ok(())
    };
    if let Err(e) = publish() {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    Ok(dir)
}

/// Hash names, types and contents in directory order, never following links.
fn fingerprint(dir: &Path) -> Result<String> {
    fn visit(dir: &Path, hash: &mut Sha256, buf: &mut [u8]) -> Result<()> {
        let mut files = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_key(|f| f.file_name());
        for file in files {
            if file.file_name() == RECEIPT {
                continue;
            }
            let path = file.path();
            let kind = file.file_type()?;
            hash.update(file.file_name().as_encoded_bytes());
            hash.update([0]);
            if kind.is_dir() {
                hash.update(b"d");
                visit(&path, hash, buf)?;
                hash.update([0]);
            } else if kind.is_symlink() {
                hash.update(b"l");
                hash.update(fs::read_link(path)?.as_os_str().as_encoded_bytes());
                hash.update([0]);
            } else {
                ensure!(kind.is_file(), "unexpected file {}", path.display());
                hash.update(b"f");
                let mut f = File::open(path)?;
                hash.update(f.metadata()?.len().to_le_bytes());
                loop {
                    let n = f.read(buf)?;
                    if n == 0 {
                        break;
                    }
                    hash.update(&buf[..n]);
                }
            }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    visit(dir, &mut hash, &mut [0; 32768])?;
    Ok(crate::digest::hex_encode(&hash.finalize()))
}

/// A published entry with an ownership receipt matching its relative path.
pub struct Entry {
    key: String,
    dir: PathBuf,
    digest: String,
}

impl Entry {
    /// Read one published entry without enumerating unrelated cache namespaces.
    pub(crate) fn read(dir: PathBuf, key: String) -> Result<Option<Self>> {
        let receipt = dir.join(RECEIPT);
        // Another prune may remove the entry at any point in the scan.
        match receipt.symlink_metadata() {
            Ok(meta) if !meta.is_file() => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(_) => (),
        }
        let text = match fs::read_to_string(receipt) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        Ok(text
            .split_once('\n')
            .filter(|(owner, _)| *owner == key)
            .map(|(_, digest)| Self {
                key,
                dir,
                digest: digest.to_owned(),
            }))
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }

    pub fn verify(&self) -> Result<()> {
        if self.key.starts_with("wrappers/") {
            ensure!(self.digest == "mutable", "invalid wrapper receipt");
        } else {
            ensure!(fingerprint(&self.dir)? == self.digest, "SHA-256 mismatch");
        }
        Ok(())
    }

    pub fn remove(&self) -> Result<()> {
        let lock = self.open_lock()?.with_context(|| format!(
            "missing publication lock; after stopping all builds using this cache, remove `{}` manually",
            self.dir.display()
        ))?;
        lock.lock()?;
        if !self.dir.try_exists()? {
            return Ok(());
        }
        self.check_receipt()?;
        fs::remove_dir_all(&self.dir)?;
        Ok(())
    }

    fn open_lock(&self) -> Result<Option<File>> {
        let path = sibling(&self.dir, ".lock");
        // Never recreate a missing lock: another process may still hold the old file.
        let file = path.symlink_metadata().and_then(|meta| {
            if !meta.is_file() {
                return Err(std::io::Error::other(format!(
                    "invalid lock for {}",
                    self.key
                )));
            }
            File::options().write(true).open(path)
        });
        match file {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            result => Ok(Some(result?)),
        }
    }

    fn check_receipt(&self) -> Result<()> {
        let receipt = self.dir.join(RECEIPT);
        ensure!(
            self.dir.symlink_metadata()?.is_dir()
                && receipt.symlink_metadata()?.is_file()
                && fs::read_to_string(receipt)? == format!("{}\n{}", self.key, self.digest),
            "cache entry changed: {}",
            self.key
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrunePolicy {
    PackDate,
    GeneratorVersion,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Namespace {
    Clang,
    Rustc,
    CompilerRt,
    Data,
    Glibc,
    Musl,
    MuslRuntime,
    Android,
    Ohos,
    RustStd,
    Provenance,
    Sources,
    FreeBsd,
    NetBsd,
    OpenBsd,
    DragonFly,
    Haiku,
    Illumos,
    Darwin,
    Mingw,
    Windows,
    Msvc,
    MacosSdk,
    MsvcSdk,
    Libcxx,
    Libcxx18,
    Libstdcxx,
    StubLibs,
    Profiler,
    Native,
    Wrappers,
}

impl Namespace {
    /// Emit the generation marker recognized by prune. Keep the input fields
    /// in their historical order: both directory names and receipts use it.
    pub(crate) fn generated(self, name: impl std::fmt::Display, inputs: &[&str]) -> String {
        debug_assert_eq!(self.prune_policy(), PrunePolicy::GeneratorVersion);
        let mut key = format!("{}/{name}-{}", self.as_str(), crate::VERSION);
        for input in inputs {
            key.push('-');
            key.push_str(input);
        }
        key
    }

    pub const ALL: &[Self] = &[
        Self::Clang,
        Self::Rustc,
        Self::CompilerRt,
        Self::Data,
        Self::Glibc,
        Self::Musl,
        Self::MuslRuntime,
        Self::Android,
        Self::Ohos,
        Self::RustStd,
        Self::Provenance,
        Self::Sources,
        Self::FreeBsd,
        Self::NetBsd,
        Self::OpenBsd,
        Self::DragonFly,
        Self::Haiku,
        Self::Illumos,
        Self::Darwin,
        Self::Mingw,
        Self::Windows,
        Self::Msvc,
        Self::MacosSdk,
        Self::MsvcSdk,
        Self::Libcxx,
        Self::Libcxx18,
        Self::Libstdcxx,
        Self::StubLibs,
        Self::Profiler,
        Self::Native,
        Self::Wrappers,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clang => "clang",
            Self::Rustc => "rustc",
            Self::CompilerRt => "compiler-rt",
            Self::Data => "data",
            Self::Glibc => "glibc",
            Self::Musl => "musl",
            Self::MuslRuntime => "musl-runtime",
            Self::Android => "android",
            Self::Ohos => "ohos",
            Self::RustStd => "rust-std",
            Self::Provenance => "provenance",
            Self::Sources => "sources",
            Self::FreeBsd => "freebsd",
            Self::NetBsd => "netbsd",
            Self::OpenBsd => "openbsd",
            Self::DragonFly => "dragonfly",
            Self::Haiku => "haiku",
            Self::Illumos => "illumos",
            Self::Darwin => "darwin",
            Self::Mingw => "mingw",
            Self::Windows => "windows",
            Self::Msvc => "msvc",
            Self::MacosSdk => "macos-sdk",
            Self::MsvcSdk => "msvc-sdk",
            Self::Libcxx => "libcxx",
            Self::Libcxx18 => "libcxx18",
            Self::Libstdcxx => "libstdcxx",
            Self::StubLibs => "stub-libs",
            Self::Profiler => "profiler",
            Self::Native => "native-v2",
            Self::Wrappers => "wrappers",
        }
    }

    pub const fn prune_policy(self) -> PrunePolicy {
        match self {
            Self::Data => PrunePolicy::PackDate,
            Self::Glibc
            | Self::Musl
            | Self::MuslRuntime
            | Self::Android
            | Self::Ohos
            | Self::FreeBsd
            | Self::NetBsd
            | Self::OpenBsd
            | Self::DragonFly
            | Self::Haiku
            | Self::Illumos
            | Self::Darwin
            | Self::Mingw
            | Self::Msvc
            | Self::Libcxx
            | Self::Libcxx18
            | Self::CompilerRt
            | Self::Profiler => PrunePolicy::GeneratorVersion,
            Self::Clang
            | Self::Rustc
            | Self::RustStd
            | Self::Provenance
            | Self::Sources
            | Self::Windows
            | Self::MacosSdk
            | Self::MsvcSdk
            | Self::Libstdcxx
            | Self::StubLibs
            | Self::Native
            | Self::Wrappers => PrunePolicy::Keep,
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|ns| ns.as_str() == name)
    }
}

fn nested_namespace(parent: &str, key: &str) -> bool {
    // Import libraries have one additional level for the architecture.
    matches!(key, "mingw/dxguid" | "mingw/implib") || parent == "mingw/implib"
}

/// Inspect only known namespaces. The override can point at a shared directory;
/// never infer ownership from a directory name, or descend through a symlink.
pub fn entries() -> Result<Vec<Entry>> {
    let root = root()?;
    let mut entries = Vec::new();
    if !root.try_exists()? {
        return Ok(entries);
    }
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "expected a non-symlink cache directory: {}",
        root.display()
    );
    let mut namespaces = Namespace::ALL
        .iter()
        .map(|ns| ns.as_str().to_owned())
        .collect::<Vec<_>>();
    while let Some(namespace) = namespaces.pop() {
        let parent = root.join(&namespace);
        if !parent.try_exists()? || !parent.symlink_metadata()?.is_dir() {
            continue;
        }
        for item in fs::read_dir(parent)? {
            let item = item?;
            // Some filesystems need a separate stat after enumeration. A
            // concurrent prune can remove the entry before that lookup.
            match item.file_type() {
                Ok(kind) if !kind.is_dir() => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => (),
            }
            let key = format!("{namespace}/{}", item.file_name().to_string_lossy());
            if nested_namespace(&namespace, &key) {
                namespaces.push(key);
                continue;
            }
            if let Some(entry) = Entry::read(item.path(), key)? {
                entries.push(entry);
            }
        }
    }
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(entries)
}

/// Missing or unreadable probe metadata is a cache miss, not a build error.
pub fn read_metadata<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
    let bytes = fs::read(root().ok()?.join(key).join("metadata.json")).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Replace stale or unreadable metadata only if it still differs under the lock.
pub fn store_metadata(key: &str, value: &impl serde::Serialize) {
    let (Ok(root), Ok(bytes)) = (root(), serde_json::to_vec(value)) else {
        return;
    };
    let _ = checked_entry(
        &root,
        key,
        |dir| {
            ensure!(
                fs::read(dir.join("metadata.json"))? == bytes,
                "stale metadata"
            );
            Ok(())
        },
        |out| Ok(fs::write(out.join("metadata.json"), &bytes)?),
    );
}

// A loader override can replace a dependency without touching the executable
// or its installed libraries. Keep the live probe in that case.
#[cfg(any(unix, feature = "embedded-clang"))]
pub(crate) fn loader_overridden() -> bool {
    std::env::vars_os().any(|(key, value)| {
        let key = key.as_encoded_bytes();
        !value.is_empty() && (key.starts_with(b"LD_") || key.starts_with(b"DYLD_"))
    })
}

/// Even a native launcher named `clang` or `g++` can switch compilers without
/// changing its own identity. Only trust system drivers, not Apple shims.
#[cfg(unix)]
pub fn compiler_id(path: &Path, driver: &str) -> Option<String> {
    let exe = path.canonicalize().ok()?;
    let dir = exe.parent()?.to_str()?;
    let system_llvm = cfg!(target_os = "linux")
        && dir
            .strip_prefix("/usr/lib/llvm-")
            .and_then(|s| s.strip_suffix("/bin"))
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    if cfg!(target_vendor = "apple") || (dir != "/usr/bin" && !system_llvm) {
        return None;
    }
    let stem = exe.file_stem()?.to_str()?;
    let name = stem
        .rsplit_once('-')
        .filter(|(_, v)| v.parse::<u32>().is_ok())
        .map_or(stem, |(name, _)| name);
    if name != driver && !name.ends_with(&format!("-{driver}")) {
        return None;
    }
    let mut magic = [0; 4];
    File::open(&exe).ok()?.read_exact(&mut magic).ok()?;
    if &magic != b"\x7fELF" {
        return None;
    }
    resolved_file_id(path, &exe)
}

#[cfg(not(unix))]
pub fn compiler_id(_: &Path, _: &str) -> Option<String> {
    None
}

#[cfg(unix)]
pub(crate) fn file_id(path: &Path) -> Option<String> {
    resolved_file_id(path, &path.canonicalize().ok()?)
}

/// Include the link spelling as well as the destination (GCC uses argv[0]).
#[cfg(unix)]
fn resolved_file_id(path: &Path, target: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let path = std::path::absolute(path).ok()?;
    let meta = target.metadata().ok()?;
    let stamp = (
        meta.len(),
        meta.modified().ok()?,
        meta.dev(),
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec(),
    );
    Some(hash(format!("{path:?}:{target:?}:{stamp:?}").as_bytes()))
}

// Without a change stamp, a same-size replacement can preserve mtime.
#[cfg(not(unix))]
pub(crate) fn file_id(_: &Path) -> Option<String> {
    None
}

/// A short hex digest of `data`.
pub fn hash(data: &[u8]) -> String {
    hash_parts([data])
}

pub(crate) fn hash_parts<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update(part);
    }
    digest
        .finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `dir` with `suffix` appended (keys contain dots, so no `with_extension`).
fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut s = dir.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}
