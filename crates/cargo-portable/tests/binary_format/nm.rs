use super::*;
use object::{Architecture, Endianness, elf};

fn nm(dir: &TempDir, args: &[&str]) -> String {
    let output = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .arg("nm")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn nm_coff_short_imports() {
    use cross_sysroot::ar;
    let dir = TempDir::new("imports");
    // AMD64 short imports by name: code, data and constant.
    let members = [4, 5, 6].map(|flags| {
        let mut bytes = b"\0\0\xff\xff\0\0\x64\x86\0\0\0\0\x0a\0\0\0\0\0".to_vec();
        bytes.extend([flags, 0]);
        bytes.extend(b"Foo\0k.dll\0");
        (format!("{flags}.obj"), bytes)
    });
    ar::write(&dir.path().join("k.lib"), &members, ar::Kind::Coff).unwrap();
    assert_eq!(
        nm(&dir, &["-Ag", "--defined-only", "k.lib"]),
        "k.lib:4.obj: 00000000 T Foo\nk.lib:4.obj: 00000000 T __imp_Foo\n\
         k.lib:5.obj: 00000000 D __imp_Foo\n\
         k.lib:6.obj: 00000000 R Foo\nk.lib:6.obj: 00000000 R __imp_Foo\n"
    );
    assert_eq!(nm(&dir, &["-Au", "k.lib"]), "");
}

#[test]
fn nm_coff_import_descriptors() {
    use ar_archive_writer::{MachineTypes, write_import_library};
    let dir = TempDir::new("descriptors");
    let mut lib = std::io::Cursor::new(Vec::new());
    write_import_library(
        &mut lib,
        "k.dll",
        &[],
        MachineTypes::AMD64,
        true,
        false,
        &[],
    )
    .unwrap();
    fs::write(dir.path().join("k.lib"), lib.into_inner()).unwrap();
    let listing = nm(&dir, &["-g", "--defined-only", "k.lib"]);
    assert!(listing.contains(" I __IMPORT_DESCRIPTOR_k\n"), "{listing}");
    assert!(
        listing.contains(" I __NULL_IMPORT_DESCRIPTOR\n"),
        "{listing}"
    );
}

fn nm_fixture(
    arch: Architecture,
    names: &[(&str, object::write::StandardSection, u64)],
) -> TempDir {
    use object::write::{Object, StandardSection, Symbol, SymbolSection};
    use object::{BinaryFormat, SymbolFlags, SymbolKind, SymbolScope};
    let dir = TempDir::new("nm-symbols");
    let format = if arch == Architecture::Aarch64 {
        BinaryFormat::MachO
    } else {
        BinaryFormat::Elf
    };
    let mut obj = Object::new(format, arch, Endianness::Little);
    for &(name, section, value) in names {
        let id = obj.section_id(section);
        let kind = match section {
            StandardSection::Text => SymbolKind::Text,
            StandardSection::Data => SymbolKind::Data,
            _ => {
                obj.append_section_bss(id, 4, 4);
                SymbolKind::Data
            }
        };
        obj.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value,
            size: 0,
            kind,
            scope: SymbolScope::Compilation,
            weak: false,
            section: SymbolSection::Section(id),
            flags: SymbolFlags::None,
        });
    }
    fs::write(dir.path().join("test.o"), obj.write().unwrap()).unwrap();
    dir
}

#[test]
fn nm_skips_only_unrecognized_archive_members() {
    use cross_sysroot::ar;
    use object::write::StandardSection::Text;

    let dir = nm_fixture(Architecture::X86_64, &[("after", Text, 0)]);
    let object = fs::read(dir.path().join("test.o")).unwrap();
    let notes = b"not an object file".to_vec();
    fs::write(dir.path().join("notes"), &notes).unwrap();
    ar::write(
        &dir.path().join("mixed.a"),
        &[("notes".into(), notes), ("test.o".into(), object.clone())],
        ar::Kind::Gnu,
    )
    .unwrap();
    assert_eq!(
        nm(&dir, &["mixed.a"]),
        "\ntest.o:\n0000000000000000 t after\n"
    );

    ar::write(
        &dir.path().join("bad.a"),
        &[("broken.o".into(), object[..16].to_vec())],
        ar::Kind::Gnu,
    )
    .unwrap();
    for (file, context) in [("notes", "notes"), ("bad.a", "bad.a:broken.o")] {
        let output = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .args(["nm", file])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(context));
    }
}

