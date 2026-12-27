//! Target expansion and environment setup for Cargo cross-compilation builds.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use cross_sysroot::{Libc, Target, Toolchain, clang::Clang, toolchain::Probe};

use crate::cmake::write_cmake_toolchain;
use crate::universal2::UNIVERSAL2;
use crate::{Libstdcxx, Tool, env_vars, native_prefix, pkg_config, resolve_native_prefix, wrapper};

/// Parse target specs, expanding `universal2-apple-darwin` into both macOS
/// targets and deduplicating by triple while preserving order.
pub fn expand_targets<S: AsRef<str>>(specs: &[S]) -> Result<(Vec<Target>, bool)> {
    let mut universal = false;
    let mut targets: Vec<Target> = Vec::new();
    for spec in specs {
        let target = Target::parse(spec.as_ref())?;
        if matches!(target.libc, Libc::Android(_))
            && let Some(other) = targets
                .iter()
                .find(|t| t.triple == target.triple && **t != target)
        {
            anyhow::bail!(
                "conflicting Android API levels `{other}` and `{target}`; run separately"
            );
        }
        if target.triple == UNIVERSAL2 {
            universal = true;
            for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
                targets.push(Target {
                    triple: triple.into(),
                    ..target.clone()
                });
            }
        } else {
            targets.push(target);
        }
    }
    check_macos_versions(&targets)?;
    let mut seen = std::collections::HashSet::new();
    targets.retain(|t| seen.insert(t.triple.clone()));
    Ok((targets, universal))
}

