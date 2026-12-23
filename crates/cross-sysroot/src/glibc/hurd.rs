//! The GNU/Hurd RPC libraries are unversioned MiG interfaces, separate
//! from the GLIBC_* exports in libc and HTL's libpthread.

use std::fs;

use anyhow::Result;

use crate::elf::{self, Stubs};

pub(super) const ABI: &[u8] = include_bytes!("../../data/hurd.abilists");

fn exports(ptr64: bool) -> [&'static str; 2] {
    if ptr64 {
        [
            include_str!("../../data/x86_64-machuser.txt"),
            include_str!("../../data/x86_64-hurduser.txt"),
        ]
    } else {
        [
            include_str!("../../data/i686-machuser.txt"),
            include_str!("../../data/i686-hurduser.txt"),
        ]
    }
}

pub(super) fn hash(ptr64: bool) -> String {
    let [mach, hurd] = exports(ptr64);
    crate::cache::hash_parts([ABI, mach.as_bytes(), hurd.as_bytes()])
}

pub(super) fn rpc_stubs(stubs: Stubs<'_>) -> Result<()> {
    let [mach, hurd] = exports(stubs.target.is_64_bit());
    for (name, soname, symbols) in [
        ("machuser", "libmachuser.so.1", mach),
        ("hurduser", "libhurduser.so.0.3", hurd),
    ] {
        let mut asm = String::new();
        for line in symbols.lines() {
            if let Some((symbol, size)) = line.split_once(' ') {
                let size = size.parse()?;
                asm.push_str(".data\n");
                elf::object(&mut asm, symbol, size, size);
            } else {
                asm.push_str(".text\n");
                elf::function(&mut asm, line);
            }
        }
        stubs.link(name, &asm, soname, None)?;
        fs::write(
            stubs.out.join(format!("lib{name}.so")),
            format!("INPUT ( {soname} )\n"),
        )?;
    }
    Ok(())
}