#[test]
fn nm_rejects_raw_and_wrapped_bitcode_in_mixed_archives() {
    use cross_sysroot::ar;
    use object::write::StandardSection::Text;

    let dir = nm_fixture(Architecture::X86_64, &[("native", Text, 0)]);
    let native = fs::read(dir.path().join("test.o")).unwrap();
    for magic in [b"BC\xc0\xde", b"\xde\xc0\x17\x0b"] {
        let mut bitcode = vec![0; 20];
        bitcode[..4].copy_from_slice(magic);
        fs::write(dir.path().join("lto.o"), &bitcode).unwrap();
        ar::write(
            &dir.path().join("mixed.a"),
            &[("test.o".into(), native.clone()), ("lto.o".into(), bitcode)],
            ar::Kind::Gnu,
        )
        .unwrap();
        for (file, context) in [("mixed.a", "mixed.a:lto.o"), ("lto.o", "lto.o")] {
            let output = Command::new(cargo_portable_bin())
                .current_dir(dir.path())
                .args(["nm", "--defined-only", file])
                .output()
                .unwrap();
            assert!(!output.status.success(), "{file} should reject {magic:?}");
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(
                error.contains(context) && error.contains("LLVM bitcode"),
                "{error}"
            );
        }
    }
}

#[test]
fn nm_elf_indirect_functions_have_a_distinct_type() {
    use object::write::{Object, StandardSection, Symbol, SymbolSection};
    use object::{BinaryFormat, SymbolFlags, SymbolKind, SymbolScope};

    let dir = TempDir::new("ifunc");
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::X86_64, Endianness::Little);
    let text = obj.section_id(StandardSection::Text);
    obj.append_section_data(text, &[0; 4], 4);
    for (name, ty) in [("dispatch", elf::STT_GNU_IFUNC), ("resolve", elf::STT_FUNC)] {
        obj.add_symbol(Symbol {
            name: name.as_bytes().to_vec(),
            value: 0,
            size: 4,
            kind: SymbolKind::Text,
            scope: SymbolScope::Linkage,
            weak: false,
            section: SymbolSection::Section(text),
            flags: SymbolFlags::Elf {
                st_info: (elf::STB_GLOBAL << 4) | ty,
                st_other: 0,
            },
        });
    }
    fs::write(dir.path().join("dispatch.o"), obj.write().unwrap()).unwrap();
    assert_eq!(
        nm(&dir, &["-gP", "dispatch.o"]),
        "dispatch i 0 4\nresolve T 0 4\n"
    );
}

#[test]
fn nm_debug_sections_keep_uppercase_n() {
    use object::BinaryFormat::{Coff, Elf};
    use object::SectionKind;
    use object::write::Object;

    let dir = TempDir::new("debug-sections");
    for (format, name) in [(Elf, ".debug_str"), (Coff, ".debug$S")] {
        let mut obj = Object::new(format, Architecture::X86_64, Endianness::Little);
        for (section, kind) in [(name, SectionKind::Debug), (".text", SectionKind::Text)] {
            let id = obj.add_section(Vec::new(), section.as_bytes().to_vec(), kind);
            obj.append_section_data(id, &[0; 4], 1);
            obj.section_symbol(id);
        }
        fs::write(dir.path().join("debug.o"), obj.write().unwrap()).unwrap();
        assert_eq!(nm(&dir, &["debug.o"]), "");
        let listing = nm(&dir, &["-a", "debug.o"]);
        assert!(listing.contains(&format!(" N {name}\n")), "{listing}");
        assert!(listing.contains(" t .text\n"), "{listing}");
    }
}

