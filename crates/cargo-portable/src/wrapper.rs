//! Per-target wrapper directories. Each holds links to this executable named
//! `cc`, `c++`, `ar`, `ranlib` and `nm`, plus a `config` file that tells the driver
//! which target it serves, so the wrappers work from plain cargo, CI scripts
//! and maturin without any environment of their own.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::clang::Clang;
use cross_sysroot::{Sysroot, Target, Toolchain};

use crate::Tool;
use crate::atomic_file::write_if_changed;

/// Vendored OpenSSL expands $(CC) and $(AR) unquoted. Move only the
/// wrappers, keeping their paths stable across builds and `env` exports.
pub(crate) fn make_root(root: &Path) -> Result<(PathBuf, Option<&'static str>)> {
    let spaced = |p: &Path| p.to_string_lossy().contains(char::is_whitespace);
    if !spaced(root) {
        return Ok((root.to_owned(), None));
    }
    let cache = cross_sysroot::cache::root()?.join("wrappers");
    if !spaced(&cache) {
        return Ok((cache, None));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let uid = rustix::process::geteuid().as_raw();
        let tmp = std::env::temp_dir();
        let base = if spaced(&tmp) {
            Path::new("/tmp")
        } else {
            &tmp
        };
        let dir = base.join(format!("cargo-portable-{uid}"));
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // Never publish executables through someone else's directory or symlink.
                let meta = dir.symlink_metadata()?;
                anyhow::ensure!(
                    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0,
                    "unsafe wrapper directory {}; set CARGO_PORTABLE_CACHE_DIR to a path without spaces",
                    dir.display()
                );
            }
            Err(e) => return Err(e.into()),
        }
        Ok((dir, None))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        fs::create_dir_all(&cache)?;
        let long: Vec<_> = cache.as_os_str().encode_wide().chain([0]).collect();
        let mut buf = vec![0u16; 32768];
        // SAFETY: `long` is NUL-terminated. The separate output buffer is
        // writable for the supplied number of UTF-16 units during this call.
        let len = unsafe { GetShortPathNameW(long.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
            as usize;
        if len > 0 && len < buf.len() {
            let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
            if !spaced(&short) {
                return Ok((short, None));
            }
        }
        // Volumes can disable 8.3 aliases. Keep builds that quote tools working.
        Ok((
            root.to_owned(),
            Some(
                "wrapper paths contain spaces; for unquoted Make commands set CARGO_PORTABLE_CACHE_DIR to a path without spaces",
            ),
        ))
    }
}

pub(crate) fn sdkroot(target: &Target) -> Option<PathBuf> {
    if target.libc == cross_sysroot::Libc::Darwin {
        std::env::var_os(crate::env_vars::SDKROOT).map(PathBuf::from)
    } else {
        None
    }
}

/// What a wrapper needs to know, written next to the links. Setup pins the
/// compiler, but only a native compilation needs to unpack the bundle.
#[derive(Clone, Debug)]
pub struct Config {
    pub target: Target,
    pub portable_android: bool,
    pub sysroot: Option<PathBuf>,
    pub native_prefix: Option<PathBuf>,
    pub libstdcxx: Option<crate::Libstdcxx>,
    /// For macOS targets, the `SDKROOT` the user set when the wrappers were
    /// created; it replaces the generated SDK.
    pub sdkroot: Option<PathBuf>,
    /// `rustc --print sysroot`, for the target's crt objects and
    /// `compiler_builtins`.
    pub rust_sysroot: PathBuf,
    pub rust_lld: PathBuf,
    /// The clang found at setup: its path, zig's builtin header directory
    /// when it is zig, and its version line.
    pub clang: Option<(PathBuf, Option<PathBuf>, String)>,
    #[cfg(feature = "embedded-clang")]
    pub embedded: Option<cross_sysroot::clang::Embedded>,
}

impl Config {
    pub fn new(tc: &Toolchain, sysroot: &Sysroot, clang: Option<&Clang>) -> Self {
        Self {
            target: sysroot.target.clone(),
            portable_android: sysroot.portable_android,
            sdkroot: sdkroot(&sysroot.target),
            native_prefix: None,
            libstdcxx: None,
            sysroot: sysroot.dir.clone(),
            rust_sysroot: sysroot.rust_sysroot.clone(),
            rust_lld: tc.rust_lld(),
            #[cfg(feature = "embedded-clang")]
            embedded: clang.and_then(|c| c.embedded.clone()),
            clang: clang
                .and_then(|c| Some((c.exe.clone(), c.zig_builtins.clone(), c.version().ok()?))),
        }
    }

