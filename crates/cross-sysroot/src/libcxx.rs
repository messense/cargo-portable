//! libc++ built once per target (milestone 3).

use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::{Target, Toolchain};

pub fn prepare(_tc: &Toolchain, target: &Target) -> Result<PathBuf> {
    bail!("libc++ for {target} is not implemented yet")
}
