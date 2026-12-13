//! Clang discovery and the compile command line (milestone 3).

use std::process::Command;

use anyhow::{Result, bail};

use crate::{Target, Toolchain};

pub fn command(_tc: &Toolchain, target: &Target, _cxx: bool) -> Result<Command> {
    bail!("compiling C/C++ for {target} is not implemented yet")
}