    pub(crate) fn native_lib_dirs(&self) -> impl Iterator<Item = PathBuf> {
        crate::native_prefix::lib_dirs(self.native_prefix.as_deref())
    }

    pub(crate) fn serialize(&self, native_tree: Option<&str>) -> Result<String> {
        fn field(out: &mut String, key: &str, value: impl AsRef<std::ffi::OsStr>) -> Result<()> {
            let value = value
                .as_ref()
                .to_str()
                .with_context(|| format!("wrapper config: {key} must be UTF-8"))?;
            anyhow::ensure!(
                !value.contains(['\r', '\n']),
                "wrapper config: {key} contains a line break"
            );
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
            Ok(())
        }

        let mut s = String::new();
        field(&mut s, "target", self.target.to_string())?;
        field(&mut s, "rust_sysroot", &self.rust_sysroot)?;
        field(&mut s, "rust_lld", &self.rust_lld)?;
        if self.portable_android {
            s.push_str("android_backend=portable\n");
            field(&mut s, "runtime_root", cross_sysroot::cache::root()?)?;
        }
        if let Some(sr) = &self.sysroot {
            field(&mut s, "sysroot", sr)?;
        }
        if let Some(prefix) = &self.native_prefix {
            field(&mut s, "native_prefix", prefix)?;
        }
        if let Some(tree) = native_tree {
            field(&mut s, "native_tree", tree)?;
        }
        if let Some(lib) = &self.libstdcxx {
            field(&mut s, "libstdcxx", &lib.archive)?;
            for dir in &lib.includes {
                field(&mut s, "libstdcxx_include", dir)?;
            }
        }
        if let Some(sdk) = &self.sdkroot {
            field(&mut s, "sdkroot", sdk)?;
        }
        if let Some((exe, zig_builtins, version)) = &self.clang {
            field(&mut s, "clang", exe)?;
            field(&mut s, "clang_version", version)?;
            if let Some(d) = zig_builtins {
                field(&mut s, "clang_zig_builtins", d)?;
            }
        }
        #[cfg(feature = "embedded-clang")]
        if let Some(bundle) = &self.embedded {
            field(&mut s, "clang_cache", &bundle.root)?;
            if let Some(path) = &bundle.llvm {
                field(&mut s, "clang_llvm", path)?;
            }
        }
        Ok(s)
    }

    pub fn read(dir: &Path) -> Result<Self> {
        Ok(Self::read_for_tool(dir)?.0)
    }

    // Keep tool-only state out of Config's public fields.
    pub(crate) fn read_for_tool(dir: &Path) -> Result<(Self, Option<PathBuf>, bool)> {
        let path = dir.join("config");
        let text = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let mut target = None;
        let mut android_backend = None;
        let mut sysroot = None;
        let mut native_prefix = None;
        let mut native_tree = None;
        let mut libstdcxx = None;
        let mut libstdcxx_includes = Vec::new();
        let mut sdkroot = None;
        let mut rust_sysroot = None;
        let mut rust_lld = None;
        let mut clang_exe = None;
        let mut clang_version = None;
        let mut clang_zig_builtins = None;
        let mut runtime_root = None;
        #[cfg(feature = "embedded-clang")]
        let (mut clang_cache, mut clang_llvm) = (None, None);

        fn set_once<'a>(slot: &mut Option<&'a str>, val: &'a str) {
            if slot.is_none() {
                *slot = Some(val);
            }
        }
        for line in text.lines() {
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            match key {
                "target" => set_once(&mut target, val),
                "android_backend" => set_once(&mut android_backend, val),
                "sysroot" => set_once(&mut sysroot, val),
                "native_prefix" => set_once(&mut native_prefix, val),
                "native_tree" => set_once(&mut native_tree, val),
                "libstdcxx" => set_once(&mut libstdcxx, val),
                "libstdcxx_include" => libstdcxx_includes.push(PathBuf::from(val)),
                "sdkroot" => set_once(&mut sdkroot, val),
                "rust_sysroot" => set_once(&mut rust_sysroot, val),
                "rust_lld" => set_once(&mut rust_lld, val),
                "clang" => set_once(&mut clang_exe, val),
                "clang_version" => set_once(&mut clang_version, val),
                "clang_zig_builtins" => set_once(&mut clang_zig_builtins, val),
                "runtime_root" => set_once(&mut runtime_root, val),
                #[cfg(feature = "embedded-clang")]
                "clang_cache" => set_once(&mut clang_cache, val),
                #[cfg(feature = "embedded-clang")]
                "clang_llvm" => set_once(&mut clang_llvm, val),
                _ => {}
            }
        }

