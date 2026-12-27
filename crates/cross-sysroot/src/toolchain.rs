//! The rustup toolchain: `rustc` as the assembler and compiler for every
//! target, and `rust-lld` as the linker.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

#[cfg(unix)]
mod driver;

/// How to supply the standard library, determined without installing it.
pub enum RustStd {
    Installed,
    Install(String),
    Build,
}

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
    fn parse(vv: &str) -> Self {
        let known = |key| version_field(vv, key).filter(|s| !s.is_empty() && s != "unknown");
        Self {
            commit: known("commit-hash:"),
            llvm: known("LLVM version:"),
        }
    }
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
        let vv = output(
            Command::new(&self.tc.rustc)
                .env("RUSTUP_AUTO_INSTALL", "0")
                .arg("-vV"),
        )?;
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
            cmd.env("RUSTUP_AUTO_INSTALL", "0");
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

    /// The target's standard library directory (`lib/rustlib/<target>/lib`).
    pub fn target_libdir(&self, triple: &str) -> PathBuf {
        self.target_root
            .as_ref()
            .unwrap_or(&self.sysroot)
            .join("lib/rustlib")
            .join(triple)
            .join("lib")
    }

    /// Check the active distribution without installing components or writing
    /// to the cache. A missing installed component is not a tier-three target.
    pub fn needs_build_std(&self, target: &crate::Target) -> Result<bool> {
        Ok(matches!(self.rust_std(&target.triple)?, RustStd::Build))
    }

    pub(crate) fn read_channel_manifest(&self) -> Result<toml::Table> {
        let manifest = self
            .sysroot
            .join("lib/rustlib/multirust-channel-manifest.toml");
        let text =
            fs::read_to_string(manifest).context("reading installed rustup channel manifest")?;
        Ok(toml::from_str(&text)?)
    }

    pub(crate) fn channel_pkg_targets<'a>(
        channel: &'a toml::Table,
        package: &str,
    ) -> Result<&'a toml::Table> {
        channel
            .get("pkg")
            .and_then(|p| p.get(package))
            .and_then(|p| p.get("target"))
            .and_then(toml::Value::as_table)
            .with_context(|| format!("missing {package} targets in rustup channel manifest"))
    }

    pub fn rust_std(&self, triple: &str) -> Result<RustStd> {
        if self.target_libdir(triple).is_dir() {
            return Ok(RustStd::Installed);
        }
        let rustlib = self.sysroot.join("lib/rustlib");
        // Consult the selected toolchain, not rustup's default channel. A
        // custom compiler without distribution metadata can still build std.
        if rustlib.join("multirust-channel-manifest.toml").is_file() {
            let dist = self.read_channel_manifest()?;
            let targets = Self::channel_pkg_targets(&dist, "rust-std")?;
            if targets
                .get(triple)
                .and_then(|t| t.get("available"))
                .and_then(toml::Value::as_bool)
                == Some(true)
            {
                anyhow::ensure!(
                    !crate::download::offline()?,
                    "rust-std for {triple} is missing offline; run `rustup target add {triple}` online first"
                );
                // A copied sysroot can have the same manifest and directory
                // name as a managed toolchain. Never modify the latter for it.
                let name = self
                    .sysroot
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("invalid Rust sysroot")?;
                let compiler = output(Command::new("rustup").env("RUSTUP_AUTO_INSTALL", "0")
                    .args(["which", "--toolchain", name, "rustc"]))
                    .with_context(|| format!("cannot locate rustup toolchain for {}; run `rustup target add {triple}` manually", self.sysroot.display()))?;
                let root = Path::new(compiler.trim())
                    .ancestors()
                    .nth(2)
                    .context("invalid rustup compiler path")?;
                anyhow::ensure!(
                    root.canonicalize()? == self.sysroot.canonicalize()?,
                    "rustup toolchain {name} does not match {}; install {triple} manually",
                    self.sysroot.display()
                );
                return Ok(RustStd::Install(name.to_owned()));
            }
        }
        if !(triple.contains("-linux-gnu")
            || triple.ends_with("-hurd-gnu")
            || triple.contains("-linux-musl")
            || matches!(
                triple,
                "riscv64-linux-android"
                    | "aarch64-unknown-illumos"
                    | "loongarch64-unknown-linux-ohos"
            )
            || triple.ends_with("-haiku")
            || triple.ends_with("bsd")
            || triple.ends_with("-dragonfly")
            || triple.ends_with("-netbsd-eabihf"))
            || !crate::Target::supported_triples().any(|t| t == triple)
        {
            return self
                .check_target_installed(triple)
                .map(|()| RustStd::Installed);
        }
        let targets = output(
            Command::new(&self.rustc)
                .env("RUSTUP_AUTO_INSTALL", "0")
                .arg("--print=target-list"),
        )?;
        anyhow::ensure!(
            targets.lines().any(|t| t == triple),
            "rustc {} does not recognize `{triple}`",
            self.release
        );
        anyhow::ensure!(
            self.release.contains("nightly"),
            "no prebuilt std for `{triple}`; build-std requires nightly: rustup toolchain install nightly --component rust-src; use cargo +nightly portable"
        );
        anyhow::ensure!(
            rustlib.join("src/rust/library/Cargo.lock").is_file(),
            "build-std for `{triple}` needs rust-src; run `rustup component add rust-src --toolchain {}`",
            self.sysroot
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        );
        Ok(RustStd::Build)
    }

    pub fn prepare_std(&self, triple: &str) -> Result<PathBuf> {
        // `rustup target add` rewrites the channel manifest and creates the
        // target directory before it is ready, but leaves rustc's manifest alone.
        let manifest = self
            .sysroot
            .join("lib/rustlib")
            .join(format!("manifest-rustc-{}", self.host));
        let lock = match fs::File::open(&manifest) {
            Ok(file) => {
                file.lock_shared()?;
                Some(file)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        match self.rust_std(triple)? {
            RustStd::Installed => {}
            RustStd::Install(name) => {
                let lock = lock.with_context(|| format!("missing {}", manifest.display()))?;
                lock.unlock()?;
                lock.lock()?;
                if !self.target_libdir(triple).is_dir() {
                    crate::reporter::status(format_args!(
                        "installing {triple} for {name} with rustup"
                    ));
                    run(Command::new("rustup")
                        .env("RUSTUP_AUTO_INSTALL", "0")
                        .args(["target", "add", "--toolchain", &name, triple]))?;
                    self.check_target_installed(triple)?;
                }
            }
            RustStd::Build => {
                drop(lock);
                return self.build_std(triple);
            }
        }
        Ok(self.target_root.as_ref().unwrap_or(&self.sysroot).clone())
    }

    /// Sysroot generation itself needs core before the user's Cargo can run.
    fn build_std(&self, triple: &str) -> Result<PathBuf> {
        let id = crate::cache::hash(output(Command::new(&self.rustc).arg("-vV"))?.as_bytes());
        crate::cache::entry(&format!("rust-std/{triple}-{id}-v5"), |out| {
            crate::reporter::status(format_args!("building std for {triple}"));
            let work = out.join("work");
            fs::create_dir(&work)?;
            // Like rustup's std: bitcode for LTO builds, and compiler_builtins
            // with one object per intrinsic, since C-only links pull single
            // helpers out of it without std.
            fs::write(
                work.join("Cargo.toml"),
                r#"cargo-features = ["profile-rustflags"]
[workspace]
[package]
name = "portable_std"
version = "0.0.0"
edition = "2021"
[lib]
path = "lib.rs"
[profile.release]
rustflags = ["-Cembed-bitcode=yes"]
[profile.release.package.compiler_builtins]
codegen-units = 10000
rustflags = ["-Cembed-bitcode=yes"]
# Match rust-src's library/Cargo.toml even when std supports unwinding.
[profile.release.package.panic_abort]
rustflags = ["-Cembed-bitcode=yes", "-Cpanic=abort"]
"#,
            )?;
            fs::write(work.join("lib.rs"), "")?;
            let messages = output(
                Command::new(
                    self.sysroot
                        .join("bin")
                        .join(format!("cargo{}", std::env::consts::EXE_SUFFIX)),
                )
                .current_dir(&work)
                .env(crate::env_vars::RUSTC, &self.rustc)
                // Cargo runs in the cache, outside the invoking project's config tree.
                .envs(
                    crate::download::configured_offline()?
                        .map(|value| (crate::env_vars::CARGO_NET_OFFLINE, value.to_string())),
                )
                // One cached std serves all application profiles, including debug.
                .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "3")
                .env("CARGO_PROFILE_RELEASE_PANIC", "unwind")
                .env(crate::env_vars::CARGO_ENCODED_RUSTFLAGS, "")
                .env("CARGO_BUILD_BUILD_DIR", work.join("target"))
                .args([
                    "build",
                    "--release",
                    "--lib",
                    "-Zbuild-std=std,panic_abort,test",
                    "--message-format=json-render-diagnostics",
                    "--target",
                    triple,
                    "--target-dir",
                    "target",
                ]),
            )?;
            let lib = out.join("lib/rustlib").join(triple).join("lib");
            fs::create_dir_all(&lib)?;
            // Cargo's output layout varies across nightlies. Use the reported
            // artifacts, including split metadata required by newer rustc.
            for line in messages.lines() {
                let msg: serde_json::Value = serde_json::from_str(line)?;
                if msg["target"]["name"] == "portable_std" {
                    continue;
                }
                if let Some(files) = msg["filenames"].as_array() {
                    for path in files.iter().filter_map(|v| v.as_str()).map(Path::new) {
                        if path
                            .extension()
                            .is_some_and(|e| e == "rlib" || e == "rmeta")
                        {
                            fs::copy(path, lib.join(path.file_name().unwrap()))?;
                        }
                    }
                }
            }
            fs::remove_dir_all(work)?;
            Ok(())
        })
    }

    /// Check that `rustup target add <triple>` has been run.
    pub fn check_target_installed(&self, triple: &str) -> Result<()> {
        if !self.target_libdir(triple).is_dir() {
            bail!(
                "the Rust standard library for `{triple}` is not installed for rustc {} ({}); run `rustup target add {triple}` in the project directory",
                self.release,
                self.sysroot.display()
            );
        }
        Ok(())
    }

    /// Compile a `#![no_std]` Rust source to an object file for `triple`.
    /// Assembly goes through `core::arch::global_asm!`, which makes rustc a
    /// full assembler for every architecture Rust supports.
    pub fn compile_obj(&self, triple: &str, src: &str, dir: &Path, name: &str) -> Result<PathBuf> {
        let rs = dir.join(format!("{name}.rs"));
        let mut cmd = Command::new(&self.rustc);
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

/// Start a `rust-lld` command. On macOS, point `DYLD_FALLBACK_LIBRARY_PATH` at
/// the toolchain's `lib/` directory so `rust-lld` in Rust 1.98.0–1.99.0 finds
/// `libLLVM.dylib` when invoked directly outside rustup (rust-lang/rust#163947).
pub fn lld_command(rust_lld: &Path) -> Command {
    let mut cmd = Command::new(rust_lld);
    if cfg!(target_os = "macos")
        && let Some(libdir) = rust_lld.ancestors().nth(4).filter(|d| d.is_dir())
    {
        let mut paths = vec![libdir.to_path_buf()];
        if let Some(existing) = std::env::var_os("DYLD_FALLBACK_LIBRARY_PATH") {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("DYLD_FALLBACK_LIBRARY_PATH", joined);
        }
    }
    cmd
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

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

/// Find an executable on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).find_map(|dir| {
        let p = dir.join(name);
        if executable(&p) {
            return Some(p);
        }
        let exe = dir.join(format!("{name}.exe"));
        executable(&exe).then_some(exe)
    })
}

