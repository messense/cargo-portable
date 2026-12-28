mod recursive;

use super::*;
use object::{LittleEndian, elf};

pub(super) fn elf_builder(host: &Path) -> Option<impl Fn(&str, &str, &str, &[&str]) + '_> {
    use cargo_portable::{Target, Toolchain, cross_sysroot::clang};

    let Ok(cc) = clang::find(&Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap()) else {
        eprintln!("skipping ELF audit: no clang or zig");
        return None;
    };
    let tools = Toolchain::detect().unwrap();
    Some(move |arch: &str, output: &str, src: &str, args: &[&str]| {
        fs::write(host.join("input.c"), src).unwrap();
        assert!(
            cc.command()
                .current_dir(host)
                .arg(format!("--target={arch}-linux-gnu"))
                .args(["-fPIC", "-c", "input.c"])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            tools
                .lld("gnu")
                .current_dir(host)
                .args(["-o", output, "input.o"])
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    })
}

#[test]
fn glibc_x86_64_got_addends() {
    let dir = TempDir::new("got-addends");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let file = dir.path().join("vendor.so");
    let old = "x86_64-unknown-linux-gnu.2.35";
    for binding in ["lazy", "now"] {
        build(
            "x86_64",
            "vendor.so",
            "extern int data, func(void); int run(void) { return data + func(); }",
            &["-shared", "-z", binding],
        );
        let (ok, text, err) = audit(old, &file);
        assert!(ok && !text.contains("warning:"), "{text}{err}");
        let mut bytes = fs::read(&file).unwrap();
        let image = goblin::elf::Elf::parse(&bytes).unwrap();
        let info = image.dynamic.unwrap().info;
        assert_eq!(info.relasz, 24);
        assert_eq!(info.pltrelsz, 24);
        // Simulate -z mark-plt without requiring GNU ld or section headers.
        bytes[40..48].fill(0);
        bytes[60..64].fill(0);
        for (offset, name, addend) in [
            (info.jmprel, "R_X86_64_JUMP_SLOT", 0x1010_i64),
            (info.rela, "R_X86_64_GLOB_DAT", -1),
        ] {
            bytes[offset + 16..offset + 24].copy_from_slice(&addend.to_le_bytes());
            fs::write(&file, &bytes).unwrap();
            let (ok, text, err) = audit(old, &file);
            if binding == "lazy" && offset == info.jmprel {
                assert!(
                    ok && text.contains(name) && text.contains("LD_BIND_NOW"),
                    "{text}{err}"
                );
            } else {
                assert!(
                    !ok && err.contains(name) && err.contains("2.36"),
                    "{text}{err}"
                );
            }
            for target in ["x86_64-unknown-linux-gnu.2.36", "x86_64-unknown-linux-musl"] {
                let (ok, text, err) = audit(target, &file);
                assert!(ok && !text.contains("warning:"), "{text}{err}");
            }
            bytes[offset + 16..offset + 24].fill(0);
        }
    }
}

#[test]
fn glibc_overlapping_plt_and_version_requirements() {
    let dir = TempDir::new("overlapping-plt");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    fs::write(dir.path().join("versions"), "GLIBC_2.35 { global: func; };").unwrap();
    build(
        "x86_64",
        "provider.so",
        "int func(void) { return 0; }",
        &["-shared", "--version-script=versions"],
    );
    let file = dir.path().join("vendor.so");
    for binding in ["lazy", "now"] {
        build(
            "x86_64",
            "vendor.so",
            "extern int data, func(void); int run(void) { return data + func(); }",
            &["-shared", "-z", binding, "provider.so"],
        );
        let mut bytes = fs::read(&file).unwrap();
        let image = goblin::elf::Elf::parse(&bytes).unwrap();
        let dynamic = image.dynamic.unwrap();
        let info = dynamic.info;
        // Extend DT_RELA to include the PLT suffix, leaving DT_JMPREL intact.
        assert_eq!(info.rela + info.relasz, info.jmprel);
        let segment = image
            .program_headers
            .iter()
            .find(|p| p.p_type == elf::PT_DYNAMIC)
            .unwrap();
        let index = dynamic
            .dyns
            .iter()
            .position(|d| d.d_tag == goblin::elf::dynamic::DT_RELASZ)
            .unwrap();
        let size = segment.p_offset as usize + index * 16 + 8;
        bytes[size..size + 8]
            .copy_from_slice(&((info.relasz + info.pltrelsz) as u64).to_le_bytes());
        bytes[info.jmprel + 16..info.jmprel + 24].copy_from_slice(&0x1010_i64.to_le_bytes());
        fs::write(&file, bytes).unwrap();

        let (ok, text, err) = audit("x86_64-unknown-linux-gnu.2.34", &file);
        assert!(
            !ok && text.contains("GLIBC_2.35 (provider.so)") && text.contains("func"),
            "{text}{err}"
        );
        let (ok, text, err) = audit("x86_64-unknown-linux-gnu.2.35", &file);
        if binding == "lazy" {
            assert!(ok && text.contains("LD_BIND_NOW"), "{text}{err}");
        } else {
            assert!(!ok && err.contains("R_X86_64_JUMP_SLOT"), "{text}{err}");
        }
    }
}

#[test]
fn glibc_mark_plt_requires_the_abi_marker_even_with_lazy_binding() {
    let dir = TempDir::new("mark-plt");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let marker = "GLIBC_ABI_DT_X86_64_PLT";
    fs::write(
        dir.path().join("versions"),
        format!("{marker} {{ global: func; }};"),
    )
    .unwrap();
    build(
        "x86_64",
        "libc.so.6",
        "void func(void) {}",
        &["-shared", "--version-script=versions"],
    );
    build(
        "x86_64",
        "vendor.so",
        "extern void func(void); void run(void) { func(); }",
        &["-shared", "-z", "lazy", "libc.so.6"],
    );
    let file = dir.path().join("vendor.so");
    let mut bytes = fs::read(&file).unwrap();
    let image = goblin::elf::Elf::parse(&bytes).unwrap();
    let slot = image.dynamic.unwrap().info.jmprel;
    bytes[slot + 16..slot + 24].copy_from_slice(&0x1010_i64.to_le_bytes());
    fs::write(&file, bytes).unwrap();
    for pin in ["2.35", "2.42", "2.43"] {
        let (ok, text, err) = audit(&format!("x86_64-unknown-linux-gnu.{pin}"), &file);
        assert_eq!(ok, pin == "2.43", "{text}{err}");
        assert!(
            text.contains(marker) && !text.contains("LD_BIND_NOW"),
            "{text}{err}"
        );
    }
}

