//! `rust-std` component resolution, `rustup` installation locking, and `-Zbuild-std` caching.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::{Toolchain, output, run, rustlib_dir};

/// How to supply the standard library, determined without installing it.
pub enum RustStd {
    Installed,
    Install(String),
    Build,
}

impl Toolchain {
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
                let compiler = output(
                    Command::new("rustup")
                        .env(crate::env_vars::RUSTUP_AUTO_INSTALL, "0")
                        .args(["which", "--toolchain", name, "rustc"]),
                )
                .with_context(|| {
                    format!(
                        "cannot locate rustup toolchain for {}; run `rustup target add {triple}` manually",
                        self.sysroot.display()
                    )
                })?;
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
        if !crate::Target::parse(triple).is_ok_and(|t| t.supports_build_std()) {
            return self
                .check_target_installed(triple)
                .map(|()| RustStd::Installed);
        }
        let targets = output(self.rustc_command().arg("--print=target-list"))?;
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
                        .env(crate::env_vars::RUSTUP_AUTO_INSTALL, "0")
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
        let id = crate::cache::hash(output(self.rustc_command().arg("-vV"))?.as_bytes());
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
                .env(crate::env_vars::CARGO_BUILD_BUILD_DIR, work.join("target"))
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
            let lib = rustlib_dir(out, triple);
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
}
