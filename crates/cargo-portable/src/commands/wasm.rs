//! Freestanding Wasm uses rustc's linker and target features, without a C sysroot.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cargo_portable::Toolchain;

use super::cargo;
use crate::cargo_config::CargoConfig;
use crate::cli::{BuildOptions, cargo_flag_value};

pub(crate) const TARGETS: [&str; 2] = [cargo_portable::DriverArgs::WASM, "wasm32v1-none"];

pub(crate) fn run(
    subcommand: &str,
    mut targets: Vec<String>,
    options: BuildOptions,
    args: &[OsString],
    config: &CargoConfig,
) -> Result<ExitCode> {
    let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
    let mut cmd = Command::new(cargo::cargo());
    cmd.arg(subcommand);
    targets.sort();
    targets.dedup();
    for triple in &targets {
        tc.prepare_std(triple)?;
    }
    let isolated = if options.isolated {
        let manifest = cargo_flag_value(args, "--manifest-path").map(Path::new);
        let (root, _) = cargo::cargo_dirs(
            &tc,
            None,
            manifest,
            false,
            options.target_dir.as_deref(),
            args,
        )?;
        Some(root.join("isolated").join(targets.join("+")))
    } else {
        None
    };
    cargo::target_args(
        &mut cmd,
        subcommand,
        targets.iter().map(String::as_str),
        args,
        isolated.as_deref(),
    )?;
    let status = cmd.status().context("failed to run cargo")?;
    Ok(cargo_portable::child_exit_code(status.code()))
}
