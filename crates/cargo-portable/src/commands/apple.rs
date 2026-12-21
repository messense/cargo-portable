//! `cargo portable build` for Apple platforms: Rust staticlib
//! builds need neither Darwin linker wrappers nor a macOS sysroot.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};
use cargo_portable::{Toolchain, apple};

use super::cargo;
use crate::cargo_config::CargoConfig;
use crate::cli::{BuildOptions, cargo_flag_value};

pub(crate) const SDK_HINT: &str = "native dependencies using Apple headers or xcrun and final links need the matching Xcode SDK; cargo-portable only builds Rust staticlib archives for this target";

pub(crate) fn build(
    target: &apple::Target,
    options: BuildOptions,
    args: &[OsString],
    format: Option<&str>,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
    let triple = target.platform.triple;
    tc.prepare_std(triple)?;
    let manifest = cargo_flag_value(args, "--manifest-path").map(Path::new);
    let dir = options.target_dir.as_deref();
    let (root, _) = cargo::cargo_dirs(&tc, None, manifest, false, dir, args)?;
    let mut cmd = Command::new(cargo::cargo());
    cmd.args(["build", "--target", triple])
        .env(target.platform.deployment_env, target.version.to_string());
    // Cargo does not fingerprint changes to the deployment environment variable.
    let key = target.to_string();
    let build_dir = if options.isolated {
        let dir = root.join("isolated").join(key);
        cmd.arg("--target-dir").arg(&dir);
        dir
    } else {
        root.join(key)
    };
    cargo::capture_artifacts(&mut cmd, format, "Apple archive validation")?;
    cargo::build_dir_args(&mut cmd, &build_dir, args)?;
    let (status, artifacts) = cargo::run_with_artifacts(cmd, format.is_some())?;
    if !status.success() {
        eprintln!("cargo-portable: note: {SDK_HINT}");
        return Ok(cargo_portable::child_exit_code(status.code()));
    }
    ensure!(artifacts.images.is_empty(), "{SDK_HINT}");
    let mut found = false;
    for path in artifacts
        .files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "a"))
    {
        apple::Archive::parse(&std::fs::read(path)?)
            .and_then(|archive| archive.check(target, true))
            .with_context(|| format!("invalid {triple} archive {}", path.display()))?;
        if options.audit {
            eprintln!("{:>12} {}: {target}: ok", "Audited", path.display());
        }
        found = true;
    }
    ensure!(
        found,
        "no {} static library produced; set [lib] crate-type = [\"staticlib\"] in Cargo.toml",
        target.platform.name
    );
    Ok(ExitCode::SUCCESS)
}