#[test]
fn nm_arm_thumb_bit_is_not_an_address_bit() {
    use object::write::StandardSection::{Data, Text};
    let dir = nm_fixture(Architecture::Arm, &[("thumb", Text, 5), ("byte", Data, 5)]);
    assert_eq!(
        nm(&dir, &["-n", "test.o"]),
        "00000004 t thumb\n00000005 d byte\n"
    );
}

#[test]
fn nm_macho_bss_is_distinct_from_common() {
    use object::write::StandardSection::{Common, UninitializedData};
    let dir = nm_fixture(
        Architecture::Aarch64,
        &[("zero", UninitializedData, 0), ("tentative", Common, 0)],
    );
    let listing = nm(&dir, &["test.o"]);
    assert!(listing.contains(" b _zero\n"), "{listing}");
    assert!(listing.contains(" s _tentative\n"), "{listing}");
}

#[test]
fn nm_riscv_mapping_symbols_require_all() {
    use object::write::StandardSection::Text;
    for arch in [Architecture::Riscv32, Architecture::Riscv64] {
        let dir = nm_fixture(
            arch,
            &[
                ("$x", Text, 0),
                ("$d.1", Text, 4),
                (".L0 ", Text, 0),
                (".L0", Text, 0),
            ],
        );
        assert_eq!(nm(&dir, &["-P", "test.o"]), ".L0 t 0 0\n");
        assert_eq!(
            nm(&dir, &["-aP", "test.o"]),
            "$d.1 t 4 0\n$x t 0 0\n.L0 t 0 0\n.L0  t 0 0\n"
        );
    }
}

#[test]
fn nm_lists_foreign_objects_and_archive_members() {
    use cross_sysroot::ar;
    use object::BinaryFormat::{Coff, Elf, MachO};
    use object::SymbolScope::{Compilation, Linkage, Unknown};
    use object::write::SymbolSection::{Section, Undefined};
    use object::write::{Object, StandardSection, Symbol};
    use object::{SymbolFlags, SymbolKind};

    let dir = TempDir::new("nm");
    let nm = |args: &[&str]| nm(&dir, args);
    for (format, arch, prefix, width, archive) in [
        (MachO, Architecture::Aarch64, "_", 16, ar::Kind::Darwin),
        (Elf, Architecture::X86_64, "", 16, ar::Kind::Gnu),
        (Coff, Architecture::X86_64, "", 8, ar::Kind::Coff),
    ] {
        let mut obj = Object::new(format, arch, Endianness::Little);
        let text = obj.section_id(StandardSection::Text);
        obj.append_section_data(text, &[0; 8], 4);
        for (name, scope, section, value) in [
            ("zone_register", Linkage, Section(text), 0),
            ("local", Compilation, Section(text), 4),
            ("missing", Unknown, Undefined, 0),
        ] {
            obj.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value,
                size: 0,
                kind: SymbolKind::Text,
                scope,
                weak: false,
                section,
                flags: SymbolFlags::None,
            });
        }
        let bytes = obj.write().unwrap();
        fs::write(dir.path().join("zone.o"), &bytes).unwrap();
        // jemalloc's private_symbols.awk expects three columns and the raw ABI prefix.
        let line = format!("{:0width$x} T {prefix}zone_register", 0);
        let all = nm(&["-a", "zone.o"]);
        assert!(all.lines().any(|l| l == line), "{format:?}: {all}");
        let numeric = nm(&["-n", "--defined-only", "zone.o"]);
        assert!(numeric.find("zone_register").unwrap() < numeric.find("local").unwrap());
        assert_eq!(nm(&["-uP", "zone.o"]), format!("{prefix}missing U 0 0\n"));
        ar::write(
            &dir.path().join("lib.a"),
            &[("zone.o".into(), bytes)],
            archive,
        )
        .unwrap();
        assert_eq!(
            nm(&["-Ag", "--defined-only", "lib.a"]),
            format!("lib.a:zone.o: {line}\n")
        );
    }
}