/// Find a GNU `ld` executable on `PATH` supporting `emulation`.
pub fn find_bfd(emulation: &str) -> Result<PathBuf> {
    let candidates: &[&str] = match emulation {
        "elf32_sparc" => &["sparc-linux-gnu-ld", "sparc64-linux-gnu-ld", "ld.bfd", "ld"],
        _ => &["ld.bfd", "ld"],
    };
    for name in candidates {
        let Some(path) = which(name) else {
            continue;
        };
        if supports_bfd_emulation(&path, emulation) {
            return Ok(path);
        }
    }
    bail!(
        "requires GNU ld with {emulation} emulation on PATH (for example `sparc-linux-gnu-ld`, `sparc64-linux-gnu-ld`, or multiarch `ld.bfd`)"
    )
}

/// Whether `ld` is a GNU `ld` that reports `emulation` in `ld -V`.
pub fn supports_bfd_emulation(ld: &Path, emulation: &str) -> bool {
    let Ok(out) = Command::new(ld).arg("-V").output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.split_whitespace().any(|tok| tok == emulation)
}

/// The newest `<name>-NN` on `PATH` (as Debian installs LLVM tools), else
/// `<name>`.
pub fn which_versioned(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let prefix = format!("{name}-");
    let mut best: Option<(u32, PathBuf)> = None;
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let file = e.file_name();
            let file = file.to_string_lossy();
            let stem = file.strip_suffix(".exe").unwrap_or(&file);
            if let Some(v) = stem
                .strip_prefix(&prefix)
                .and_then(|v| v.parse::<u32>().ok())
                && best.as_ref().is_none_or(|b| v > b.0)
                && executable(&e.path())
            {
                best = Some((v, e.path()));
            }
        }
    }
    best.map(|b| b.1).or_else(|| which(name))
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn lld_command_sets_dyld_fallback_to_sysroot_lib() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bin = root.join("lib/rustlib/aarch64-apple-darwin/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let lld = bin.join("rust-lld");
        let cmd = lld_command(&lld);
        let dyld = cmd
            .get_envs()
            .find_map(|(k, v)| (k == "DYLD_FALLBACK_LIBRARY_PATH").then_some(v?))
            .expect("DYLD_FALLBACK_LIBRARY_PATH should be set on macOS");
        let dirs: Vec<PathBuf> = std::env::split_paths(dyld).collect();
        assert_eq!(dirs[0], root.join("lib"));
    }
}
