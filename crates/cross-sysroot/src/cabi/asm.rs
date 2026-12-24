//! Link-only ELF definitions for a selected library snapshot.

use std::collections::BTreeSet;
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

pub(crate) fn stub_asm(
    exports: &[Export<'_>],
    ptr64: bool,
    data_references: &[&str],
    data_aliases: &[(&str, &str)],
) -> String {
    let (word, align) = if ptr64 { (".quad", 8) } else { (".long", 4) };
    let mut text = String::from(".text\n");
    let mut data = String::from(".data\n");
    let mut tls = String::new();
    // References to startup definitions force executable exports without text relocations.
    for name in data_references {
        let _ = writeln!(data, ".balign {align}\n.globl {name}\n{word} {name}");
    }
    for (i, export) in exports.iter().enumerate() {
        let (asm, ty, size) = match export.kind {
            Kind::Function => (&mut text, "%function", None),
            Kind::Object(n) => (&mut data, "%object", Some(n)),
            Kind::Tls(n) => (&mut tls, "%tls_object", Some(n)),
        };
        let bind = if export.weak { "weak" } else { "globl" };
        let alias;
        let name = if export.version.is_some() {
            alias = format!("__cabi_{i}");
            &alias
        } else {
            export.name
        };
        // Linkers infer copy-relocation alignment from the stub. glibc's
        // tzset can store both pointers in __tzname with one aligned movaps.
        let align = match export.kind {
            Kind::Object(16..) => 16,
            _ => align,
        };
        let _ = writeln!(asm, ".balign {align}\n.{bind} {name}\n.type {name}, {ty}");
        if let Some(version) = export.version {
            let at = if export.default { "@@" } else { "@" };
            let _ = writeln!(asm, ".symver {name}, {}{at}{version}, remove", export.name);
        }
        if export.weak
            && export.default
            && matches!(export.kind, Kind::Object(_))
            && let Some((_, target)) = data_aliases.iter().find(|(alias, _)| *alias == export.name)
            && let Some(index) = exports.iter().position(|e| {
                e.name == *target && e.default && e.kind == export.kind && e.version.is_some()
            })
        {
            let _ = writeln!(asm, ".set {name}, __cabi_{index}");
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
