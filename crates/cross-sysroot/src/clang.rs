//! Clang discovery and the compile command line. The include directories
//! follow zig's `LibCDirs.detectFromBuilding`, and the libc++ defines its
//! `libcxx.zig` (`addCxxArgs`).

mod discovery;
mod embedded;
mod flags;
mod vfs;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{Result, bail};

use crate::{Libc, Target, cache, data, libcxx::Pack};

pub(crate) use discovery::{ClangVersion, parse_version};
pub use discovery::{
    find, find_read_only, find_read_only_with_probe, find_with_probe, for_driver, for_setup,
    for_toolchain, for_triple_driver, for_triple_driver as for_apple_driver,
};
pub use embedded::EMBEDDED_MAJOR;
#[cfg(feature = "embedded-clang")]
pub use embedded::{Embedded, embedded};
pub(crate) use flags::add_abi_flags;
pub(crate) use flags::add_libcxx_flags;
pub use flags::{bindgen_args, libc_include_dirs, libcxx_defines};
pub use vfs::msvc_vfs_overlay;

/// A clang driver: a stock clang, or zig's bundled one run as `zig clang`.
#[derive(Clone, Debug)]
pub struct Clang {
    pub exe: PathBuf,
    /// Only present for wrapper setup. Resolve before running the driver.
    #[cfg(feature = "embedded-clang")]
    pub embedded: Option<Embedded>,
    /// For zig, `<zig lib dir>/include`: clang's builtin headers
    /// (`stddef.h`, `stdarg.h`, the intrinsics), which `zig clang` cannot
    /// find on its own because zig has no clang resource directory.
    pub zig_builtins: Option<PathBuf>,
    // Standalone embedded Clang shares compiler-rt with lazy wrappers, but
    // libc++ and other consumers still need the probed version line.
    pub(crate) runtime_version: Option<String>,
    version: OnceLock<String>,
}

impl Clang {
    /// A clang driver at `exe`; runs `zig env` when it is zig.
    pub fn new(exe: PathBuf) -> Result<Self> {
        let is_zig = exe
            .file_stem()
            .is_some_and(|s| s.eq_ignore_ascii_case("zig"));
        let zig_builtins = if is_zig {
            Some(discovery::zig_lib_dir(&exe)?.join("include"))
        } else {
            None
        };
        Ok(Self::from_parts(exe, zig_builtins, None))
    }

    /// A clang driver already resolved, with its `version()` line if known,
    /// so using it runs nothing but clang itself.
    pub fn from_parts(
        exe: PathBuf,
        zig_builtins: Option<PathBuf>,
        version: Option<String>,
    ) -> Self {
        Self {
            exe,
            #[cfg(feature = "embedded-clang")]
            embedded: None,
            zig_builtins,
            runtime_version: None,
            version: version.map(OnceLock::from).unwrap_or_default(),
        }
    }

