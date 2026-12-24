//! Link-only ELF definitions for a selected library snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use anyhow::{Result, ensure};

use super::{Export, Kind, Library};

/// Check the selected outputs before starting any parallel linker jobs. Reserve
/// archive and CRT suffixes, and use case-insensitive names on every host.
pub(crate) fn check_outputs(
    libs: &BTreeMap<&str, Library<'_>>,
    script: impl Fn(&str, &str) -> bool,
    reserved: &[&str],
) -> Result<()> {
    let mut paths: BTreeSet<_> = ["work", "lld", "libgcc_s.so", "libgcc_s.so.1"]
        .into_iter()
        .chain(reserved.iter().copied())
        .map(str::to_ascii_lowercase)
        .collect();
    let mut names = BTreeSet::new();
    let mut remaining = super::MAX_BODY;
    for (&name, lib) in libs {
        // The library key also forms part of rustc's --crate-name.
        ensure!(
            !name.contains(['.', '$']),
            "unsupported CABI library name {name}"
        );
        let soname = lib.soname.to_ascii_lowercase();
        ensure!(
            names.insert(name.to_ascii_lowercase())
                && !soname.ends_with(['.', ' '])
                && !soname.ends_with(".a")
                && !soname.ends_with(".o")
                && paths.insert(soname),
            "invalid or conflicting CABI output for {name}: {}",
            lib.soname
        );
        if script(name, lib.soname) {
            ensure!(
                paths.insert(format!("lib{}.so", name.to_ascii_lowercase())),
                "conflicting CABI script for {name}"
            );
        }
        for e in &lib.exports {
            for token in [Some(e.name), e.version].into_iter().flatten() {
                ensure!(
                    token != "." && !token.starts_with(".L") && !token.starts_with('$'),
                    "unsupported CABI assembler token {token}"
                );
                remaining = remaining
                    .checked_sub(token.len())
                    .ok_or_else(|| anyhow::anyhow!("CABI emission resource limit"))?;
            }
        }
    }
    Ok(())
}

/// ELF labels include historical versions older than the first snapshot.
pub(crate) fn version_script<'a>(labels: impl Iterator<Item = &'a str>) -> String {
    labels
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|v| format!("{v} {{ }};\n"))
        .collect()
}

pub(crate) fn stub_asm(exports: &[Export<'_>], ptr64: bool, data_references: &[&str]) -> String {
    let (word, word_align) = if ptr64 { (".quad", 8) } else { (".long", 4) };
    let mut text = String::from(".text\n");
    let mut data = String::from(".data\n");
    let mut tls = String::new();
    // References to startup definitions force executable exports without text relocations.
    for name in data_references {
        let _ = writeln!(data, ".balign {word_align}\n.globl {name}\n{word} {name}");
    }

    // Family policy may remove even the minimum definition of a group.
    let mut owners = BTreeMap::new();
    let sym_name = |i: usize, export: &Export<'_>| {
        if export.version.is_some() {
            format!("__cabi_{i}")
        } else {
            export.name.to_owned()
        }
    };

    for (i, export) in exports.iter().enumerate() {
        let (asm, ty, size) = match export.kind {
            Kind::Function => (&mut text, "%function", None),
            Kind::Object(n) => (&mut data, "%object", Some(n)),
            Kind::Tls(n) => (&mut tls, "%tls_object", Some(n)),
        };
        let bind = if export.weak { "weak" } else { "globl" };
        let name = sym_name(i, export);
        // Linkers infer copy-relocation alignment from the stub. Keep 8-byte
        // alignment for 64-bit objects on 32-bit targets and 16-byte alignment
        // for max_align_t / SIMD-width objects such as __tzname and in6addr_any.
        let align = match export.kind {
            Kind::Object(16..) => 16,
            Kind::Object(8..) => 8,
            _ => word_align,
        };
        let _ = writeln!(asm, ".balign {align}\n.{bind} {name}\n.type {name}, {ty}");
        if export.protected {
            let _ = writeln!(asm, ".protected {name}");
        }
        if let Some(version) = export.version {
            let at = if export.default { "@@" } else { "@" };
            let _ = writeln!(asm, ".symver {name}, {}{at}{version}, remove", export.name);
        }
        let owner = export.storage.map(|id| *owners.entry(id).or_insert(i));
        if let Some(target_idx) = owner.filter(|&idx| idx != i) {
            let target_sym = sym_name(target_idx, &exports[target_idx]);
            let n = size.unwrap_or(0);
            let _ = writeln!(asm, ".size {name}, {n}\n.set {name}, {target_sym}");
        } else if let Some(n) = size {
            let _ = writeln!(asm, ".size {name}, {n}\n{name}: .fill {}, 1, 0", n.max(1));
        } else {
            let _ = writeln!(asm, "{name}: {word} 0");
        }
    }
    text.push_str(&data);
    if !tls.is_empty() {
        text.push_str(".section .tdata,\"awT\",%progbits\n");
        text.push_str(&tls);
    }
    text
}
