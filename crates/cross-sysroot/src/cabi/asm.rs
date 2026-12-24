//! Link-only ELF definitions for a selected library snapshot.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use super::{Export, Kind};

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

    // Register concrete non-aliased data/TLS definitions first so forward
    // aliases bind to the owner's storage, versioned aliases with multiple
    // same-sized definitions (such as sys_nerr -> _sys_nerr) bind to their
    // matching version, cross-version aliases (such as signgam -> __signgam)
    // resolve only when the owner is unambiguous, and policy-filtered targets
    // degrade cleanly.
    let mut exact_owners = BTreeMap::new();
    let mut any_owners = BTreeMap::new();
    for (i, export) in exports.iter().enumerate() {
        if export.alias.is_none() && !matches!(export.kind, Kind::Function) {
            exact_owners
                .entry((export.name, export.kind, export.version))
                .or_insert(i);
            any_owners
                .entry((export.name, export.kind))
                .and_modify(|slot| *slot = None)
                .or_insert(Some(i));
        }
    }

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
        let owner = export.alias.map(|target| {
            exact_owners
                .get(&(target, export.kind, export.version))
                .copied()
                .or_else(|| any_owners.get(&(target, export.kind)).copied().flatten())
                .unwrap_or_else(|| {
                    *exact_owners
                        .entry((target, export.kind, export.version))
                        .or_insert(i)
                })
        });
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
