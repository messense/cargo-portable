//! `cargo portable sysroot` subcommand implementation.

use std::process::ExitCode;

use anyhow::Result;
use cargo_portable::{Target, cross_sysroot};

use crate::cargo_config::CargoConfig;

pub(crate) fn run(targets: Vec<Target>, config: &CargoConfig) -> Result<ExitCode> {
    let tc = config.toolchain()?;
    for t in &targets {
        let sr = cross_sysroot::prepare_for_targets(&tc, t, &targets)?;
        println!("{}", sr.effective_dir().display());
    }
    Ok(ExitCode::SUCCESS)
}
