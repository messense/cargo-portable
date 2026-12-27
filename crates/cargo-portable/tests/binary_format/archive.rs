use super::*;
use object::read::archive::{ArchiveFile, ArchiveKind};
use object::write::{Object, StandardSection, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolKind, SymbolScope};

pub(super) fn object(format: BinaryFormat, name: &str) -> Vec<u8> {
    let mut obj = Object::new(format, Architecture::X86_64, Endianness::Little);
    let section = obj.section_id(StandardSection::Text);
    obj.append_section_data(section, &[0xc3], 1);
    obj.add_symbol(Symbol {
        name: name.as_bytes().to_vec(),
        value: 0,
        size: 1,
        kind: SymbolKind::Text,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    obj.write().unwrap()
}

#[test]
fn doctor_checks_native_archive_members() {
    use cross_sysroot::ar::{Kind, write};

    let dir = TempDir::new("native archives");
    let lib = dir.path().join("lib");
    fs::create_dir(&lib).unwrap();
    let mac = ("mac.o".into(), object(BinaryFormat::MachO, "mac"));
    let win = ("win.o".into(), object(BinaryFormat::Coff, "win"));
    write(&lib.join("mac.a"), std::slice::from_ref(&mac), Kind::Darwin).unwrap();
    write(&lib.join("win.a"), std::slice::from_ref(&win), Kind::Gnu).unwrap();
    write(&lib.join("mixed.a"), &[win, mac], Kind::Gnu).unwrap();
    write(&lib.join("empty.a"), &[], Kind::Gnu).unwrap();
    for (target, matching) in [
        ("x86_64-apple-darwin", "mac.a"),
        ("x86_64-pc-windows-gnu", "win.a"),
        ("aarch64-apple-darwin", ""),
        ("i686-pc-windows-gnu", ""),
    ] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .args([
                "doctor",
                "--project",
                "--json",
                "--target",
                target,
                "--native-prefix",
            ])
            .arg(dir.path())
            .output()
            .unwrap();
        // The target SDK and rust-std need not be installed for prefix checks.
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        for name in ["mac.a", "win.a", "mixed.a", "empty.a"] {
            let check = report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| {
                    row["check"] == "native-prefix"
                        && row["message"].as_str().unwrap().contains(name)
                })
                .unwrap();
            assert_eq!(
                check["level"],
                if name == matching { "ok" } else { "warning" },
                "{target}: {check}"
            );
        }
    }
}