// rustc reads one MACOSX_DEPLOYMENT_TARGET for the entire Cargo invocation.
fn check_macos_versions(targets: &[Target]) -> Result<()> {
    let mut darwin = targets.iter().filter(|t| t.libc == Libc::Darwin);
    if let Some(first) = darwin.next()
        && let Some(other) = darwin.find(|t| t.macos_version != first.macos_version)
    {
        anyhow::bail!(
            "conflicting macOS deployment targets `{first}` and `{other}`; use the same suffix or run separately"
        );
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct BindgenTarget {
    target: Target,
    sdkroot: Option<PathBuf>,
    native_prefix: Option<PathBuf>,
    cxx_includes: Vec<PathBuf>,
}

/// Rust tool paths selected during setup, before Cargo flag encoding.
#[derive(Clone, Debug)]
pub struct RustTarget {
    pub target: Target,
    pub linker: PathBuf,
    /// Only set when the target uses a different sysroot than the host.
    pub sysroot: Option<PathBuf>,
}

impl RustTarget {
    fn new(target: &Target, dir: &Path, sysroot: Option<PathBuf>) -> Self {
        let linker = match target.libc {
            Libc::Wasi => Tool::WasmLd,
            Libc::Msvc => Tool::LldLink,
            _ => Tool::Cc,
        };
        Self {
            target: target.clone(),
            linker: dir.join(linker.exe_name()),
            sysroot,
        }
    }

    pub fn sysroot_flag(&self) -> Option<String> {
        self.sysroot
            .as_ref()
            .map(|root| format!("--sysroot={}", root.display()))
    }
}

/// Everything plain cargo needs to build for a set of targets: environment
/// variables scoped to each target, and `SDKROOT` off macOS.
#[derive(Clone, Debug)]
pub struct Setup {
    /// Original inputs for callers that need to customize Cargo's flags.
    pub rust_targets: Vec<RustTarget>,
    /// UTF-8 variables. Use [`Setup::apply`] to include a non-UTF-8 `PATH`.
    pub env: Vec<(String, String)>,
    /// `CMAKE_TOOLCHAIN_FILE_<triple>` for each target, naming a CMake
    /// toolchain file next to its wrappers, for `cmake` crates to use.
    pub cmake_env: Vec<(String, String)>,
    /// Wrapper `bin/` directories prepended to `PATH` for target-prefixed cross tools.
    pub path_prepend: Vec<PathBuf>,
    /// Wrapper `bin/` directories appended to `PATH` (for example `*-windows-gnu` `dlltool`).
    pub path_append: Vec<PathBuf>,
    non_utf8_path: Option<OsString>,
    bindgen_targets: Vec<BindgenTarget>,
    clang: Option<Clang>,
    warnings: Vec<&'static str>,
}

impl Setup {
    /// Select the same compiler for the wrapper cache key and its config.
    pub fn detect(targets: &[Target]) -> Result<(Toolchain, Option<Clang>)> {
        Self::detect_with_probe(targets, Toolchain::detect_with_llvm()?)
    }

    pub fn detect_with_probe(
        targets: &[Target],
        rust: Probe<'_>,
    ) -> Result<(Toolchain, Option<Clang>)> {
        Self::detect_with_warning(targets, rust, |_, _| {})
    }

    #[doc(hidden)]
    pub fn detect_with_warning(
        targets: &[Target],
        rust: Probe<'_>,
        warn: impl FnMut(&anyhow::Error, &Path),
    ) -> Result<(Toolchain, Option<Clang>)> {
        let clang = Self::compiler(&rust, targets, warn)?;
        Ok((rust.into_toolchain(), clang))
    }

    fn compiler(
        rust: &Probe<'_>,
        targets: &[Target],
        warn: impl FnMut(&anyhow::Error, &Path),
    ) -> Result<Option<Clang>> {
        // NDK targets have their own compiler even in a mixed invocation.
        for t in targets {
            if !matches!(t.libc, Libc::Android(_)) || cross_sysroot::android::portable_for(t)? {
                return cross_sysroot::clang::for_toolchain(t, rust, warn);
            }
        }
        Ok(None)
    }

    #[doc(hidden)]
    pub fn warnings(&self) -> &[&'static str] {
        &self.warnings
    }

    /// Prepare sysroots and wrappers under `wrapper_root`, linking to the
    /// current executable. Relocate wrappers when Make would split their paths.
    pub fn prepare(tc: &Toolchain, targets: &[Target], wrapper_root: &Path) -> Result<Self> {
        Self::prepare_with_native_prefix(tc, targets, wrapper_root, None)
    }

    /// Overlay a dependency installation on a single target's sysroot.
    pub fn prepare_with_native_prefix(
        tc: &Toolchain,
        targets: &[Target],
        wrapper_root: &Path,
        prefix: Option<&Path>,
    ) -> Result<Self> {
        let clang = Self::compiler(&tc.into(), targets, |_, _| {})?;
        Self::prepare_resolved(tc, targets, wrapper_root, prefix, clang)
    }

    /// Prepare wrappers with the compiler selected by [`Self::detect`].
    pub fn prepare_resolved(
        tc: &Toolchain,
        targets: &[Target],
        wrapper_root: &Path,
        prefix: Option<&Path>,
        clang: Option<Clang>,
    ) -> Result<Self> {
        let exe = std::env::current_exe().context("cannot locate the cargo-portable executable")?;
        Self::prepare_tools(tc, targets, wrapper_root, &exe, prefix, clang)
    }

    /// Prepare sysroots and wrappers under `wrapper_root`, linking to `exe`.
    pub fn prepare_with_exe(
        tc: &Toolchain,
        targets: &[Target],
        wrapper_root: &Path,
        exe: &Path,
    ) -> Result<Self> {
        let clang = Self::compiler(&tc.into(), targets, |_, _| {})?;
        Self::prepare_tools(tc, targets, wrapper_root, exe, None, clang)
    }

    fn prepare_tools(
        tc: &Toolchain,
        targets: &[Target],
        wrapper_root: &Path,
        exe: &Path,
        prefix: Option<&Path>,
        clang: Option<Clang>,
    ) -> Result<Self> {
        anyhow::ensure!(
            prefix.is_none() || targets.len() == 1,
            "--native-prefix requires exactly one target"
        );
        let native_prefix = prefix.map(resolve_native_prefix).transpose()?;
        let (wrapper_root, root_warning) = wrapper::make_root(wrapper_root)?;
        let warnings: Vec<&'static str> = root_warning.into_iter().collect();
        let mut rust_targets = Vec::with_capacity(targets.len());
        let (mut env, mut cmake_env, mut bindgen_targets) = (Vec::new(), Vec::new(), Vec::new());
        check_macos_versions(targets)?;
        // Both universal2 slices share one minimum; ARM64 requires macOS 11.
        if let Some(target) = targets
            .iter()
            .filter(|t| t.libc == Libc::Darwin)
            .max_by_key(|t| t.arch() == "aarch64")
        {
            env.push((
                env_vars::MACOSX_DEPLOYMENT_TARGET.into(),
                target.macos_deployment_target(),
            ));
        }
        let (mut path_prepend, mut path_append) = (Vec::new(), Vec::new());
        let driver = driver_identity(exe, native_prefix.as_deref())?;
        for t in targets {
            let sysroot = cross_sysroot::prepare_for_targets(tc, t, targets)?;
            let android = matches!(t.libc, Libc::Android(_));
            let config = wrapper_config(tc, &sysroot, clang.as_ref(), native_prefix.clone())?;
            let overridden = |key| {
                target_env_keys(key, t, t.triple == tc.host)
                    .iter()
                    .any(|k| std::env::var_os(k).is_some())
            };
            let cross = t.triple != tc.host && !matches!(t.libc, Libc::Msvc | Libc::Wasi);
            let strip = if cross && !overridden("STRIP") {
                wrapper::llvm_tool("llvm-strip")?
            } else {
                None
            };
            let mt = if t.libc == Libc::Msvc {
                wrapper::llvm_tool("llvm-mt")?
            } else {
                None
            };
            // Cargo and cc-rs track the linker and compiler paths, not the
            // adjacent config. Keep previously exported wrappers usable too.
            let serialized = config.serialize()?;
            let key = cross_sysroot::cache::hash(
                format!("{driver}\n{strip:?}\n{mt:?}\n{serialized}").as_bytes(),
            );
            let dir = wrapper_root.join(t.spec()).join(key);
            wrapper::create_serialized(&dir, t, exe, &serialized)?;
            if cross {
                let bin = dir.join("bin");
                wrapper::create_cross_tools(&bin, t, exe)?;
                // LLVM selects its Mach-O editor by executable name. Windows
                // rust-objcopy needs no wrapper to locate libLLVM.
                #[cfg(windows)]
                if t.libc == Libc::Darwin {
                    let objcopy = config.rust_lld.with_file_name("rust-objcopy.exe");
                    if objcopy.is_file() {
                        wrapper::link_exe(&objcopy, &bin.join("install_name_tool.exe"))?;
                    }
                }
                if !path_prepend.contains(&bin) {
                    path_prepend.push(bin);
                }
            }
            // rust-lld needs mt.exe for /manifestinput, even without CMake.
            // Append only this alias so an installed mt.exe still wins.
            if let Some(mt) = &mt {
                let bin = dir.join("bin");
                std::fs::create_dir_all(&bin)?;
                wrapper::link_exe(mt, &bin.join("mt.exe"))?;
                path_append.push(bin);
            }
            let tool_path = |tool: Tool| dir.join(tool.exe_name()).display().to_string();
            let prefix = env_vars::cargo_target_prefix(&t.triple);
            let rust = RustTarget::new(
                t,
                &dir,
                (sysroot.rust_sysroot != tc.sysroot).then_some(sysroot.rust_sysroot),
            );
            if let Some(flag) = rust.sysroot_flag() {
                env.push((format!("{prefix}_RUSTFLAGS"), flag));
            }
            let lower = env_vars::tool_target_suffix(&t.triple);
            // luajit-src looks next to CC before trying the host's strip.
            // Never expose unprefixed strip on PATH or set a global TARGET_STRIP.
            if let Some(strip) = strip {
                let link = dir.join(format!("strip{}", std::env::consts::EXE_SUFFIX));
                wrapper::link_exe(&strip, &link)?;
                env.push((format!("STRIP_{lower}"), link.display().to_string()));
            }
            let sysroot_root = config.sdkroot.as_deref().or(sysroot.dir.as_deref());
            let cmake = dir.join("toolchain.cmake");
            write_cmake_toolchain(
                &cmake,
                t,
                t.triple == tc.host,
                &dir,
                sysroot_root,
                native_prefix.as_deref(),
                mt.as_deref(),
            )?;
            let cmake_var = (
                format!("{}_{lower}", env_vars::CMAKE_TOOLCHAIN_FILE),
                cmake.display().to_string(),
            );
            // CMake cannot configure for Windows clang without the resource
            // compiler and runtime the file names. A prefix also needs
            // the toolchain file to confine discovery to target roots.
            if !android && (native_prefix.is_none() || !overridden(env_vars::CMAKE_TOOLCHAIN_FILE))
            {
                if t.libc == Libc::Msvc || native_prefix.is_some() {
                    env.push(cmake_var);
                } else {
                    cmake_env.push(cmake_var);
                }
            }
            let libdir = native_prefix
                .as_deref()
                .map(pkg_config::libdir)
                .transpose()?;
            let pkg_config_env =
                pkg_config_env_for_target(&tc.host, t, sysroot_root, &dir, libdir, |k| {
                    std::env::var_os(k).is_some()
                });
            if native_prefix.is_none() || !overridden(env_vars::BINDGEN_EXTRA_CLANG_ARGS) {
                bindgen_targets.push(BindgenTarget {
                    target: t.clone(),
                    sdkroot: config.sdkroot,
                    native_prefix: config.native_prefix,
                    cxx_includes: config
                        .libstdcxx
                        .as_ref()
                        .map(|lib| lib.includes.clone())
                        .unwrap_or_default(),
                });
            }
            env.push((
                format!("{prefix}_LINKER"),
                rust.linker.display().to_string(),
            ));
            rust_targets.push(rust);
            let (cc, cxx) = Tool::compilers(t);
            env.push((format!("CC_{lower}"), tool_path(cc)));
            env.push((format!("CXX_{lower}"), tool_path(cxx)));
            env.push((format!("AR_{lower}"), tool_path(Tool::Ar)));
            env.push((format!("RANLIB_{lower}"), tool_path(Tool::Ranlib)));
            if t.libc != Libc::Wasi && !overridden("NM") {
                env.push((format!("NM_{lower}"), tool_path(Tool::Nm)));
            }
            // MSVC objects name Microsoft's C++ library themselves.
            if t.libc != Libc::Msvc && (!android || config.portable_android) {
                let lib = if config.libstdcxx.is_some() {
                    "stdc++"
                } else {
                    "c++"
                };
                env.push((format!("CXXSTDLIB_{lower}"), lib.into()));
            }
            env.extend(pkg_config_env);
            // For MSVC targets, cmake-rs looks for Visual Studio unless told
            // to use Ninja (or NMake), the one generator left elsewhere.
            let generator = format!("{}_{lower}", env_vars::CMAKE_GENERATOR);
            if t.libc == Libc::Msvc
                && std::env::var_os(env_vars::CMAKE_GENERATOR).is_none()
                && std::env::var_os(&generator).is_none()
            {
                env.push((generator, "Ninja".into()));
            }
            append_fallback_tools(t, &wrapper_root, exe, &mut path_append)?;
            // The link driver uses the generated SDK unless the user set
            // SDKROOT. Off macOS, exporting it also
            // stops rustc from asking xcrun to locate the SDK, and
            // no host compiler reads it. On macOS host C compiles (build
            // scripts) need Xcode's SDK, so leave SDKROOT alone there.
            if t.libc == Libc::Darwin
                && !cfg!(target_os = "macos")
                && std::env::var_os(env_vars::SDKROOT).is_none()
                && !env.iter().any(|(k, _)| k == env_vars::SDKROOT)
            {
                env.push((
                    env_vars::SDKROOT.into(),
                    sysroot.dir.as_ref().unwrap().display().to_string(),
                ));
            }
        }
        let mut non_utf8_path = None;
        if !path_prepend.is_empty() || !path_append.is_empty() {
            let joined = join_path_env(
                &path_prepend,
                std::env::var_os(env_vars::PATH).as_deref(),
                &path_append,
            )?;
            match joined.into_string() {
                Ok(path) => env.push((env_vars::PATH.into(), path)),
                Err(path) => non_utf8_path = Some(path),
            }
        }
        Ok(Self {
            rust_targets,
            env,
            cmake_env,
            path_prepend,
            path_append,
            non_utf8_path,
            bindgen_targets,
            clang,
            warnings,
        })
    }

    /// UTF-8 environment variables. Use [`Setup::apply`] for a lossless `PATH`.
    pub fn env_vars(&self) -> Vec<(String, String)> {
        self.env.clone()
    }

    /// `BINDGEN_EXTRA_CLANG_ARGS_<triple>` for each target, computed lazily so
    /// pure Rust builds do not download header pack parts.
    pub fn bindgen_env(&self) -> Result<Vec<(String, String)>> {
        let mut out = Vec::with_capacity(self.bindgen_targets.len());
        for bt in &self.bindgen_targets {
            let mut args = cross_sysroot::clang::bindgen_args(
                &bt.target,
                self.clang.as_ref(),
                bt.sdkroot.as_deref(),
            )?;
            for dir in &bt.cxx_includes {
                args.push("-cxx-isystem".into());
                args.push(dir.display().to_string());
            }
            if let Some(prefix) = &bt.native_prefix {
                args.push("-isystem".into());
                args.push(prefix.join("include").display().to_string());
            }
            out.push(format_bindgen_env(&bt.target, &args));
        }
        Ok(out)
    }

    /// Apply this setup's environment variables to a command.
    pub fn apply(&self, cmd: &mut Command) {
        if let Some(path) = &self.non_utf8_path {
            cmd.env(env_vars::PATH, path);
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
    }
}

// Development builds can share a version. Identify the driver without reading it all.
fn driver_identity(exe: &Path, prefix: Option<&Path>) -> Result<String> {
    let meta = exe.metadata()?;
    let mut driver = format!(
        "{}:{exe:?}:{}:{:?}",
        env!("CARGO_PKG_VERSION"),
        meta.len(),
        meta.modified().ok()
    );
    if let Some(prefix) = prefix {
        driver.push_str("\nnative-prefix:");
        driver.push_str(&native_prefix::fingerprint(prefix)?);
    }
    Ok(driver)
}

fn wrapper_config(
    tc: &Toolchain,
    sysroot: &crate::Sysroot,
    clang: Option<&Clang>,
    prefix: Option<PathBuf>,
) -> Result<wrapper::Config> {
    let ndk = if matches!(sysroot.target.libc, Libc::Android(_)) && !sysroot.portable_android {
        let root = sysroot.dir.as_deref().context("missing NDK sysroot")?;
        let compiler = Clang::new(cross_sysroot::android::tool(root, "clang"))?;
        compiler.version().context("cannot run Android NDK Clang")?;
        Some(compiler)
    } else {
        None
    };
    let mut config = wrapper::Config::new(tc, sysroot, ndk.as_ref().or(clang));
    config.libstdcxx = Libstdcxx::from_env(&sysroot.target)?;
    config.native_prefix = prefix;
    Ok(config)
}

// Installed xcrun and binutils dlltool take precedence over our fallbacks.
fn append_fallback_tools(
    t: &Target,
    root: &Path,
    exe: &Path,
    append: &mut Vec<PathBuf>,
) -> Result<()> {
    #[cfg(target_os = "linux")]
    if t.libc == Libc::Darwin && !append.contains(&root.join("darwin-bin")) {
        let bin = root.join("darwin-bin");
        std::fs::create_dir_all(&bin)?;
        wrapper::link_exe(exe, &bin.join("xcrun"))?;
        append.push(bin);
    }
    if t.libc == Libc::Mingw && !t.is_gnullvm() {
        let bin = root.join("bin");
        wrapper::create_dlltool(&bin, t, exe)?;
        if !append.contains(&bin) {
            append.push(bin);
        }
    }
    Ok(())
}

pub(crate) fn join_path_env(
    prepend: &[PathBuf],
    existing: Option<&OsStr>,
    append: &[PathBuf],
) -> Result<OsString> {
    let mut paths = Vec::with_capacity(prepend.len() + append.len());
    paths.extend(prepend.iter().cloned());
    if let Some(p) = existing {
        paths.extend(std::env::split_paths(p));
    }
    paths.extend(append.iter().cloned());
    std::env::join_paths(paths).context("cannot add to PATH")
}

fn format_bindgen_env(target: &Target, args: &[String]) -> (String, String) {
    let lower = env_vars::tool_target_suffix(&target.triple);
    (
        format!("{}_{lower}", env_vars::BINDGEN_EXTRA_CLANG_ARGS),
        join_bindgen_args(args),
    )
}

fn join_bindgen_args(args: &[String]) -> String {
    args.iter()
        .map(|a| env_vars::posix_quote(a))
        .collect::<Vec<_>>()
        .join(" ")
}

/// In pkg-config-rs and cmake-rs lookup order.
pub fn target_env_keys(key: &str, target: &Target, native: bool) -> [String; 4] {
    let kind = if native { "HOST" } else { "TARGET" };
    [
        format!("{key}_{}", target.triple),
        format!("{key}_{}", env_vars::tool_target_suffix(&target.triple)),
        format!("{kind}_{key}"),
        key.into(),
    ]
}

/// Keep host libraries out of cross builds and pinned glibc sysroots.
/// Even on the host triple, glibc builds use the pack's headers, so finding
/// a system library can leave its consumers without the matching headers.
fn pkg_config_env_for_target(
    host: &str,
    target: &Target,
    sysroot: Option<&Path>,
    wrapper_dir: &Path,
    native_libdir: Option<String>,
    is_env_set: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let native = target.triple == host;
    if native_libdir.is_none() && native && !matches!(target.libc, Libc::Glibc(_)) {
        return Vec::new();
    }
    let lower = env_vars::tool_target_suffix(&target.triple);
    let configured = |key| {
        target_env_keys(key, target, native)
            .iter()
            .any(|k| is_env_set(k))
    };
    let custom_libdir = configured(env_vars::PKG_CONFIG_LIBDIR);
    if custom_libdir && native_libdir.is_none() {
        return Vec::new();
    }
    // Only LIBDIR replaces pkg-config's default host search directories.
    let overlay = native_libdir.is_some();
    let libdir = (
        format!("{}_{lower}", env_vars::PKG_CONFIG_LIBDIR),
        native_libdir.unwrap_or_default(),
    );
    if !overlay
        && (configured(env_vars::PKG_CONFIG_PATH) || configured(env_vars::PKG_CONFIG_SYSROOT_DIR))
    {
        return vec![libdir];
    }
    let mut env = Vec::new();
    // Installed .pc files already contain the final absolute prefix.
    if !overlay {
        env.push((
            format!("{}_{lower}", env_vars::PKG_CONFIG_SYSROOT_DIR),
            sysroot.unwrap_or(wrapper_dir).display().to_string(),
        ));
    }
    if !custom_libdir {
        env.push(libdir);
    }
    // Our pkg-config explains a library it cannot find, unless the user
    // chose another pkg-config.
    if !configured(env_vars::PKG_CONFIG) {
        env.push((
            format!("{}_{lower}", env_vars::PKG_CONFIG),
            wrapper_dir
                .join(Tool::PkgConfig.exe_name())
                .display()
                .to_string(),
        ));
    }
    env
}

#[cfg(test)]
mod tests {
    use cross_sysroot::GlibcVersion;

    use super::*;

    #[test]
    fn universal2_builds_both_macos_targets_once() {
        let (targets, universal) =
            expand_targets(&["universal2-apple-darwin", "x86_64-apple-darwin"]).unwrap();
        let triples: Vec<_> = targets.iter().map(|t| t.triple.as_str()).collect();
        assert_eq!(triples, ["aarch64-apple-darwin", "x86_64-apple-darwin"]);
        assert!(universal);
    }

    #[test]
    fn darwin_targets_share_one_deployment_pin() {
        let spec = "universal2-apple-darwin.12.0";
        let (targets, universal) = expand_targets(&[spec]).unwrap();
        assert!(universal);
        assert_eq!(targets[0].spec(), "aarch64-apple-darwin.12.0");
        assert_eq!(targets[1].spec(), "x86_64-apple-darwin.12.0");
        assert!(expand_targets(&[spec, "x86_64-apple-darwin.13.0"]).is_err());
        assert!(expand_targets(&["x86_64-apple-darwin", spec]).is_err());
    }

    #[test]
    fn android_api_conflicts_are_not_silently_deduplicated() {
        assert!(expand_targets(&["i686-linux-android.21", "i686-linux-android.30"]).is_err());
    }

    #[test]
    fn expand_targets_deduplicates_preserving_order() {
        let (targets, universal) = expand_targets(&[
            "x86_64-unknown-linux-gnu.2.17",
            "aarch64-unknown-linux-musl",
            "x86_64-unknown-linux-gnu.2.28",
        ])
        .unwrap();
        let triples: Vec<_> = targets.iter().map(|t| t.triple.as_str()).collect();
        assert_eq!(
            triples,
            ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-musl"]
        );
        assert_eq!(targets[0].glibc(), Some(GlibcVersion::new(2, 17, 0)));
        assert!(!universal);
    }

    /// Minimal POSIX shlex splitter for verifying `join_bindgen_args` round-trips.
    fn shlex_split(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut has = false;
        let mut in_single = false;
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if in_single {
                if c == '\'' {
                    in_single = false;
                } else {
                    cur.push(c);
                }
            } else {
                match c {
                    '\'' => {
                        in_single = true;
                        has = true;
                    }
                    '\\' => {
                        if let Some(n) = chars.next() {
                            cur.push(n);
                            has = true;
                        }
                    }
                    c if c.is_whitespace() => {
                        if has {
                            out.push(std::mem::take(&mut cur));
                            has = false;
                        }
                    }
                    c => {
                        cur.push(c);
                        has = true;
                    }
                }
            }
        }
        assert!(!in_single, "unterminated single quote in {s:?}");
        if has {
            out.push(cur);
        }
        out
    }

    #[test]
    fn bindgen_args_posix_quoting_round_trips() {
        let args: Vec<String> = [
            "--no-default-config",
            "--target=aarch64-unknown-linux-gnu",
            "-isystem",
            "/path/with spaces/include",
            r"C:\Users\Alice Smith\pack\include",
            "/path/it's/weird$dir\"x\"",
            "",
            "-D__GLIBC_MINOR__=28",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let joined = join_bindgen_args(&args);
        assert!(joined.contains("'/path/with spaces/include'"));
        assert!(joined.contains(r"'C:\Users\Alice Smith\pack\include'"));
        assert!(joined.contains("'/path/it'\\''s/weird$dir\"x\"'"));
        assert_eq!(shlex_split(&joined), args);
    }

    #[test]
    fn setup_bindgen_env_formats_key_and_works_with_or_without_clang() {
        // Only the child sees the fixture pack, even with parallel libtest workers.
        const CHILD: &str = "CARGO_PORTABLE_BINDGEN_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let temp = tempfile::Builder::new()
                .prefix("cp bindgen data-")
                .tempdir()
                .unwrap();
            let dir = temp.path();
            std::fs::create_dir_all(dir.join("parts")).unwrap();
            std::fs::create_dir_all(dir.join("include/aarch64-linux-gnu")).unwrap();
            std::fs::create_dir_all(dir.join("include/generic-glibc")).unwrap();
            std::fs::write(dir.join("parts/linux"), "0.17.1-3\n").unwrap();

            let status = Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(std::thread::current().name().unwrap())
                .env(CHILD, "1")
                .env(env_vars::CARGO_PORTABLE_DATA, dir)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        let target = Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap();
        let setup_no_clang = Setup {
            rust_targets: vec![],
            env: vec![],
            cmake_env: vec![],
            path_prepend: vec![],
            path_append: vec![],
            non_utf8_path: None,
            bindgen_targets: vec![BindgenTarget {
                target: target.clone(),
                sdkroot: None,
                native_prefix: None,
                cxx_includes: vec![],
            }],
            clang: None,
            warnings: vec![],
        };
        let vars = setup_no_clang.bindgen_env().unwrap();
        assert_eq!(vars.len(), 1);
        assert_eq!(
            vars[0].0,
            "BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu"
        );
        let parsed = shlex_split(&vars[0].1);
        assert!(!parsed.contains(&"--no-default-config".into()));
        assert!(parsed.contains(&"--target=aarch64-unknown-linux-gnu".into()));
        assert!(parsed.contains(&"-D__GLIBC_MINOR__=17".into()));
        assert!(
            parsed
                .iter()
                .any(|a| a.ends_with("include/aarch64-linux-gnu") && a.contains("cp bindgen data"))
        );

        let setup_with_clang = Setup {
            clang: Some(Clang::from_parts(
                PathBuf::from("clang"),
                None,
                Some("clang version 20.1.0".into()),
            )),
            ..setup_no_clang
        };
        let vars_with_clang = setup_with_clang.bindgen_env().unwrap();
        let parsed_with_clang = shlex_split(&vars_with_clang[0].1);
        assert_eq!(
            parsed_with_clang.first().map(String::as_str),
            Some("--no-default-config")
        );
    }

    #[test]
    fn pkg_config_guard_handles_host_cross_and_user_overrides() {
        let host = "x86_64-unknown-linux-gnu";
        let cross = Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap();
        let host_target = Target::parse(host).unwrap();
        let sysroot = Path::new("/cache/sysroot");
        let wrapper_dir = Path::new("/target/cargo-portable/aarch64-unknown-linux-gnu.2.17");
        let pkg_config = wrapper_dir
            .join(Tool::PkgConfig.exe_name())
            .display()
            .to_string();

        // The host triple still uses a generated glibc sysroot, even when
        // the caller leaves the glibc version at its default.
        for spec in [host, "x86_64-unknown-linux-gnu.2.17"] {
            let target = Target::parse(spec).unwrap();
            assert_eq!(
                pkg_config_env_for_target(host, &target, Some(sysroot), wrapper_dir, None, |_| {
                    false
                }),
                vec![
                    (
                        "PKG_CONFIG_SYSROOT_DIR_x86_64_unknown_linux_gnu".into(),
                        "/cache/sysroot".into()
                    ),
                    (
                        "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu".into(),
                        String::new()
                    ),
                    (
                        "PKG_CONFIG_x86_64_unknown_linux_gnu".into(),
                        pkg_config.clone()
                    ),
                ]
            );
        }
        assert_eq!(
            pkg_config_env_for_target(host, &host_target, Some(sysroot), wrapper_dir, None, |k| {
                k == "HOST_PKG_CONFIG_PATH"
            }),
            vec![(
                "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_gnu".into(),
                String::new()
            )]
        );
        assert!(
            pkg_config_env_for_target(host, &host_target, Some(sysroot), wrapper_dir, None, |k| {
                k == "PKG_CONFIG_LIBDIR_x86_64-unknown-linux-gnu"
            })
            .is_empty()
        );
        let mac = Target::parse("aarch64-apple-darwin").unwrap();
        assert!(
            pkg_config_env_for_target(&mac.triple, &mac, Some(sysroot), wrapper_dir, None, |_| {
                false
            })
            .is_empty()
        );

        // Cross builds with a sysroot export SYSROOT_DIR=<sysroot> and LIBDIR="".
        assert_eq!(
            pkg_config_env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |_| false),
            vec![
                (
                    "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu".into(),
                    "/cache/sysroot".into(),
                ),
                (
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new(),
                ),
                (
                    "PKG_CONFIG_aarch64_unknown_linux_gnu".into(),
                    pkg_config.clone()
                ),
            ]
        );

        // Cross builds without a sysroot fall back to the wrapper directory.
        assert_eq!(
            pkg_config_env_for_target(host, &cross, None, wrapper_dir, None, |_| false),
            vec![
                (
                    "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu".into(),
                    wrapper_dir.display().to_string(),
                ),
                (
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new(),
                ),
                (
                    "PKG_CONFIG_aarch64_unknown_linux_gnu".into(),
                    pkg_config.clone()
                ),
            ]
        );

        // PATH adds to the default directories and SYSROOT_DIR only rewrites paths.
        for key in [
            "PKG_CONFIG_PATH_aarch64_unknown_linux_gnu",
            "PKG_CONFIG_SYSROOT_DIR_aarch64_unknown_linux_gnu",
            "PKG_CONFIG_PATH",
            "PKG_CONFIG_SYSROOT_DIR",
        ] {
            assert_eq!(
                pkg_config_env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| k
                    == key),
                vec![(
                    "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu".into(),
                    String::new()
                )],
                "{key}"
            );
        }
        for key in [
            "PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu",
            "TARGET_PKG_CONFIG_LIBDIR",
            "PKG_CONFIG_LIBDIR",
        ] {
            assert!(
                pkg_config_env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| k
                    == key
                    || k == "PKG_CONFIG_PATH")
                .is_empty(),
                "expected {key} to suppress pkg-config guard"
            );
        }

        // An unrelated target's pkg-config var does not suppress this target's guard.
        assert_eq!(
            pkg_config_env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| {
                k == "PKG_CONFIG_LIBDIR_x86_64_unknown_linux_musl"
            })
            .len(),
            3
        );

        // Choosing another pkg-config keeps the guard but not ours.
        for key in [
            "PKG_CONFIG",
            "TARGET_PKG_CONFIG",
            "PKG_CONFIG_aarch64-unknown-linux-gnu",
            "PKG_CONFIG_aarch64_unknown_linux_gnu",
        ] {
            let env =
                pkg_config_env_for_target(host, &cross, Some(sysroot), wrapper_dir, None, |k| {
                    k == key
                });
            assert_eq!(env.len(), 2, "{key}");
            assert!(
                env.iter()
                    .all(|(k, _)| k.starts_with("PKG_CONFIG_SYSROOT_DIR_")
                        || k.starts_with("PKG_CONFIG_LIBDIR_"))
            );
        }
    }

    #[test]
    fn join_path_env_orders_prepend_existing_and_append() {
        let prepend = vec![PathBuf::from("/prep/first"), PathBuf::from("/prep/second")];
        let append = vec![PathBuf::from("/app/first"), PathBuf::from("/app/second")];
        let existing =
            std::env::join_paths([Path::new("/usr/local/bin"), Path::new("/usr/bin")]).unwrap();

        let with_existing = join_path_env(&prepend, Some(&existing), &append).unwrap();
        let entries: Vec<PathBuf> = std::env::split_paths(&with_existing).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from("/prep/first"),
                PathBuf::from("/prep/second"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/app/first"),
                PathBuf::from("/app/second"),
            ]
        );

        let without_existing = join_path_env(&prepend, None, &append).unwrap();
        let entries: Vec<PathBuf> = std::env::split_paths(&without_existing).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from("/prep/first"),
                PathBuf::from("/prep/second"),
                PathBuf::from("/app/first"),
                PathBuf::from("/app/second"),
            ]
        );
    }
}
