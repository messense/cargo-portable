//! `cargo portable build --target aarch64-apple-ios[-sim]`: Rust staticlib
//! builds need neither Darwin linker wrappers nor a macOS sysroot.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Toolchain, ios};

use super::cargo;
use crate::cargo_config::CargoConfig;
use crate::cli::{BuildOptions, cargo_flag_value};

pub(crate) fn build(
    target: &ios::Target,
    options: BuildOptions,
    args: &[OsString],
    format: Option<&str>,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
    tc.prepare_std(&target.triple)?;
    let manifest = cargo_flag_value(args, "--manifest-path").map(Path::new);
    let dir = options.target_dir.as_deref();
    let (root, _) = cargo::cargo_dirs(&tc, None, manifest, false, dir, args)?;
    let mut cmd = Command::new(cargo::cargo());
    cmd.args(["build", "--target", &target.triple])
        .env(ios::DEPLOYMENT_ENV, target.version.to_string());
    // Cargo does not fingerprint changes to IPHONEOS_DEPLOYMENT_TARGET.
    let key = target.to_string();
    let build_dir = if options.isolated {
        let dir = root.join("isolated").join(key);
        cmd.arg("--target-dir").arg(&dir);
        dir
    } else {
        root.join(key)
    };
    cargo::capture_artifacts(&mut cmd, format, "iOS archive validation")?;
    cargo::build_dir_args(&mut cmd, &build_dir, args)?;
    let (status, artifacts) = cargo::run_with_artifacts(cmd, format.is_some())?;
    if !status.success() {
        eprintln!("cargo-portable: note: {}", ios::SDK_HINT);
        return Ok(cargo_portable::child_exit_code(status.code()));
    }
    ensure!(artifacts.images.is_empty(), "{}", ios::SDK_HINT);
    let mut found = false;
    for path in artifacts
        .files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "a"))
    {
        ios::Archive::parse(&std::fs::read(path)?)
            .and_then(|archive| archive.check(target, true))
            .with_context(|| format!("invalid {} archive {}", target.triple, path.display()))?;
        if options.audit {
            eprintln!("{:>12} {}: {target}: ok", "Audited", path.display());
        }
        found = true;
    }
    ensure!(
        found,
        "no iOS static library produced; set [lib] crate-type = [\"staticlib\"] in Cargo.toml"
    );
    Ok(ExitCode::SUCCESS)
}