#[test]
fn glibc_tls_markers_require_2_43() {
    let dir = TempDir::new("tls-markers");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let file = dir.path().join("vendor.so");
    for (arch, marker) in [
        ("i686", "GLIBC_ABI_GNU_TLS"),
        ("i686", "GLIBC_ABI_GNU2_TLS"),
        ("x86_64", "GLIBC_ABI_GNU2_TLS"),
    ] {
        // Supply the version need without requiring a recent GNU ld or host libc.
        fs::write(
            dir.path().join("versions"),
            format!("{marker} {{ global: value; }};"),
        )
        .unwrap();
        build(
            arch,
            "libc.so.6",
            "__thread int value;",
            &["-shared", "--version-script=versions"],
        );
        let src = "extern __thread int value; int get(void) { return value; }";
        let old = format!("{arch}-unknown-linux-gnu.2.42");
        build(arch, "vendor.so", src, &["-shared"]);
        assert!(audit(&old, &file).0, "TLS access alone needs no marker");
        build(arch, "vendor.so", src, &["-shared", "libc.so.6"]);
        let (ok, text, err) = audit(&old, &file);
        assert!(
            !ok && text.contains(marker) && text.contains("2.43"),
            "{text}{err}"
        );
        assert!(audit(&format!("{arch}-unknown-linux-gnu.2.43"), &file).0);
    }
}

#[test]
fn android_api_checks_provider_binding_and_abi() {
    let dir = TempDir::new("android-api");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    fs::write(
        dir.path().join("versions"),
        "LIBC { global: prlimit; }; LIBC_R { global: memfd_create; } LIBC;",
    )
    .unwrap();
    let file = dir.path().join("consumer.so");
    for (arch, target) in [
        ("aarch64", "aarch64-linux-android"),
        ("i686", "i686-linux-android"),
    ] {
        for lib in ["libc.so", "libother.so"] {
            build(
                arch,
                lib,
                "void memfd_create(void) {} void prlimit(void) {}",
                &["-shared", "--version-script=versions"],
            );
            build(
                arch,
                "consumer.so",
                "extern void memfd_create(void); void call(void) { memfd_create(); }",
                &["-shared", lib],
            );
            let (ok, _, err) = audit(&format!("{target}.29"), &file);
            assert_eq!(ok, lib != "libc.so", "{err}");
            assert!(audit(&format!("{target}.30"), &file).0);
            // Strip e_shoff, e_shnum and e_shstrndx. Only DT_VERSYM can now
            // associate the symbol with its version and provider.
            let mut bytes = fs::read(&file).unwrap();
            if arch == "aarch64" {
                bytes[40..48].fill(0);
                bytes[60..64].fill(0);
            } else {
                bytes[32..36].fill(0);
                bytes[48..52].fill(0);
            }
            fs::write(&file, bytes).unwrap();
            let (ok, _, err) = audit(&format!("{target}.29"), &file);
            assert_eq!(ok, lib != "libc.so", "{err}");
            assert_eq!(err.contains("memfd_create@LIBC_R"), !ok, "{err}");
            assert!(audit(&format!("{target}.30"), &file).0);
            let (ok, _, err) = audit(&format!("{arch}-unknown-linux-gnu"), &file);
            assert_eq!(ok, lib != "libc.so", "{err}");
        }
        build(
            arch,
            "consumer.so",
            "extern void memfd_create(void) __attribute__((weak)); extern void prlimit(void); void call(void) { if (memfd_create) memfd_create(); prlimit(); }",
            &["-shared", "libc.so"],
        );
        let (ok, text, err) = audit(&format!("{target}.24"), &file);
        assert!(!text.contains("min glibc:"), "{text}");
        assert!(
            ok && text.contains("warning:      weak memfd_create@LIBC_R"),
            "{text}{err}"
        );
        let (ok, _, err) = audit(&format!("{target}.23"), &file);
        assert_eq!(ok, arch == "aarch64", "{err}");
    }
}

#[test]
fn glibc_shared_library_requires_glibc() {
    let dir = TempDir::new("glibc-android");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    fs::write(dir.path().join("versions"), "GLIBC_2.17 { global: f; };").unwrap();
    for (lib, flags) in [
        ("libc.so.6", &["-shared"][..]),
        ("provider.so", &["-shared", "--version-script=versions"][..]),
    ] {
        build("aarch64", lib, "void f(void) {}", flags);
        build(
            "aarch64",
            "app.so",
            "extern void f(void); void call(void) { f(); }",
            &["-shared", lib],
        );
        let file = dir.path().join("app.so");
        assert!(audit("aarch64-unknown-linux-gnu.2.17", &file).0);
        for target in [
            "aarch64-linux-android.24",
            "aarch64-unknown-linux-musl",
            "aarch64-unknown-freebsd",
        ] {
            let (ok, _, err) = audit(target, &file);
            assert!(!ok && err.contains("glibc"), "{err}");
        }
        let (ok, text, err) = audit("x86_64-unknown-linux-gnuasan.2.17", &file);
        assert!(
            !ok && err.contains("aarch64") && !text.contains("warning:"),
            "{text}{err}"
        );
    }
}

