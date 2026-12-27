use super::*;
use object::{Architecture, BinaryFormat, Object, ObjectKind};

fn run(root: &Path, exe: &Path, args: &[&str], success: bool) {
    let out = Command::new(exe)
        .current_dir(root)
        .env("CLANG", root.join("no-clang"))
        .env("CARGO_NET_OFFLINE", "true")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{exe:?} {args:?}: {out:?}");
}

#[test]
fn raw_elf_links_use_target_emulation_and_preserve_response_files() {
    let tmp = TempDir::new("raw ld");
    let root = tmp.path();
    fs::write(
        root.join("input file.o"),
        archive::object(BinaryFormat::Elf, "start"),
    )
    .unwrap();
    fs::write(root.join("args.rsp"), "-e start \"input file.o\" -o out").unwrap();
    run(
        root,
        cargo_portable_bin(),
        &["portable", "ld", "-target", "x86_64-linux-gnu", "@args.rsp"],
        true,
    );
    let bytes = fs::read(root.join("out")).unwrap();
    let file = object::File::parse(bytes.as_slice()).unwrap();
    assert_eq!(file.kind(), ObjectKind::Executable);
    assert_ne!(file.entry(), 0);
    assert!(file.imports().unwrap().is_empty());

    let ld = wrappers::tool_link(root, "portable-ld");
    run(
        root,
        &ld,
        &["--target=aarch64-linux-gnu", "@args.rsp"],
        false,
    );
    let cross = wrappers::tool_link(root, "aarch64-linux-gnu.2.17-ld");
    run(root, &cross, &["@args.rsp"], false);
    run(
        root,
        &cross,
        &["--target=x86_64-linux-gnu", "@args.rsp"],
        false,
    );
    // No input object to infer the architecture from.
    fs::write(root.join("empty.a"), b"!<arch>\n").unwrap();
    run(root, &cross, &["-r", "empty.a", "-o", "partial.o"], true);
    let bytes = fs::read(root.join("partial.o")).unwrap();
    let file = object::File::parse(bytes.as_slice()).unwrap();
    assert_eq!(file.architecture(), Architecture::Aarch64);
    assert_eq!(file.kind(), ObjectKind::Relocatable);
    run(
        root,
        &ld,
        &[
            "--target=hexagon-linux-musl",
            "-r",
            "input file.o",
            "-o",
            "wrong.o",
        ],
        false,
    );
    run(
        root,
        &ld,
        &[
            "--target=x86_64-unknown-freebsd",
            "-r",
            "empty.a",
            "-o",
            "bsd.o",
        ],
        true,
    );
    assert_eq!(
        fs::read(root.join("bsd.o")).unwrap()[7],
        object::elf::ELFOSABI_FREEBSD
    );
    for (spec, arch, little) in [
        ("hexagon-linux-musl", Architecture::Hexagon, true),
        ("x86_64-linux-gnux32", Architecture::X86_64_X32, true),
        ("aarch64_be-linux-gnu", Architecture::Aarch64, false),
    ] {
        run(
            root,
            &ld,
            &["--target", spec, "-r", "empty.a", "-o", "partial.o"],
            true,
        );
        let bytes = fs::read(root.join("partial.o")).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        assert_eq!(file.architecture(), arch);
        assert_eq!(file.is_little_endian(), little);
    }
}

#[test]
fn raw_links_select_native_flavors_without_sdks() {
    use BinaryFormat::*;
    let tmp = TempDir::new("raw ld flavors");
    let root = tmp.path();
    let ld = wrappers::tool_link(root, "portable-ld");
    for (spec, input, output, flags) in [
        (
            "x86_64-macos.12.0",
            MachO,
            MachO,
            &["-dylib", "-o", "out"][..],
        ),
        ("x86_64-ios.14.0", MachO, MachO, &["-dylib", "-o", "out"]),
        (
            "x86_64-w64-mingw32",
            Coff,
            Pe,
            &["-e", "start", "-o", "out"],
        ),
        (
            "x86_64-windows-msvc",
            Coff,
            Pe,
            &["/entry:start", "/subsystem:console", "/out:out"],
        ),
    ] {
        fs::write(root.join("file.o"), archive::object(input, "start")).unwrap();
        let mut args = vec!["--target", spec, "file.o"];
        args.extend_from_slice(flags);
        run(root, &ld, &args, true);
        let bytes = fs::read(root.join("out")).unwrap();
        let file = object::File::parse(bytes.as_slice()).unwrap();
        assert_eq!(file.format(), output);
        assert_eq!(file.architecture(), Architecture::X86_64);
        fs::remove_file(root.join("out")).unwrap();
    }
    // A core wasm header and an empty version-2 linking section.
    fs::write(root.join("file.o"), b"\0asm\x01\0\0\0\0\x09\x07linking\x02").unwrap();
    for spec in ["wasm32-freestanding", "wasm32-wasip2"] {
        run(
            root,
            &ld,
            &["-target", spec, "--no-entry", "file.o", "-o", "out"],
            true,
        );
        assert!(
            fs::read(root.join("out"))
                .unwrap()
                .starts_with(b"\0asm\x01\0\0\0")
        );
    }
}