fn run(dir: &TempDir, args: &[&str], success: bool) -> String {
    let output = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .env("RUSTC", dir.path().join("missing-rustc"))
        .env("CARGO", dir.path().join("missing-cargo"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{args:?}: {output:?}");
    String::from_utf8(if success {
        output.stdout
    } else {
        output.stderr
    })
    .unwrap()
}

#[test]
fn standalone_tool_links_use_archive_prefix_without_rustc() {
    let dir = TempDir::new("archive links");
    for (spec, format, kind) in [
        ("x86_64-windows-gnu", BinaryFormat::Coff, ArchiveKind::Gnu),
        (
            "x86_64-pc-windows-msvc",
            BinaryFormat::Coff,
            ArchiveKind::Coff,
        ),
        ("x86_64-macos.12.0", BinaryFormat::MachO, ArchiveKind::Bsd),
        ("portable", BinaryFormat::Elf, ArchiveKind::Gnu),
    ] {
        fs::write(dir.path().join("file.o"), object(format, "test_symbol")).unwrap();
        let link = |tool: &str| {
            let mut cmd = Command::new(wrappers::tool_link(dir.path(), &format!("{spec}-{tool}")));
            cmd.current_dir(dir.path())
                .env("RUSTC", dir.path().join("missing"));
            cmd
        };
        let mut ar = link("ar");
        let out = ar.args(["rcs", "lib.a", "file.o"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        if spec == "portable" {
            fs::write(dir.path().join("win.o"), object(BinaryFormat::Coff, "win")).unwrap();
            let out = Command::new(ar.get_program())
                .current_dir(dir.path())
                .args(["rcs", "win.a", "win.o"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let bytes = fs::read(dir.path().join("win.a")).unwrap();
            assert_eq!(
                ArchiveFile::parse(bytes.as_slice()).unwrap().kind(),
                ArchiveKind::Gnu
            );
        }
        let out = link("ranlib").arg("lib.a").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let out = link("nm").arg("lib.a").output().unwrap();
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("test_symbol"),
            "{out:?}"
        );
        let bytes = fs::read(dir.path().join("lib.a")).unwrap();
        assert_eq!(ArchiveFile::parse(bytes.as_slice()).unwrap().kind(), kind);
        fs::remove_file(dir.path().join("lib.a")).unwrap();
    }
}

#[test]
fn standalone_archives_preserve_indexes_across_formats() {
    let dir = TempDir::new("archives");
    let ok = |args: &[&str]| run(&dir, args, true);
    for (format, name) in [
        (BinaryFormat::Elf, "elf"),
        (BinaryFormat::MachO, "apple"),
        (BinaryFormat::Coff, "win"),
    ] {
        fs::write(dir.path().join(name), object(format, name)).unwrap();
    }
    fs::write(dir.path().join("build.rsp"), "rcs 'my lib.a' elf").unwrap();
    ok(&["portable", "ar", "@build.rsp"]);
    ok(&["ar", "cr", "apple.a", "apple"]);
    ok(&["ar", "rcs", "mingw.a", "win"]);
    ok(&["ar", "--format=coff", "rcs", "msvc.a", "win"]);
    ok(&["ar", "r", "msvc.a", "win"]);
    ok(&["lib", "/NOLOGO", "/OUT:win.lib", "win"]);
    ok(&["lib", "-out:combined.lib", "win.lib"]);
    ok(&["ranlib", "my lib.a", "apple.a", "mingw.a", "combined.lib"]);
    for (path, kind, sym) in [
        ("my lib.a", ArchiveKind::Gnu, "elf"),
        ("apple.a", ArchiveKind::Bsd, "_apple"),
        ("mingw.a", ArchiveKind::Gnu, "win"),
        ("msvc.a", ArchiveKind::Coff, "win"),
        ("combined.lib", ArchiveKind::Coff, "win"),
    ] {
        let data = fs::read(dir.path().join(path)).unwrap();
        let archive = ArchiveFile::parse(data.as_slice()).unwrap();
        assert_eq!(archive.kind(), kind, "{path}");
        let symbol = archive.symbols().unwrap().unwrap().next().unwrap().unwrap();
        assert_eq!(symbol.name(), sym.as_bytes());
        assert_eq!(
            archive.member(symbol.offset()).unwrap().name(),
            sym.trim_start_matches('_').as_bytes()
        );
    }
    fs::write(
        dir.path().join("second.o"),
        object(BinaryFormat::Elf, "second"),
    )
    .unwrap();
    ok(&["ar", "q", "my lib.a", "second.o"]);
    ok(&["ar", "d", "my lib.a", "elf"]);
    assert_eq!(ok(&["ar", "t", "my lib.a"]), "second.o\n");
    run(&dir, &["ar", "x", "my lib.a"], false);
    fs::remove_file(dir.path().join("second.o")).unwrap();
    ok(&["ar", "x", "my lib.a"]);
    assert_eq!(
        fs::read(dir.path().join("second.o")).unwrap(),
        object(BinaryFormat::Elf, "second")
    );
}

#[test]
fn ambiguous_or_unsupported_inputs_do_not_overwrite_archives() {
    let dir = TempDir::new("ambiguous");
    fs::write(dir.path().join("win.o"), object(BinaryFormat::Coff, "win")).unwrap();
    assert!(run(&dir, &["ar", "rcs", "lib.a"], false).contains("--format"));
    assert!(!dir.path().join("lib.a").exists());
    run(&dir, &["ar", "--format=gnu", "rcs", "lib.a"], true);
    run(&dir, &["ranlib", "lib.a"], true);
    fs::write(dir.path().join("a.o"), object(BinaryFormat::Elf, "a")).unwrap();
    run(&dir, &["ar", "r", "lib.a", "a.o"], true);
    let before = fs::read(dir.path().join("lib.a")).unwrap();
    fs::write(dir.path().join("a.o"), b"BC\xc0\xde").unwrap();
    for args in [
        &["ar", "r", "lib.a", "a.o"][..],
        &["ar", "q", "lib.a", "win.o"],
        &["ranlib", "--format=darwin", "lib.a"],
        &["ar", "rcsT", "lib.a"],
    ] {
        run(&dir, args, false);
        assert_eq!(fs::read(dir.path().join("lib.a")).unwrap(), before);
    }
}

#[test]
fn archive_rewrites_reject_unrepresentable_names_and_bad_symbols() {
    use object::{Object as _, ObjectSection as _};
    let dir = TempDir::new("archive-names");
    let mut bytes = object(BinaryFormat::Elf, "example");
    let long = "entrée-object-file.o";
    for file in [long, "é.o"] {
        fs::write(dir.path().join(file), &bytes).unwrap();
    }
    run(&dir, &["ar", "rcs", "test.a", long], true);
    let path = dir.path().join("test.a");
    let mut before = fs::read(&path).unwrap();
    assert_eq!(run(&dir, &["ar", "t", "test.a"], true).trim(), long);
    assert!(run(&dir, &["ar", "q", "test.a", "é.o"], false).contains("non-ASCII"));
    assert_eq!(fs::read(&path).unwrap(), before);

    // Break the string offset in the last ELF64 symbol, leaving the section valid.
    let file = object::File::parse(bytes.as_slice()).unwrap();
    let (offset, size) = file
        .section_by_name(".symtab")
        .unwrap()
        .file_range()
        .unwrap();
    let index = (offset + size) as usize - size_of::<object::elf::Sym64<object::LittleEndian>>();
    bytes[index..index + 4].fill(0xff);
    fs::write(dir.path().join("bad.o"), bytes).unwrap();
    assert!(run(&dir, &["ar", "q", "test.a", "bad.o"], false).contains("invalid symbol name"));
    assert_eq!(fs::read(&path).unwrap(), before);

    let start = before
        .windows(long.len())
        .position(|s| s == long.as_bytes())
        .unwrap();
    before[start] = 0xff;
    fs::write(&path, &before).unwrap();
    assert!(run(&dir, &["ranlib", "test.a"], false).contains("non-UTF-8"));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn lib_rejects_unrepresentable_coff_inputs_before_replacing_output() {
    let dir = TempDir::new("coff-limits");
    let output = dir.path().join("old.lib");
    fs::write(&output, "original").unwrap();
    for symbol in [b"".as_slice(), b"\xff"] {
        let mut import = b"\0\0\xff\xff\0\0\x41\xa6\0\0\0\0".to_vec();
        import.extend(((symbol.len() + 7) as u32).to_le_bytes());
        import.extend([0, 0, 4, 0]);
        import.extend(symbol);
        import.extend(b"\0k.dll\0");
        fs::write(dir.path().join("bad.obj"), import).unwrap();
        let err = run(&dir, &["lib", "/out:old.lib", "bad.obj"], false);
        assert!(err.contains("invalid ARM64EC import symbol"), "{err}");
    }
    // Repeating a small archive via a response file reaches the COFF limit
    // without creating thousands of files or a multi-gigabyte fixture.
    let member = ("item.obj".to_owned(), object(BinaryFormat::Coff, "item"));
    cross_sysroot::ar::write(
        &dir.path().join("part.lib"),
        &vec![member; 256],
        cross_sysroot::ar::Kind::Coff,
    )
    .unwrap();
    fs::write(dir.path().join("parts.rsp"), "part.lib ".repeat(256)).unwrap();
    let err = run(&dir, &["lib", "/out:old.lib", "@parts.rsp"], false);
    assert!(err.contains("65534"), "{err}");
    assert_eq!(fs::read(output).unwrap(), b"original");
}

#[test]
fn standalone_dlltool_indexes_imports() {
    let dir = TempDir::new("dlltool");
    fs::write(
        dir.path().join("test.def"),
        "LIBRARY test.dll\nEXPORTS\n  hello\n",
    )
    .unwrap();
    run(
        &dir,
        &[
            "dlltool",
            "-m",
            "i386:x86-64",
            "-d",
            "test.def",
            "-l",
            "test.lib",
        ],
        true,
    );
    let symbols = run(&dir, &["nm", "--defined-only", "test.lib"], true);
    assert!(symbols.contains("__imp_hello"), "{symbols}");
}