#[test]
fn shared_library_libc_sonames_distinguish_runtimes() {
    let dir = TempDir::new("libc-sonames");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let cases = [
        ("libc.musl-x86_64.so.1", "x86_64-unknown-linux-musl"),
        ("libc.so.7", "x86_64-unknown-freebsd"),
        ("libc.so.12", "x86_64-unknown-netbsd"),
        ("libc.so.1", "x86_64-unknown-illumos"),
        ("libc.so.6", "x86_64-unknown-linux-gnu"),
        ("libc.so.0.3", "x86_64-unknown-hurd-gnu"),
    ];
    for lib in cases.iter().map(|c| c.0).chain(["libc.so"]) {
        build("x86_64", lib, "void f(void) {}", &["-shared"]);
        build(
            "x86_64",
            "app.so",
            "extern void f(void); void call(void) { f(); }",
            &["-shared", lib],
        );
        for (expected, target) in cases {
            let (ok, _, err) = audit(target, &dir.path().join("app.so"));
            assert_eq!(
                ok,
                lib == expected || lib == "libc.so",
                "{target}: {lib}: {err}"
            );
        }
    }
}

// These fixtures each import from one versioned provider.
fn version_flags_offset(elf: &goblin::elf::Elf<'_>, version: &str) -> usize {
    let need = elf.verneed.as_ref().unwrap().iter().next().unwrap();
    let section = elf
        .section_headers
        .iter()
        .find(|s| s.sh_type == elf::SHT_GNU_VERNEED)
        .unwrap();
    let mut offset = section.sh_offset as usize + need.vn_aux as usize;
    for aux in need.iter() {
        if elf.dynstrtab.get_at(aux.vna_name) == Some(version) {
            return offset + std::mem::offset_of!(elf::Vernaux<LittleEndian>, vna_flags);
        }
        offset += aux.vna_next as usize;
    }
    panic!("missing {version}");
}

#[test]
fn android_loader_api_boundaries() {
    let dir = TempDir::new("android-loader");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let file = dir.path().join("app.so");
    let source = "static int value; int *addr = &value;";
    for (flags, api, reason) in [
        (&["--hash-style=gnu"][..], 23, "GNU hash"),
        (&["--pack-dyn-relocs=android"][..], 23, "packed relocations"),
        (
            &["--pack-dyn-relocs=relr", "--use-android-relr-tags"][..],
            28,
            "DT_ANDROID_RELR",
        ),
        (&["--pack-dyn-relocs=relr"][..], 30, "DT_RELR"),
    ] {
        let mut args = vec!["-shared", "--hash-style=both"];
        args.extend_from_slice(flags);
        build("aarch64", "app.so", source, &args);
        let (ok, _, err) = audit(&format!("aarch64-linux-android.{}", api - 1), &file);
        assert!(!ok && err.contains(reason), "{flags:?} {err}");
        let (ok, _, err) = audit(&format!("aarch64-linux-android.{api}"), &file);
        assert!(ok, "{err}");
        assert!(audit("aarch64-unknown-linux-musl", &file).0);
    }
    for (size, warn) in [("max-page-size=4096", true), ("max-page-size=16384", false)] {
        build(
            "aarch64",
            "app.so",
            source,
            &["-shared", "--hash-style=both", "-z", size],
        );
        let (ok, text, err) = audit("aarch64-linux-android.21", &file);
        assert!(ok, "{err}");
        assert_eq!(text.contains("16 KiB"), warn, "{text}");
        let (ok, text, err) = audit("aarch64-unknown-linux-musl", &file);
        assert!(ok && !text.contains("16 KiB"), "{text}{err}");
        let (ok, text, err) = audit("x86_64-linux-android.21", &file);
        assert!(!ok && !text.contains("16 KiB"), "{text}{err}");

        // Only the ELF header and segment layout matter here. Reuse the image
        // so this check also runs on hosts without a RISC-V Clang backend.
        let mut bytes = fs::read(&file).unwrap();
        let machine = std::mem::offset_of!(elf::FileHeader64<LittleEndian>, e_machine);
        let flags = std::mem::offset_of!(elf::FileHeader64<LittleEndian>, e_flags);
        bytes[machine..machine + 2].copy_from_slice(&elf::EM_RISCV.to_le_bytes());
        for abi in [elf::EF_RISCV_FLOAT_ABI_DOUBLE, elf::EF_RISCV_FLOAT_ABI_SOFT] {
            bytes[flags..flags + 4].copy_from_slice(&abi.to_le_bytes());
            fs::write(&file, &bytes).unwrap();
            let (ok, text, err) = audit("riscv64-linux-android.35", &file);
            assert_eq!(ok, abi == elf::EF_RISCV_FLOAT_ABI_DOUBLE, "{err}");
            assert_eq!(err.contains("LP64D"), !ok, "{err}");
            assert!(!text.contains("16 KiB"), "{text}");
        }
    }
}

