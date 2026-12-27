//! Print a measured inventory, independent of SBOM interchange formats.
use anyhow::{Result, ensure};
use cross_sysroot::{Target, Toolchain, musl::inventory};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    ensure!(args.len() == 1, "usage: musl-inventory <target>");
    let target = Target::parse(&args.next().unwrap())?;
    let probe = Toolchain::probe_read_only()?;
    let report = inventory::collect(&probe, &target)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
