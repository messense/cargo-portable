//! The GNU/Hurd RPC libraries are unversioned MiG interfaces, separate
//! from the GLIBC_* exports in libc and HTL's libpthread.

use std::collections::BTreeMap;
use std::fs;

use anyhow::{Context, Result};

use crate::cabi::{self, Export};
use crate::elf::Stubs;

pub(super) const ABI: &[u8] = include_bytes!("../../data/hurd-gnu.cabi");

pub(super) fn rpc_stubs(stubs: Stubs<'_>, libs: &BTreeMap<&str, Vec<Export<'_>>>) -> Result<()> {
    for (name, soname) in [
        ("machuser", "libmachuser.so.1"),
        ("hurduser", "libhurduser.so.0.3"),
    ] {
        let exports = libs
            .get(name)
            .with_context(|| format!("missing Hurd library {name}"))?;
        let asm = cabi::stub_asm(exports, stubs.target.is_64_bit(), &[], &[]);
        stubs.link(name, &asm, soname, None)?;
        fs::write(
            stubs.out.join(format!("lib{name}.so")),
            format!("INPUT ( {soname} )\n"),
        )?;
    }
    Ok(())
}