#[test]
fn android_pie_and_text_relocations() {
    let dir = TempDir::new("android-pie");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let file = dir.path().join("image");
    build("aarch64", "libtest.so", "void call(void) {}", &["-shared"]);
    build(
        "aarch64",
        "image",
        "extern void call(void); void _start(void) { call(); }",
        &["--dynamic-linker=/system/bin/linker64", "libtest.so"],
    );
    let (ok, _, err) = audit("aarch64-linux-android.24", &file);
    assert!(!ok && err.contains("requires PIE"), "{err}");
    for (arch, target, directive) in [
        ("x86_64", "x86_64-linux-android.24", ".quad"),
        ("i686", "i686-linux-android.24", ".long"),
    ] {
        build(
            arch,
            "image",
            &format!(r#"asm(".text\n{directive} external_symbol");"#),
            &["-shared", "-z", "notext"],
        );
        let (ok, text, err) = audit(target, &file);
        assert_eq!(ok, arch == "i686", "{text}{err}");
        assert!(format!("{text}{err}").contains("text relocations"));
    }
}

#[test]
fn audit_weak_glibc_imports() {
    use goblin::elf::{Elf, symver::VER_FLG_WEAK};
    use serde_json::{Value, json};

    let dir = TempDir::new("audit-weak");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    let file = dir.path().join("consumer.so");
    let pin = "aarch64-unknown-linux-gnu.2.38";
    let run = |target: &str| {
        let out = Command::new(cargo_portable_bin())
            .args(["audit", "--json", "--target", target])
            .arg(&file)
            .output()
            .unwrap();
        let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reports[0]["ok"], out.status.success());
        reports[0].clone()
    };
    for (version, minimum) in [("GLIBC_2.39", "2.39"), ("GLIBC_ABI_DT_RELR", "2.36")] {
        fs::write(
            dir.path().join("versions"),
            format!("{version} {{ global: a; b; }};"),
        )
        .unwrap();
        build(
            "aarch64",
            "provider.so",
            "int a, b;",
            &["-shared", "--version-script=versions"],
        );
        build(
            "aarch64",
            "consumer.so",
            "extern __attribute__((weak)) int a, b; int f(void) { return a + b; }",
            &["-shared", "provider.so"],
        );
        let mut bytes = fs::read(&file).unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        let section = |name| {
            elf.section_headers
                .iter()
                .find(|s| elf.shdr_strtab.get_at(s.sh_name) == Some(name))
                .unwrap()
        };
        let flags = version_flags_offset(&elf, version);
        let dynsym = section(".dynsym");
        let versym = section(".gnu.version").sh_offset as usize;
        let versym_size = elf.header.e_shoff as usize
            + elf
                .section_headers
                .iter()
                .position(|s| s.sh_offset as usize == versym)
                .unwrap()
                * elf.header.e_shentsize as usize
            + std::mem::offset_of!(elf::SectionHeader64<LittleEndian>, sh_size);
        let imports: Vec<_> = elf
            .dynsyms
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                matches!(elf.dynstrtab.get_at(s.st_name), Some("a" | "b")).then_some(i)
            })
            .collect();
        assert_eq!(imports.len(), 2);
        let info = |i: usize| (dynsym.sh_offset + i as u64 * dynsym.sh_entsize) as usize + 4;
        let [first, second] = [info(imports[0]), info(imports[1])];
        // Linkers differ on whether weak imports produce a weak version need.
        let original = run(pin);
        let optional = version == "GLIBC_2.39" && bytes[flags] & VER_FLG_WEAK as u8 != 0;
        assert_eq!(original["requirements"][0]["optional"], optional);
        assert_eq!(
            original["min_glibc"],
            if optional {
                Value::Null
            } else {
                json!(minimum)
            }
        );
        bytes[flags] = VER_FLG_WEAK as u8;
        fs::write(&file, &bytes).unwrap();
        if version == "GLIBC_ABI_DT_RELR" {
            let report = run("aarch64-unknown-linux-gnu.2.35");
            assert_eq!(report["min_glibc"], minimum);
            assert_eq!(report["ok"], false);
            continue;
        }
        let report = run(pin);
        assert_eq!(report["ok"], true);
        assert_eq!(report["min_glibc"], Value::Null);
        assert_eq!(report["requirements"][0]["optional"], true);
        assert_eq!(report["requirements"][0]["symbols"], json!(["a", "b"]));
        // Keep the same dependency but omit the optional versioned imports.
        build(
            "aarch64",
            "plain.so",
            "int f(void) { return 0; }",
            &["-shared", "--no-as-needed", "provider.so"],
        );
        let comparison = audit_diff::diff(&dir.path().join("plain.so"), &file);
        assert_eq!(comparison["has_regressions"], false);
        assert_eq!(comparison["changes"], json!([]));
        assert!(report["warnings"][0].as_str().unwrap().contains("fallback"));
        assert_eq!(run("aarch64-unknown-linux-gnu.2.39")["warnings"], json!([]));
        let (ok, text, _) = audit(pin, &file);
        assert!(
            ok && text.contains("optional:     GLIBC_2.39 from provider.so: a, b")
                && text.contains("warning:"),
            "{text}"
        );

        for (offset, value) in [
            (flags, 0),
            (first, elf::STB_GLOBAL << 4 | elf::STT_OBJECT),
            (second, elf::STB_HIPROC << 4 | elf::STT_OBJECT),
            // Truncate .gnu.version before the second import, leaving one weak match.
            (versym_size, (imports[1] * 2) as u8),
        ] {
            let mut mandatory = bytes.clone();
            mandatory[offset] = value;
            fs::write(&file, mandatory).unwrap();
            let report = run(pin);
            assert_eq!(report["ok"], false);
            assert_eq!(report["min_glibc"], minimum);
        }
        // A weak node with no associated imports is not evidence of optionality.
        for i in imports {
            bytes[versym + 2 * i] = 1;
        }
        fs::write(&file, bytes).unwrap();
        assert_eq!(run(pin)["ok"], false);
    }
}

fn detach_dynamic(bytes: &[u8]) -> Vec<u8> {
    let elf = goblin::elf::Elf::parse(bytes).unwrap();
    let (i, dynamic) = elf
        .program_headers
        .iter()
        .enumerate()
        .find(|(_, p)| p.p_type == elf::PT_DYNAMIC)
        .unwrap();
    let offset = elf.header.e_phoff as usize
        + i * elf.header.e_phentsize as usize
        + std::mem::offset_of!(elf::ProgramHeader64<LittleEndian>, p_offset);
    let mut detached = bytes.to_vec();
    detached[offset..offset + 8].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    detached.extend_from_slice(&bytes[dynamic.file_range()]);
    detached
}