    /// A command running the clang driver, with no arguments yet.
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        if self.zig_builtins.is_some() {
            cmd.arg("clang");
        }
        cmd
    }

    /// The flags that point clang at the target and the pack's headers:
    /// the target OS's part, and for C++ the libcxx part.
    pub fn target_flags(&self, target: &Target, libcxx: Option<&Path>) -> Result<Vec<String>> {
        let libcxx = match libcxx {
            Some(path) => Some((path, self.libcxx_pack(target)?)),
            None => None,
        };
        flags::target_flags_for(target, Some(self), libcxx, None, true)
    }

    /// Clang flags `bindgen` (`BINDGEN_EXTRA_CLANG_ARGS_<target>`) needs to
    /// parse C headers for `target`: target and sysroot include flags plus
    /// macOS `SDKROOT` framework and header paths when provided, omitting
    /// codegen-only flags (`-mllvm`, `-mno-incremental-linker-compatible`)
    /// that libclang's parser does not need.
    pub fn bindgen_args(&self, target: &Target, sdkroot: Option<&Path>) -> Result<Vec<String>> {
        bindgen_args(target, Some(self), sdkroot)
    }

    /// Whether this clang driver supports `--no-default-config`: stock Clang 16+,
    /// Apple Clang 15+, or `zig clang`. Returns `false` when the version line
    /// cannot be parsed so unknown drivers stay safe.
    pub(crate) fn supports_no_default_config(&self) -> bool {
        if self.zig_builtins.is_some() {
            return true;
        }
        self.version()
            .ok()
            .is_some_and(|v| discovery::version_supports_no_default_config(&v))
    }

    /// LLVM before 21 crashes lowering OpenBSD's stack guard on AArch64
    /// (llvm/llvm-project#125416). Apple's version numbers differ.
    pub(super) fn crashes_on_openbsd_stack_guard(&self) -> bool {
        self.version()
            .ok()
            .and_then(|v| parse_version(&v))
            .is_none_or(|v| v.is_apple() || v.major < 21)
    }

    /// `clang --version`'s first line, for cache keys.
    pub fn version(&self) -> Result<String> {
        if let Some(v) = self.version.get() {
            return Ok(v.clone());
        }
        let out = crate::toolchain::output(self.command().arg("--version"))?;
        let line = out.lines().next().unwrap_or_default().to_string();
        Ok(self.version.get_or_init(|| line).clone())
    }

    // Standalone invocations have no wrapper config to carry the version.
    // Keep discovery and doctor live, and never cache a failed probe.
    pub(super) fn cache_version(&self) -> Result<()> {
        // Resolve a bare name for the cache key on every call. Keep the
        // original command spelling for launchers and live probes.
        let resolved = if self.exe.components().count() == 1 {
            self.exe
                .to_str()
                .and_then(crate::toolchain::which)
                .filter(|path| path.file_name() == self.exe.file_name())
        } else {
            Some(self.exe.clone())
        };
        let Some(id) = resolved
            .as_deref()
            .and_then(|path| cache::compiler_id(path, "clang"))
        else {
            return self.version().map(|_| ());
        };
        let key = format!("clang/version-v2-{id}");
        if let Some(version) = cache::read_metadata(&key) {
            let _ = self.version.set(version);
        } else {
            cache::store_metadata(&key, &self.version()?);
        }
        Ok(())
    }

    /// Start a driver command without loading host configuration files.
    pub fn isolated_command(&self) -> Command {
        let mut cmd = self.command();
        if self.supports_no_default_config() {
            cmd.arg("--no-default-config");
        }
        cmd
    }

    /// Raw assembly needs the target ABI but no preprocessor or header pack.
    pub fn assembler_command(&self, target: &Target) -> Command {
        let mut cmd = self.isolated_command();
        let mut flags = vec![format!("--target={}", target.clang_triple())];
        add_abi_flags(&mut flags, target, true);
        cmd.args(flags);
        cmd
    }

    /// A clang command for `target` with the header pack's include
    /// directories, ready to receive the user's compile arguments.
    pub fn compile_command(&self, target: &Target, cxx: bool) -> Result<Command> {
        // MSVC targets use Microsoft's C++ standard library, from the SDK.
        let libcxx = if cxx && !matches!(target.libc, Libc::Msvc | Libc::Android(_)) {
            Some(data::part_for(target, self.libcxx_pack(target)?.name())?)
        } else {
            None
        };
        let mut cmd = self.command();
        cmd.args(self.target_flags(target, libcxx.as_deref())?);
        Ok(cmd)
    }

    /// Check whether either libc++ pack supports this compiler.
    pub fn check_cxx_version(&self, target: &Target) -> Result<()> {
        self.libcxx_pack(target).map(|_| ())
    }

    /// Select a compatible libc++ without downloading it.
    pub fn libcxx_pack(&self, target: &Target) -> Result<Pack> {
        target.check_cxx_supported()?;
        let line = self.version()?;
        if let Some(ver) = parse_version(&line) {
            let (min, current) = if ver.is_apple() { (15, 17) } else { (16, 20) };
            if ver.major < min {
                let kind = if ver.is_apple() {
                    "Apple clang"
                } else {
                    "clang"
                };
                bail!(
                    "compiling C++ for {target} needs {kind} {min} or newer for libc++, but {} is `{line}`; \
                     install a newer clang or zig, or set CLANG to one",
                    self.exe.display()
                );
            }
            if ver.major < current {
                return Ok(Pack::V18);
            }
        }
        Ok(Pack::Current)
    }
}

#[cfg(test)]
mod tests;