        let clang = match (clang_exe, clang_version) {
            (Some(exe), Some(version)) => Some((
                PathBuf::from(exe),
                clang_zig_builtins.map(PathBuf::from),
                version.to_owned(),
            )),
            _ => None,
        };
        if let Some(tree) = native_tree {
            let prefix = native_prefix.context("locked wrapper has no native prefix")?;
            cross_sysroot::native::check_receipt(Path::new(prefix), tree)?;
        }
        let config = Self {
            target: Target::parse(target.context("config has no target")?)?,
            portable_android: android_backend == Some("portable"),
            sysroot: sysroot.map(PathBuf::from),
            native_prefix: native_prefix.map(PathBuf::from),
            libstdcxx: libstdcxx.map(|archive| crate::Libstdcxx {
                archive: archive.into(),
                includes: libstdcxx_includes,
            }),
            sdkroot: sdkroot.map(PathBuf::from),
            rust_sysroot: rust_sysroot
                .context("config has no rust_sysroot; rerun cargo portable")?
                .into(),
            rust_lld: rust_lld.context("config has no rust_lld")?.into(),
            #[cfg(feature = "embedded-clang")]
            embedded: clang_cache.map(|root| cross_sysroot::clang::Embedded {
                root: root.into(),
                llvm: clang_llvm.map(PathBuf::from),
            }),
            clang,
        };
        Ok((
            config,
            runtime_root.map(PathBuf::from),
            native_tree.is_some(),
        ))
    }

    /// Keep the compiler identified by this wrapper's cache key. A build script
    /// can run in a different directory from the one that resolved `$CLANG`.
    pub fn clang(&self) -> Result<Clang> {
        self.resolve_clang(|_, _| {})
    }

    pub(crate) fn clang_for_driver(&self) -> Result<Clang> {
        self.resolve_clang(crate::cc::warn_fallback)
    }

    fn resolve_clang(
        &self,
        #[allow(unused_variables)] warn: impl FnMut(&anyhow::Error, &Path),
    ) -> Result<Clang> {
        #[cfg(feature = "embedded-clang")]
        if let Some(bundle) = &self.embedded {
            return bundle.resolve(&self.target, warn);
        }
        match &self.clang {
            Some((exe, zig, version)) => Ok(Clang::from_parts(
                exe.clone(),
                zig.clone(),
                Some(version.clone()),
            )),
            None => cross_sysroot::clang::find(&self.target),
        }
    }

    /// The target's standard library directory, holding `compiler_builtins`
    /// and the `self-contained` crt objects.
    pub fn target_libdir(&self) -> PathBuf {
        cross_sysroot::toolchain::rustlib_dir(&self.rust_sysroot, &self.target.triple)
    }
}

/// Create (or refresh) the wrapper directory for one target using the current
/// executable.
pub fn create(dir: &Path, config: &Config) -> Result<()> {
    let exe = std::env::current_exe().context("cannot locate the cargo-portable executable")?;
    create_for_exe(dir, config, &exe)
}

/// Create (or refresh) the wrapper directory for one target, linking to `exe`.
pub fn create_for_exe(dir: &Path, config: &Config, exe: &Path) -> Result<()> {
    create_serialized(dir, &config.target, exe, &config.serialize(None)?)
}

pub(crate) fn create_serialized(
    dir: &Path,
    target: &Target,
    exe: &Path,
    config: &str,
) -> Result<()> {
    fs::create_dir_all(dir)?;
    for tool in Tool::ALL {
        let link = dir.join(tool.exe_name());
        link_exe(exe, &link).with_context(|| format!("failed to create {}", link.display()))?;
    }
    // Explicit selection only: don't put an unprefixed libtool on PATH.
    if cfg!(target_os = "linux") && target.libc == cross_sysroot::Libc::Darwin {
        link_exe(exe, &dir.join("libtool"))?;
    }
    write_if_changed(&dir.join("config"), config.as_bytes(), true)
}

/// Autoconf's --host lookup ignores Cargo's target-scoped CC and AR.
pub(crate) const PREFIXED_TOOLS: &[(&str, Tool)] = &[
    ("gcc", Tool::Cc),
    ("clang", Tool::Cc),
    ("cc", Tool::Cc),
    ("g++", Tool::Cxx),
    ("clang++", Tool::Cxx),
    ("c++", Tool::Cxx),
    ("ar", Tool::Ar),
    ("ranlib", Tool::Ranlib),
    ("nm", Tool::Nm),
];