#[test]
fn audit_weak_glibc_loader_tables() {
    use goblin::elf::{Elf, symver::VER_FLG_WEAK};
    use serde_json::Value;

    let dir = TempDir::new("audit-loader");
    let root = dir.path();
    let Some(build) = elf_builder(root) else {
        return;
    };
    let pin = "x86_64-unknown-linux-gnu.2.38";
    fs::write(
        root.join("versions"),
        "GLIBC_2.38 { global: old; }; GLIBC_2.39 { global: recent; copied; };",
    )
    .unwrap();
    build(
        "x86_64",
        "provider.so",
        "int old, recent, copied;",
        &["-shared", "--version-script=versions"],
    );
    let src = "extern int old; extern __attribute__((weak)) int recent; int _start(void) { return old + recent; }";
    let consumer = root.join("consumer.so");
    let fixture = |copy: bool| {
        if copy {
            // A direct reference to external data forces a copy relocation in the executable.
            build(
                "x86_64",
                "consumer.so",
                &format!(r#"{src} __asm__("movl copied(%rip), %eax");"#),
                &[
                    "--dynamic-linker=/lib64/ld-linux-x86-64.so.2",
                    "provider.so",
                ],
            );
        } else {
            build(
                "x86_64",
                "consumer.so",
                src,
                &["-shared", "-rpath", "/", "provider.so"],
            );
        }
        let mut bytes = fs::read(&consumer).unwrap();
        let elf = Elf::parse(&bytes).unwrap();
        if copy {
            assert!(elf.dynrelas.iter().any(|r| r.r_type == elf::R_X86_64_COPY));
        }
        // Force a weak node even when one of its imports is strong.
        let flags = version_flags_offset(&elf, "GLIBC_2.39");
        bytes[flags] = VER_FLG_WEAK as u8;
        (bytes, flags)
    };
    let (bytes, flags) = fixture(false);
    fs::write(&consumer, &bytes).unwrap();
    let (ok, text, _) = audit(pin, &consumer);
    assert!(
        ok && text.contains("min glibc:    2.38") && text.contains("warning:"),
        "{text}"
    );
    assert!(!audit("x86_64-unknown-linux-gnu.2.37", &consumer).0);

    build(
        "x86_64",
        "parent.so",
        "int parent;",
        &["-shared", "-rpath", "/", "consumer.so"],
    );
    let out = Command::new(cargo_portable_bin())
        .args([
            "audit",
            "--recursive",
            "--json",
            "--target",
            pin,
            "--sysroot",
        ])
        .arg(root)
        .arg(root.join("parent.so"))
        .output()
        .unwrap();
    let reports: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{reports}");
    let child = &reports[0]["dependencies"][0];
    assert_eq!(child["min_glibc"], "2.38");
    assert!(
        child["warnings"][0]
            .as_str()
            .unwrap()
            .contains("GLIBC_2.39")
    );

    // Leave the section pointing at a stale, same-length copy while the
    // loader sees a strong node or a strong import at the weak index.
    let elf = Elf::parse(&bytes).unwrap();
    let symbol = |name| {
        elf.dynsyms
            .iter()
            .position(|s| elf.dynstrtab.get_at(s.st_name) == Some(name))
            .unwrap()
    };
    for kind in [elf::SHT_GNU_VERNEED, elf::SHT_GNU_VERSYM] {
        let mut stale = bytes.clone();
        let (i, section) = elf
            .section_headers
            .iter()
            .enumerate()
            .find(|(_, s)| s.sh_type == kind)
            .unwrap();
        let offset = elf.header.e_shoff as usize
            + i * elf.header.e_shentsize as usize
            + std::mem::offset_of!(elf::SectionHeader64<LittleEndian>, sh_offset);
        stale[offset..offset + 8].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        stale.extend_from_slice(&bytes[section.file_range().unwrap()]);
        if kind == elf::SHT_GNU_VERNEED {
            stale[flags] = 0;
        } else {
            let start = section.sh_offset as usize;
            stale[start + 2 * symbol("old")] = bytes[start + 2 * symbol("recent")];
        }
        fs::write(&consumer, stale).unwrap();
        let (ok, text, _) = audit(pin, &consumer);
        assert!(!ok && text.contains("needs glibc 2.39"), "{kind}: {text}");
    }

    // Goblin follows p_offset, while the loader reads PT_DYNAMIC at p_vaddr.
    // Even an identical detached copy cannot establish the loader's view.
    fs::write(&consumer, detach_dynamic(&bytes)).unwrap();
    let (ok, text, _) = audit(pin, &consumer);
    assert!(!ok && text.contains("needs glibc 2.39"), "{text}");

    fs::write(&consumer, fixture(true).0).unwrap();
    let (ok, text, _) = audit(pin, &consumer);
    assert!(!ok && text.contains("copied@GLIBC_2.39"), "{text}");
}

#[test]
fn audit_warns_only_for_explicit_unversioned_bsd_pins() {
    let dir = TempDir::new("audit-bsd-pins");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    build("x86_64", "app.so", "int value;", &["-shared"]);
    let app = dir.path().join("app.so");

    // Explicitly requesting the default release is still a pin.
    for (triple, release) in [
        ("x86_64-unknown-netbsd", "10.1"),
        ("x86_64-unknown-openbsd", "8.0"),
    ] {
        let (ok, text, err) = audit(triple, &app);
        assert!(ok && !text.contains("warning:"), "{text}{err}");

        let pin = format!("{triple}.{release}");
        let (ok, text, err) = audit(&pin, &app);
        assert!(
            ok && text.contains("C library symbols are unversioned"),
            "{text}{err}"
        );
        let out = Command::new(cargo_portable_bin())
            .args(["audit", "--json", "--target", &pin])
            .arg(&app)
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(out.status.success(), "{report}");
        assert_eq!(report[0]["ok"], true);
        assert_eq!(report[0]["errors"], serde_json::json!([]));
        let warning = report[0]["warnings"][0].as_str().unwrap();
        assert!(warning.contains("cannot verify the release pin") && text.contains(warning));
    }
    let (ok, text, err) = audit("aarch64-unknown-netbsd.11", &app);
    assert!(
        !ok && err.contains("is aarch64") && !text.contains("warning:"),
        "{text}{err}"
    );
}

#[test]
fn audit_checks_elf_loaders_and_freebsd_versions() {
    use serde_json::Value;

    let dir = TempDir::new("audit-elf-targets");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    // FreeBSD 14.1 exports execvpe at FBSD_1.8, which FreeBSD 15.0 introduced.
    fs::write(
        dir.path().join("versions"),
        "FBSD_1.0 { global: old; }; FBSD_1.8 { global: execvpe; } FBSD_1.0;",
    )
    .unwrap();
    build(
        "x86_64",
        "libc.so.7",
        "int old, execvpe;",
        &["-shared", "--version-script=versions", "-soname=libc.so.7"],
    );
    let app = dir.path().join("app");
    let link = |loader: &str| {
        build(
            "x86_64",
            "app",
            "extern int old, execvpe; int _start(void) { return old + execvpe; }",
            &[&format!("--dynamic-linker={loader}"), "libc.so.7"],
        );
    };

    link("/libexec/ld-elf.so.1");
    let (ok, text, stderr) = audit("x86_64-unknown-freebsd.15", &app);
    assert!(
        ok && text.contains("requires:     FBSD_1.8 from libc.so.7") && !text.contains("warning:"),
        "{text}{stderr}"
    );
    let (ok, text, stderr) = audit("x86_64-unknown-freebsd.14.1", &app);
    let warning = "FBSD_1.8 from libc.so.7 (execvpe) first appeared in FreeBSD 15.0; 14.1 has it only if backported";
    assert!(
        ok && text.contains(&format!("warning:      {warning}"))
            && !text.contains("FBSD_1.0 from libc.so.7 (old)"),
        "{text}{stderr}"
    );
    let out = Command::new(cargo_portable_bin())
        .args(["audit", "--json", "--target", "x86_64-unknown-freebsd.14.1"])
        .arg(&app)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{report}");
    assert_eq!(report[0]["warnings"], serde_json::json!([warning]));
    for (target, error) in [
        ("x86_64-linux-android.24", "expected /system/bin/linker64"),
        ("x86_64-unknown-netbsd", "expected /usr/libexec/ld.elf_so"),
        (
            "x86_64-unknown-linux-musl",
            "expected /lib/ld-musl-x86_64.so.1",
        ),
        ("aarch64-unknown-freebsd.15", "is aarch64"),
    ] {
        let (ok, _, stderr) = audit(target, &app);
        assert!(!ok && stderr.contains(error), "{target}: {stderr}");
    }

    link("/lib/ld-musl-x86_64.so.1");
    let (ok, text, stderr) = audit("x86_64-unknown-linux-musl", &app);
    assert!(!ok && stderr.contains("libc.so.7"), "{text}{stderr}");
    let (ok, _, stderr) = audit("x86_64-unknown-linux-gnu", &app);
    assert!(
        !ok && stderr.contains("expected /lib64/ld-linux-x86-64.so.2"),
        "{stderr}"
    );
}

#[test]
fn audit_rejects_incomplete_version_needs() {
    use std::mem::{offset_of, size_of};

    let dir = TempDir::new("audit-truncated");
    let Some(build) = elf_builder(dir.path()) else {
        return;
    };
    fs::write(
        dir.path().join("versions"),
        "GLIBC_2.38 { global: old; }; GLIBC_2.39 { global: recent; };",
    )
    .unwrap();
    build(
        "aarch64",
        "provider.so",
        "int old, recent;",
        &["-shared", "--version-script=versions"],
    );
    build(
        "aarch64",
        "consumer.so",
        "extern int old, recent; int f(void) { return old + recent; }",
        &["-shared", "provider.so"],
    );
    let file = dir.path().join("consumer.so");
    let pin = "aarch64-unknown-linux-gnu.2.39";
    assert!(audit(pin, &file).0);
    let bytes = fs::read(&file).unwrap();
    let elf = goblin::elf::Elf::parse(&bytes).unwrap();
    let (i, section) = elf
        .section_headers
        .iter()
        .enumerate()
        .find(|(_, s)| s.sh_type == elf::SHT_GNU_VERNEED)
        .unwrap();
    let header = elf.header.e_shoff as usize + i * elf.header.e_shentsize as usize;
    let size = header + offset_of!(elf::SectionHeader64<LittleEndian>, sh_size);
    let info = header + offset_of!(elf::SectionHeader64<LittleEndian>, sh_info);
    let need = section.sh_offset as usize;
    let aux = need + size_of::<elf::Verneed<LittleEndian>>();
    let next = aux + offset_of!(elf::Vernaux<LittleEndian>, vna_next);
    let stride = size_of::<elf::Vernaux<LittleEndian>>();
    // One Verneed with two Vernaux entries. Even a permissive pin must not
    // turn an incomplete parse into a successful audit.
    for (offset, value) in [
        (size, (section.sh_size as usize - stride) as u8), // missing last auxiliary
        (size, 0),                                         // missing need
        (info, 2),                                         // missing second need
        (need + offset_of!(elf::Verneed<LittleEndian>, vn_next), 16),
        (need + offset_of!(elf::Verneed<LittleEndian>, vn_cnt), 1),
        (next, 0),           // premature end
        (next + stride, 16), // unterminated auxiliary chain
    ] {
        let mut broken = bytes.clone();
        broken[offset] = value;
        fs::write(&file, broken).unwrap();
        let (ok, text, err) = audit(pin, &file);
        assert!(
            !ok && err.contains("ELF version need"),
            "{offset}: {text}{err}"
        );
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn audit_elf_runtime_versions_and_search_paths() {
    use serde_json::{Value, json};

    if Command::new("g++").arg("--version").output().is_err() {
        eprintln!("skipping ELF runtime audit: g++ is not installed");
        return;
    }
    let dir = TempDir::new("audit-runtime");
    let src = dir.path().join("throw.cpp");
    fs::write(
        &src,
        "#include <stdexcept>\nint main() { throw std::runtime_error(\"test\"); }",
    )
    .unwrap();
    let build = |name: &str, dtags: &str, paths: &str| {
        let bin = dir.path().join(name);
        assert!(
            Command::new("g++")
                .arg(&src)
                .arg(format!("-Wl,--{dtags}-new-dtags,-rpath,{paths}"))
                .arg("-o")
                .arg(&bin)
                .status()
                .unwrap()
                .success()
        );
        bin
    };
    let old = build("old", "disable", "$ORIGIN/lib:/build/lib");
    let new = build("new", "enable", "relative::/opt/lib");
    let clean = build("clean", "enable", "$ORIGIN/../lib:relative");
    let run = |args: &[&str], files: &[&Path]| {
        Command::new(cargo_portable_bin())
            .args(["portable", "audit"])
            .args(args)
            .args(files)
            .output()
            .unwrap()
    };
    let out = run(&[], &[&old]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for name in ["GLIBCXX_", "CXXABI_", "GCC_", "$ORIGIN/lib:/build/lib"] {
        assert!(text.contains(name), "{text}");
    }
    let flags = ["--json", "--deny-absolute-rpath"];
    assert!(run(&flags, &[&clean]).status.success());
    let out = run(&flags, &[&old, &src, &new, &clean]);
    assert_eq!(out.status.code(), Some(1));
    let reports: Vec<Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(reports.len(), 4);
    assert_eq!(reports[0]["rpath"], json!(["$ORIGIN/lib", "/build/lib"]));
    assert_eq!(reports[0]["runpath"], json!([]));
    assert_eq!(
        reports[0]["errors"],
        json!(["absolute RPATH entry: /build/lib"])
    );
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(reports[0].get("target"), Some(&Value::Null));
    assert!(reports[0].get("dependencies").is_none());
    assert_eq!(
        reports[1],
        json!({"file":src,"ok":false,"errors":[format!(
            "failed to audit {}: expected ELF, Mach-O, PE or an Apple static archive", src.display()
        )]})
    );
    assert_eq!(reports[2]["runpath"], json!(["relative", "", "/opt/lib"]));
    assert_eq!(
        reports[2]["errors"],
        json!(["absolute RUNPATH entry: /opt/lib"])
    );
    let report = &reports[3];
    assert_eq!(report["ok"], true);
    assert_eq!(report["format"], "elf");
    assert_eq!(report["errors"], json!([]));
    let requirements = report["requirements"].as_array().unwrap();
    for (prefix, library) in [
        ("GLIBCXX_", "libstdc++.so.6"),
        ("CXXABI_", "libstdc++.so.6"),
        ("GCC_", "libgcc_s.so.1"),
    ] {
        assert!(
            requirements
                .iter()
                .any(|r| r["name"].as_str().unwrap().starts_with(prefix)
                    && r["library"] == library
                    && !r["symbols"].as_array().unwrap().is_empty()),
            "{report}"
        );
    }
}

#[test]
fn build_checks_target_outputs_but_not_host_dependencies() {
    let triple = "x86_64-unknown-linux-musl";
    if !target_installed(triple) {
        return;
    }
    let dir = TempDir::new("host-dependency");
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write(
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [build-dependencies]\nhostdep = { path = \"../hostdep\" }\n[workspace]\n",
    );
    write("app/build.rs", "fn main() { hostdep::run(); }");
    write("app/src/main.rs", "fn main() {}");
    write(
        "hostdep/Cargo.toml",
        "[package]\nname = \"hostdep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [lib]\ncrate-type = [\"lib\", \"cdylib\"]\n",
    );
    write("hostdep/src/lib.rs", "pub fn run() {}");
    let build = |args: &[&str], build_dir: Option<&Path>| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir.path().join("app"))
            .args(["build", "--target", triple])
            .args(args)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("CARGO_TARGET_DIR");
        if let Some(path) = build_dir {
            cmd.env("CARGO_BUILD_BUILD_DIR", path);
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{args:?}: {stderr}");
        assert!(!stderr.contains("hostdep."), "{args:?}: {stderr}");
        stderr
    };
    // Each target directory has the triple's name, as do its host outputs' parents.
    let named = format!("--target-dir=named/{triple}");
    for args in [
        &["--audit", "--isolated"][..],
        &["--sbom", "--isolated", "--target-dir=sbom"],
        &["--audit", &named],
    ] {
        build(args, None);
    }
    // Test executables stay in a separate build directory.
    let shared = dir.path().join("shared");
    let stderr = build(&["--audit", "--tests"], Some(&shared));
    let audited = format!("Audited {}", shared.join(triple).display());
    assert!(stderr.contains(&audited), "{stderr}");
}

#[test]
fn isolated_build_audits_only_reported_artifacts_even_when_fresh() {
    let triple = "x86_64-unknown-linux-gnu";
    if !target_installed(triple) {
        return;
    }
    let dir = TempDir::new("isolated");
    let external = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .args([
            "build",
            "--target",
            triple,
            "--target-dir=external",
            "--manifest-path",
        ])
        .arg(hello_manifest())
        .env("CARGO_TARGET_DIR", dir.path().join("unused"))
        .output()
        .unwrap();
    assert!(external.status.success(), "{external:?}");
    assert!(!dir.path().join("unused").exists());
    let configured = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .args([
            "build",
            "--isolated",
            "--target",
            triple,
            "--config",
            "build.target-dir='artifacts'",
            "--config",
            "build.build-dir='shared'",
            "--manifest-path",
        ])
        .arg(hello_manifest())
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    assert!(configured.status.success(), "{configured:?}");
    assert!(!dir.path().join("shared").exists());
    assert!(
        dir.path()
            .join("artifacts/cargo-portable/isolated")
            .is_dir()
    );
    let build = |pin: &str, success: bool| {
        let spec = format!("{triple}.{pin}");
        let out = Command::new(cargo_portable_bin())
            .args(["build", "--audit", "--isolated", "--target", &spec])
            .args(["--message-format=json", "--manifest-path"])
            .arg(hello_manifest())
            .arg("--target-dir")
            .arg(dir.path())
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.success(), success, "{stderr}");
        let messages: Vec<serde_json::Value> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(messages.last().unwrap()["success"], true);
        let artifact = messages
            .iter()
            .find(|m| m["reason"] == "compiler-artifact" && m["executable"].is_string())
            .unwrap();
        let path = PathBuf::from(artifact["executable"].as_str().unwrap());
        assert!(path.starts_with(dir.path()));
        assert!(
            stderr.contains(&spec) && stderr.contains("hello"),
            "{stderr}"
        );
        if !success {
            assert_eq!(artifact["fresh"], true);
            assert!(
                stderr.contains("needs glibc 2.34, newer than 2.17"),
                "{stderr}"
            );
            assert!(stderr.contains("@GLIBC_2.34"), "{stderr}");
        }
        (path, stderr)
    };
    let (old, _) = build("2.17", true);
    let original = fs::read(&old).unwrap();
    let (new, _) = build("2.34", true);
    assert_ne!(old, new);
    assert_eq!(fs::read(&old).unwrap(), original);
    fs::write(old.with_file_name("unrelated.so"), b"not an ELF").unwrap();
    assert_eq!(build("2.17", true).0, old);
    // Simulate a stale binary in Cargo's cache without changing its fingerprint.
    // On filesystems or Cargo versions that clone or copy the intermediate
    // binary instead of hard-linking it, replace every copy under the profile
    // directory so a fresh build does not re-uplift the original binary.
    fn replace_copies(dir: &Path, expected: &[u8], replacement: &Path) -> usize {
        let mut replaced = 0;
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                replaced += replace_copies(&path, expected, replacement);
            } else if path
                .metadata()
                .is_ok_and(|m| m.len() == expected.len() as u64)
                && fs::read(&path).is_ok_and(|bytes| bytes == expected)
            {
                fs::copy(replacement, &path).unwrap();
                replaced += 1;
            }
        }
        replaced
    }
    assert!(replace_copies(old.parent().unwrap(), &original, &new) > 0);
    build("2.17", false);

    // The same fresh-artifact path must warn but succeed for an optional excess.
    let Some(link) = elf_builder(dir.path()) else {
        return;
    };
    fs::write(
        dir.path().join("versions"),
        "GLIBC_2.39 { global: recent; };",
    )
    .unwrap();
    link(
        "x86_64",
        "provider.so",
        "int recent;",
        &["-shared", "--version-script=versions"],
    );
    link(
        "x86_64",
        "optional",
        "extern __attribute__((weak)) int recent; int _start(void) { return &recent ? recent : 0; }",
        &[
            "--dynamic-linker=/lib64/ld-linux-x86-64.so.2",
            "provider.so",
        ],
    );
    let optional = dir.path().join("optional");
    let mut bytes = fs::read(&optional).unwrap();
    let elf = goblin::elf::Elf::parse(&bytes).unwrap();
    let flags = version_flags_offset(&elf, "GLIBC_2.39");
    bytes[flags] = goblin::elf::symver::VER_FLG_WEAK as u8;
    fs::write(&optional, bytes).unwrap();
    assert!(replace_copies(old.parent().unwrap(), &fs::read(&new).unwrap(), &optional) > 0);
    let (_, stderr) = build("2.17", true);
    assert!(
        stderr
            .lines()
            .any(|line| line.contains("cargo-portable: warning:")
                && line.contains("optional GLIBC_2.39")
                && line.contains("recent")),
        "{stderr}"
    );
}

#[test]
fn audit_fails_binaries_newer_than_the_glibc_pin() {
    let mut aarch64_bin = None;
    for triple in ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"] {
        if !target_installed(triple) {
            eprintln!("skipping audit for {triple}: rustup target is not installed");
            continue;
        }
        let dir = TempDir::new(&format!("audit-{triple}"));
        let bin = build_hello(
            &format!("{triple}.2.34"),
            dir.path(),
            &[("RUSTFLAGS", "--cfg audit_gettid")],
        );

        let (ok, stdout, stderr) = audit(&format!("{triple}.2.34"), &bin);
        assert!(ok, "{triple}: audit at 2.34 failed:\n{stdout}{stderr}");
        assert!(
            stdout.contains("min glibc:    2.34 (GLIBC_2.34 from libc.so.6)"),
            "{stdout}"
        );

        // 2.34 moved __libc_start_main and the pthread symbols into libc.
        let (ok, stdout, stderr) = audit(&format!("{triple}.2.28"), &bin);
        assert!(!ok, "{triple}: audit at 2.28 passed:\n{stdout}");
        assert!(
            stdout.contains("needs glibc 2.34, newer than 2.28"),
            "{stdout}"
        );
        assert!(
            stdout.contains("    __libc_start_main@GLIBC_2.34 (libc.so.6)\n"),
            "{stdout}"
        );
        assert!(
            stdout.contains("    gettid@GLIBC_2.30 (libc.so.6)\n"),
            "{stdout}"
        );
        assert!(
            !stdout.contains("@GLIBC_2.17 "),
            "lists symbols within the pin:\n{stdout}"
        );
        assert!(stderr.contains("needs a newer glibc than"), "{stderr}");

        // Doctor checks the same version needs before a build, but a prefix
        // can contain libraries the project never uses, so it only warns.
        fs::create_dir(dir.path().join("include")).unwrap();
        fs::create_dir(dir.path().join("lib")).unwrap();
        fs::copy(&bin, dir.path().join("lib/libdemo.so.1")).unwrap();
        for (pin, warning) in [("2.28", true), ("2.34", false)] {
            let out = Command::new(cargo_portable_bin())
                .args([
                    "portable",
                    "doctor",
                    "--project",
                    "--json",
                    &format!("--target={triple}.{pin}"),
                    "--manifest-path",
                ])
                .arg(hello_manifest())
                .arg("--native-prefix")
                .arg(dir.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            let row = report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["check"] == "native-prefix")
                .unwrap();
            assert_eq!(row["level"], if warning { "warning" } else { "ok" });
            assert_eq!(
                row["message"].as_str().unwrap().contains("GLIBC_2.34"),
                warning
            );
        }

        let out = Command::new(cargo_portable_bin())
            .args([
                "portable",
                "audit",
                "--json",
                &format!("--target={triple}.2.28"),
            ])
            .arg(&bin)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        let reports: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reports[0]["min_glibc"], "2.34");
        assert_eq!(reports[0]["ok"], false);
        assert!(
            reports[0]["requirements"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| {
                    r["name"] == "GLIBC_2.34"
                        && r["symbols"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|s| s == "__libc_start_main")
                })
        );

        match aarch64_bin.take() {
            None => aarch64_bin = Some((bin, dir)),
            Some((arm, _dir)) => {
                let (ok, _, stderr) = audit(&format!("{triple}.2.34"), &arm);
                assert!(!ok, "audit passed an aarch64 binary for {triple}");
                assert!(stderr.contains("the file is aarch64"), "{stderr}");
            }
        }
    }
}