/// Keep these names separate so PATH never exposes the unprefixed compilers.
pub(crate) fn create_cross_tools(dir: &Path, target: &Target, exe: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    for (name, _) in PREFIXED_TOOLS {
        let link = dir.join(format!(
            "{}-{name}{}",
            target.triple,
            std::env::consts::EXE_SUFFIX
        ));
        link_exe(exe, &link).with_context(|| format!("failed to create {}", link.display()))?;
    }
    #[cfg(target_os = "linux")]
    if target.libc == cross_sysroot::Libc::Darwin {
        link_exe(exe, &dir.join("install_name_tool"))?;
    }
    Ok(())
}

/// Create the `dlltool` rustc runs for `*-windows-gnu` raw-dylib imports in
/// `dir`, under the name rustc looks for on `PATH`, linking to `exe`.
pub fn create_dlltool(dir: &Path, target: &Target, exe: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let name = if cfg!(windows) {
        "dlltool.exe".to_string()
    } else {
        format!("{}-w64-mingw32-dlltool", target.arch())
    };
    let link = dir.join(name);
    link_exe(exe, &link).with_context(|| format!("failed to create {}", link.display()))
}

/// Symlink targets must be absolute even when PATH entries are relative.
pub(crate) fn llvm_tool(name: &str) -> Result<Option<PathBuf>> {
    Ok(cross_sysroot::toolchain::which_versioned(name)
        .map(std::path::absolute)
        .transpose()?)
}

pub(crate) fn link_exe(exe: &Path, link: &Path) -> Result<()> {
    #[cfg(unix)]
    if fs::read_link(link).ok().as_deref() == Some(exe) {
        return Ok(());
    }
    // Concurrent setups in one process need distinct, initially absent
    // paths for symlinks and hard links on the destination filesystem.
    let staging = tempfile::tempdir_in(link.parent().unwrap())?;
    let tmp = staging.path().join("wrapper");
    #[cfg(unix)]
    match std::os::unix::fs::symlink(exe, &tmp) {
        Ok(()) => return Ok(fs::rename(&tmp, link)?),
        // Some shared filesystems reject symlinks even in writable directories.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied
            ) => {}
        Err(e) => return Err(e.into()),
    }
    if wrapper_matches(exe, link)? {
        return Ok(());
    }
    if fs::hard_link(exe, &tmp).is_err() {
        fs::copy(exe, &tmp)?;
    }
    if let Err(err) = fs::rename(&tmp, link)
        && !wrapper_matches(exe, link)?
    {
        return Err(err.into());
    }
    Ok(())
}

// argv[0] keeps the link's name for hard links and copies alike. An
// upgrade can keep the size, so compare the contents.
fn wrapper_matches(exe: &Path, link: &Path) -> Result<bool> {
    let (old, new) = (fs::symlink_metadata(link), fs::metadata(exe)?);
    if let Ok(old) = old
        && old.is_file()
        && old.len() == new.len()
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if old.dev() == new.dev() && old.ino() == new.ino() {
                return Ok(true);
            }
        }
        return Ok(fs::read(link)? == fs::read(exe)?);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_paths_must_round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config");
        let original =
            "target=x86_64-unknown-linux-gnu.2.17\nrust_sysroot=rust dir\nrust_lld=bin/lld\n";
        for pin in [
            "clang=bin/clang\nclang_version=clang version 20\n",
            "clang=bin/zig\nclang_version=clang version 20\nclang_zig_builtins=zig headers\n",
        ] {
            let text = format!("{original}{pin}");
            fs::write(&path, &text)?;
            assert_eq!(Config::read(dir.path())?.serialize(None)?, text);
        }
        fs::write(&path, original)?;
        let mut config = Config::read(dir.path())?;
        assert_eq!(config.serialize(None)?, original);
        for invalid in ["sdk\nclang=other", "sdk\rroot"] {
            config.sdkroot = Some(invalid.into());
            assert!(create(dir.path(), &config).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            config.rust_lld = std::ffi::OsStr::from_bytes(b"lld\xff").into();
            config.sdkroot = None;
            assert!(create(dir.path(), &config).is_err());
        }
        assert_eq!(fs::read_to_string(path)?, original);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn concurrent_wrapper_creation() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("driver");
        let link = dir.path().join(Tool::Cc.exe_name());
        let config = dir.path().join("config");
        fs::write(&exe, b"driver").unwrap();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    link_exe(&exe, &link).unwrap();
                    write_if_changed(&config, b"config", true).unwrap();
                });
            }
        });
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&config).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        assert_eq!(fs::read(link).unwrap(), b"driver");
        assert_eq!(fs::read(config).unwrap(), b"config");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    }
}
