use super::*;
use object::read::elf::{ElfFile64, ProgramHeader as _, SectionHeader as _};
use object::{Architecture, Endianness, Object as _, ObjectSection as _, elf};

fn elf_interp(elf: &ElfFile64<'_, Endianness>, data: &[u8]) -> Option<String> {
    let endian = elf.endian();
    for ph in elf.elf_program_headers() {
        if ph.p_type(endian) == elf::PT_INTERP {
            let raw = ph.data(endian, data).expect("PT_INTERP data");
            let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
            return Some(
                std::str::from_utf8(trimmed)
                    .expect("PT_INTERP UTF-8")
                    .to_string(),
            );
        }
    }
    None
}

#[test]
fn standalone_freebsd_13_uses_legacy_startup_for_c_and_cxx() {
    let triple = "x86_64-unknown-freebsd";
    let spec = "x86_64-unknown-freebsd.13";
    if !target_installed(triple) || std::env::var_os("CARGO_PORTABLE_DATA").is_none() {
        return;
    }
    let target = cargo_portable::Target::parse(spec).unwrap();
    let Ok(cc) = cross_sysroot::clang::find(&target) else {
        return;
    };
    let dir = TempDir::new("freebsd13");
    if !cc
        .assembler_command(&target)
        .current_dir(dir.path())
        .args(["-x", "c", "-c", "-", "-o", "probe.o"])
        .stdin(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
    {
        eprintln!("skipping {triple}: unsupported clang backend");
        return;
    }
    fs::write(
        dir.path().join("main.c"),
        "#include <stdlib.h>\nint main(void) { return rand(); }\n",
    )
    .unwrap();
    let run = |driver: &str, args: &[&str]| {
        Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .args([driver, "--target", spec])
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        ["-c", "main.c", "-o", "main.o"].as_slice(),
        &["main.o", "-o", "app"],
    ] {
        let out = run("cc", args);
        assert!(out.status.success(), "{out:?}");
    }
    let app = dir.path().join("app");
    let bytes = fs::read(&app).unwrap();
    let elf = goblin::elf::Elf::parse(&bytes).unwrap();
    assert_eq!(elf.interpreter, Some("/libexec/ld-elf.so.1"));
    let has = |name: &str| {
        elf.dynsyms
            .iter()
            .any(|s| elf.dynstrtab.get_at(s.st_name) == Some(name))
    };
    assert!(has("atexit") && has("exit") && !has("__libc_start1"));
    assert!(has("environ") && has("__progname"));
    let (ok, text, err) = audit(spec, &app);
    assert!(
        ok && text.contains("FBSD_1.6 from libc.so.7") && !text.contains("FBSD_1.7"),
        "{text}{err}"
    );
    fs::write(
        dir.path().join("main.cpp"),
        r#"
#include <filesystem>
#include <stdexcept>
#include <thread>
int initialized;
struct Init { Init() { ++initialized; } } init;
int main() {
    int value = 0;
    std::thread worker([&] { value = initialized; });
    worker.join();
    try { throw std::runtime_error("test"); }
    catch (const std::exception&) {
        return value == 1 && std::filesystem::is_directory("/") ? 0 : 1;
    }
}
"#,
    )
    .unwrap();
    let out = run("c++", &["-std=c++17", "main.cpp", "-o", "app-cxx"]);
    assert!(out.status.success(), "{out:?}");
    let (ok, text, err) = audit(spec, &dir.path().join("app-cxx"));
    assert!(ok && !text.contains("FBSD_1.7"), "{text}{err}");
    // Warming the native cache must not bypass Rust validation.
    let out = run("sysroot", &[]);
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("requires FreeBSD 14"),
        "{out:?}"
    );
}

#[test]
fn fortanix_sgx_links_enclave_without_host_loader() {
    let triple = "x86_64-fortanix-unknown-sgx";
    if !target_installed(triple) {
        return;
    }
    let dir = TempDir::new("sgx");
    let data = fs::read(build_hello(
        triple,
        dir.path(),
        &[("CARGO_NET_OFFLINE", "true")],
    ))
    .unwrap();
    let elf = ElfFile64::parse(&*data).unwrap();
    assert_eq!(elf.architecture(), Architecture::X86_64);
    assert_eq!(elf_interp(&elf, &data), None);
    assert!(elf.symbol_by_name("ENCLAVE_SIZE").is_some());
}

fn elf_gnu_build_id(elf: &ElfFile64<'_, Endianness>, data: &[u8]) -> Option<Vec<u8>> {
    let endian = elf.endian();
    for ph in elf.elf_program_headers() {
        if ph.p_type(endian) != elf::PT_NOTE {
            continue;
        }
        let Some(mut notes) = ph.notes(endian, data).expect("PT_NOTE parse") else {
            continue;
        };
        while let Some(note) = notes.next().expect("PT_NOTE next") {
            if note.name() == b"GNU" && note.n_type(endian) == elf::NT_GNU_BUILD_ID {
                return Some(note.desc().to_vec());
            }
        }
    }
    None
}

fn parse_glibc_version(name: &str) -> Option<(u32, u32, u32)> {
    let rest = name.strip_prefix("GLIBC_")?;
    let mut parts = rest.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().map_or(Ok(0), str::parse).ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn elf_glibc_verneed_versions(
    elf: &ElfFile64<'_, Endianness>,
    data: &[u8],
) -> Vec<(u32, u32, u32)> {
    let endian = elf.endian();
    let sections = elf.elf_section_table();
    let mut versions = Vec::new();
    for sh in sections.iter() {
        if sh.sh_type(endian) != elf::SHT_GNU_VERNEED {
            continue;
        }
        let Some((mut verneeds, link)) = sh.gnu_verneed(endian, data).expect("SHT_GNU_VERNEED")
        else {
            continue;
        };
        let strings = sections
            .strings(endian, data, link)
            .expect("verneed string table");
        while let Some((_verneed, mut aux_iter)) = verneeds.next().expect("verneed next") {
            while let Some(aux) = aux_iter.next().expect("vernaux next") {
                let name = std::str::from_utf8(aux.name(endian, strings).expect("vernaux name"))
                    .expect("vernaux UTF-8");
                if let Some(v) = parse_glibc_version(name) {
                    versions.push(v);
                }
            }
        }
    }
    versions
}

#[test]
fn linux_musl_dynamic_defaults_and_static_override() {
    use cargo_portable::{Target, audit::Audit};

    let dir = TempDir::new("musl");
    for (arch, loader, libc) in [
        ("riscv64gc", "riscv64", "riscv64"),
        ("loongarch64", "loongarch64", "loongarch64"),
        ("powerpc64", "powerpc64", "ppc64"),
    ] {
        let triple = format!("{arch}-unknown-linux-musl");
        if !target_installed(&triple) {
            eprintln!("skipping {triple}: rustup target is not installed");
            continue;
        }
        let target = Target::parse(&triple).unwrap();
        let out = Command::new(cargo_portable_bin())
            .args(["build", "--quiet", "--audit", "--target", &triple])
            .arg("--manifest-path")
            .arg(workspace_root().join("tests/fixtures/rustlib/Cargo.toml"))
            .arg("--target-dir")
            .arg(dir.path())
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
        let debug = dir.path().join(&triple).join("debug");
        for name in ["rustlib", "librustlib.so"] {
            let bytes = fs::read(debug.join(name)).unwrap();
            let elf = Audit::parse(&bytes).unwrap();
            elf.check_arch(&target).unwrap();
            assert_eq!(elf.needed, [format!("libc.musl-{libc}.so.1")]);
            assert_eq!(
                elf.interpreter,
                (name == "rustlib").then(|| format!("/lib/ld-musl-{loader}.so.1"))
            );
            if arch == "powerpc64" {
                let header = goblin::elf::Elf::parse(&bytes).unwrap().header;
                assert_eq!(header.e_flags & 3, 2, "expected ELFv2");
                let le = Target::parse("powerpc64le-unknown-linux-musl").unwrap();
                assert!(elf.check_arch(&le).is_err());
            }
        }
        let exe = build_hello(
            &triple,
            dir.path(),
            &[("RUSTFLAGS", "-Ctarget-feature=+crt-static")],
        );
        let elf = Audit::parse(&fs::read(&exe).unwrap()).unwrap();
        elf.check_arch(&target).unwrap();
        assert!(elf.interpreter.is_none() && elf.needed.is_empty());
        let (ok, text, stderr) = audit(&triple, &exe);
        assert!(ok, "{triple}: {text}{stderr}");
    }
}

#[test]
fn linux_powerpc_glibc_interpreter_and_arch() {
    use cargo_portable::{Target, audit::Audit};

    let triple = "powerpc-unknown-linux-gnu";
    if !target_installed(triple) {
        eprintln!("skipping {triple}: rustup target is not installed");
        return;
    }
    let dir = TempDir::new("powerpc");
    let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
    let elf = Audit::parse(&bytes).unwrap();
    elf.check_arch(&Target::parse(triple).unwrap()).unwrap();
    assert!(
        elf.check_arch(&Target::parse("powerpc64-unknown-linux-musl").unwrap())
            .is_err()
    );
    assert_eq!(elf.interpreter.as_deref(), Some("/lib/ld.so.1"));
}

#[test]
fn linux_big_endian_glibc_links_with_mold() {
    if Command::new("mold").arg("--version").output().is_err() {
        eprintln!("skipping big-endian glibc: mold is not on PATH");
        return;
    }
    let dir = TempDir::new("big-endian-glibc");
    for (triple, loader, machine) in [
        (
            "powerpc64-unknown-linux-gnu",
            "/lib64/ld64.so.1",
            elf::EM_PPC64,
        ),
        (
            "sparc64-unknown-linux-gnu",
            "/lib64/ld-linux.so.2",
            elf::EM_SPARCV9,
        ),
    ] {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: rustup target is not installed");
            continue;
        }
        let bin = build_hello(triple, dir.path(), &[]);
        let bytes = fs::read(&bin).unwrap();
        let file = ElfFile64::<Endianness>::parse(&*bytes).unwrap();
        assert_eq!(file.endian(), Endianness::Big);
        assert_eq!(file.elf_header().e_machine.get(file.endian()), machine);
        assert_eq!(elf_interp(&file, &bytes).as_deref(), Some(loader));
        if machine == elf::EM_PPC64 {
            // ELFv1's entry is a function descriptor, not an instruction.
            let opd = file.section_by_name(".opd").unwrap();
            assert!((opd.address()..opd.address() + opd.size()).contains(&file.entry()));
        }
        let (ok, text, stderr) = audit(triple, &bin);
        assert!(ok, "{triple}: {text}{stderr}");
    }
}

#[test]
fn illumos_and_solaris_link_against_illumos_stubs() {
    use goblin::elf::dynamic::{DT_GNU_HASH, DT_HASH};

    let dir = TempDir::new("solarish");
    for (triple, sysconf, isa) in [
        ("x86_64-unknown-illumos", "sysconf", "amd64"),
        ("x86_64-pc-solaris", "__sysconf_xpg7", "amd64"),
        ("sparcv9-sun-solaris", "__sysconf_xpg7", "sparcv9"),
    ] {
        if isa == "sparcv9" && Command::new("mold").arg("--version").output().is_err() {
            eprintln!("skipping {triple}: mold is not on PATH");
            continue;
        }
        if !target_installed(triple) {
            eprintln!("skipping {triple}: rustup target is not installed");
            continue;
        }
        let out = Command::new(cargo_portable_bin())
            .args(["build", "--quiet", "--audit", "--target", triple])
            .arg("--manifest-path")
            .arg(hello_manifest())
            .arg("--target-dir")
            .arg(dir.path())
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
        let bytes = fs::read(dir.path().join(triple).join("debug/hello")).unwrap();
        let elf = goblin::elf::Elf::parse(&bytes).unwrap();
        let loader = format!("/usr/lib/{isa}/ld.so.1");
        assert_eq!(elf.interpreter, Some(loader.as_str()), "{triple}");
        if isa == "sparcv9" {
            assert!(elf.is_64 && !elf.little_endian);
            assert_eq!(elf.header.e_machine, elf::EM_SPARCV9);
        }
        assert!(
            elf.libraries.contains(&"libc.so.1"),
            "{triple}: {:?}",
            elf.libraries
        );
        let tags: Vec<_> = elf.dynamic.unwrap().dyns.iter().map(|d| d.d_tag).collect();
        assert!(
            tags.contains(&DT_HASH) && !tags.contains(&DT_GNU_HASH),
            "{triple}: ld.so.1 reads only DT_HASH"
        );
        let dynsym = |name: &str| {
            elf.dynsyms
                .iter()
                .find(|s| elf.dynstrtab.get_at(s.st_name) == Some(name))
        };
        assert_eq!(dynsym("__fpstart").is_some(), isa == "amd64");
        // crt1.o's values-Xa.o and values-xpg6.o objects interpose libc's.
        for name in ["_lib_version", "__xpg4", "__xpg6"] {
            assert!(
                dynsym(name).is_some_and(|s| s.st_shndx != 0),
                "{triple}: {name}"
            );
        }
        assert!(
            dynsym(sysconf).is_some_and(|s| s.st_shndx == 0),
            "{triple}: {sysconf}"
        );
        assert!(
            elf_gnu_build_id(&ElfFile64::<Endianness>::parse(&*bytes).unwrap(), &bytes).is_none()
        );
    }
}

#[test]
fn linux_glibc_headers_interp_verneed_and_build_id() {
    let cases = [
        (
            "x86_64-unknown-linux-gnu.2.17",
            "x86_64-unknown-linux-gnu",
            Architecture::X86_64,
            "/lib64/ld-linux-x86-64.so.2",
        ),
        (
            "aarch64-unknown-linux-gnu.2.17",
            "aarch64-unknown-linux-gnu",
            Architecture::Aarch64,
            "/lib/ld-linux-aarch64.so.1",
        ),
    ];

    let mut checked = 0;
    for (spec, triple, expected_arch, expected_interp) in cases {
        if !target_installed(triple) {
            eprintln!("skipping {spec}: rustup target `{triple}` is not installed");
            continue;
        }
        checked += 1;

        // Default build: arch, PT_INTERP, max GLIBC verneed <= 2.17, SHA-1 build-id.
        let default_dir = TempDir::new(&format!("glibc-default-{triple}"));
        let cache = default_dir.path().join("cache");
        let default_bin = build_hello(
            spec,
            default_dir.path(),
            &[
                ("CLANG", ""),
                ("CARGO_PORTABLE_CACHE_DIR", cache.to_str().unwrap()),
            ],
        );
        assert!(!cache.join("clang").exists(), "pure Rust unpacked Clang");
        let bytes = fs::read(&default_bin).expect("read default ELF binary");
        let elf = ElfFile64::<Endianness>::parse(&*bytes).expect("parse default ELF");
        assert_eq!(elf.architecture(), expected_arch, "{spec}: architecture");
        assert_eq!(
            elf_interp(&elf, &bytes).as_deref(),
            Some(expected_interp),
            "{spec}: default PT_INTERP"
        );
        let glibc_versions = elf_glibc_verneed_versions(&elf, &bytes);
        assert!(
            !glibc_versions.is_empty(),
            "{spec}: expected at least one GLIBC_* entry in SHT_GNU_VERNEED"
        );
        let max_ver = *glibc_versions.iter().max().unwrap();
        assert!(
            max_ver <= (2, 17, 0),
            "{spec}: max GLIBC version {max_ver:?} exceeds 2.17.0 (all: {glibc_versions:?})"
        );
        let (ok, stdout, stderr) = audit(spec, &default_bin);
        assert!(ok, "{spec}: audit failed:\n{stdout}{stderr}");
        assert!(
            stdout.contains(&format!("interpreter:  {expected_interp}")),
            "{spec}: audit output:\n{stdout}"
        );
        let build_id = elf_gnu_build_id(&elf, &bytes)
            .unwrap_or_else(|| panic!("{spec}: missing NT_GNU_BUILD_ID in PT_NOTE"));
        assert_eq!(
            build_id.len(),
            20,
            "{spec}: expected 20-byte SHA-1 NT_GNU_BUILD_ID, got {} bytes",
            build_id.len()
        );
        assert!(
            build_id.iter().any(|&b| b != 0),
            "{spec}: NT_GNU_BUILD_ID is all zeroes"
        );

        // Custom dynamic linker override via -Wl,--dynamic-linker=/custom/ld.so.
        let custom_dir = TempDir::new(&format!("glibc-custom-interp-{triple}"));
        let custom_bin = build_hello(
            spec,
            custom_dir.path(),
            &[(
                "RUSTFLAGS",
                "-C link-arg=-Wl,--dynamic-linker=/custom/ld.so",
            )],
        );
        let custom_bytes = fs::read(&custom_bin).expect("read custom-interp ELF binary");
        let custom_elf =
            ElfFile64::<Endianness>::parse(&*custom_bytes).expect("parse custom-interp ELF");
        assert_eq!(
            elf_interp(&custom_elf, &custom_bytes).as_deref(),
            Some("/custom/ld.so"),
            "{spec}: custom PT_INTERP"
        );
        let (ok, _, stderr) = audit(spec, &custom_bin);
        assert!(
            !ok && stderr.contains("/custom/ld.so") && stderr.contains(expected_interp),
            "{stderr}"
        );

        // A parser that blindly drops the last byte would accept this loader.
        let endian = elf.endian();
        let interp = elf
            .elf_program_headers()
            .iter()
            .find(|ph| ph.p_type(endian) == elf::PT_INTERP)
            .unwrap();
        let end = (interp.p_offset(endian) + interp.p_filesz(endian)) as usize;
        let mut malformed = bytes;
        malformed[end - 1] = b'x';
        fs::write(&custom_bin, malformed).unwrap();
        let (ok, _, stderr) = audit(spec, &custom_bin);
        assert!(
            !ok && stderr.contains("invalid ELF interpreter"),
            "{stderr}"
        );
    }

    if checked == 0 {
        eprintln!(
            "skipping linux_glibc_headers_interp_verneed_and_build_id: no glibc targets installed"
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn glibc_sanitizers_link_their_runtime_and_start_cleanly() {
    let dir = TempDir::new("glibc-sanitizers");
    for sanitizer in ["asan", "msan", "tsan"] {
        let triple = format!("x86_64-unknown-linux-gnu{sanitizer}");
        if !target_installed(&triple) {
            eprintln!("skipping {triple}: target not installed");
            continue;
        }
        let exe = build_hello(
            &triple,
            dir.path(),
            &[("CARGO_PORTABLE_CACHE_DIR", dir.path().to_str().unwrap())],
        );
        let bytes = fs::read(&exe).unwrap();
        let elf = ElfFile64::<Endianness>::parse(&*bytes).unwrap();
        assert!(elf.symbol_by_name(&format!("__{sanitizer}_init")).is_some());
        let (ok, text, err) = audit(&triple, &exe);
        assert!(ok && !text.contains("_SC_SIGSTKSZ"), "{text}{err}");
        let (_, text, err) = audit(&format!("{triple}.2.17"), &exe);
        assert!(text.contains("_SC_SIGSTKSZ"), "{text}{err}");
        let out = Command::new(exe).output().unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
    }
}

/// `cargo portable c++` builds and links a C++ program that throws and
/// catches, pinned to glibc 2.17, and the result runs on the host.
#[test]
fn standalone_cxx_links_glibc_executable_that_catches() {
    let spec = "x86_64-unknown-linux-gnu.2.17";
    if !(cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && target_installed("x86_64-unknown-linux-gnu"))
    {
        eprintln!("skipping {spec}: needs an x86_64 Linux host with the target installed");
        return;
    }
    let target = cargo_portable::Target::parse(spec).unwrap();
    if !cross_sysroot::clang::find(&target).is_ok_and(|c| c.check_cxx_version(&target).is_ok()) {
        eprintln!("skipping {spec}: no clang that can build libc++");
        return;
    }
    let tmp = TempDir::new("standalone-cxx");
    let src = tmp.path().join("hello.cpp");
    let exe = tmp.path().join("hello");
    fs::write(
        &src,
        "#include <cstdio>\n#include <stdexcept>\nint main() { try { throw std::runtime_error(\"caught\"); } \
         catch (const std::exception &e) { std::puts(e.what()); } }\n",
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .args(["portable", "c++", "--target", spec])
        .args(["-Werror", "-fuse-ld=lld", "--ld-path=ld.lld"])
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("spawn cargo-portable c++");
    assert!(
        out.status.success(),
        "cargo portable c++ failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bytes = fs::read(&exe).expect("read ELF");
    let elf = ElfFile64::<Endianness>::parse(&*bytes).expect("parse ELF");
    let max = elf_glibc_verneed_versions(&elf, &bytes).into_iter().max();
    assert!(max.is_some_and(|v| v <= (2, 17, 0)), "max GLIBC {max:?}");

    let run = Command::new(&exe).output().expect("run hello");
    assert!(run.status.success(), "hello exited with {:?}", run.status);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "caught\n");
}

#[test]
fn glibc_cc_partial_link_preserves_relocations_without_startup_files() {
    let spec = "x86_64-unknown-linux-gnu";
    if !target_installed(spec)
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(spec).unwrap()).is_err()
    {
        return;
    }
    let tmp = TempDir::new("glibc-partial-link");
    fs::write(
        tmp.path().join("a.c"),
        "extern int external(void); int call(void) { return external(); }",
    )
    .unwrap();
    fs::write(tmp.path().join("libs.ld"), "INPUT(-latomic)\n").unwrap();
    for args in [
        &["-c", "a.c", "-o", "a.o"][..],
        &["-r", "a.o", "-o", "b.o"],
        &["-nostdlib", "-r", "a.o", "-o", "c.o"],
        &["-Werror", "--relocatable", "a.c", "-o", "d.o"],
        &["-r", "-Wl,-T,libs.ld", "a.o", "-o", "e.o"],
        &["-r", "libs.ld", "a.o", "-o", "f.o"],
        &["-r", "-Wl,-script=libs.ld", "a.o", "-o", "g.o"],
        &["-r", "-Wl,--default-script=libs.ld", "a.o", "-o", "h.o"],
    ] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .args(["cc", "--target", spec])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    for name in ["b.o", "c.o", "d.o", "e.o", "f.o", "g.o", "h.o"] {
        let data = fs::read(tmp.path().join(name)).unwrap();
        let elf = ElfFile64::<Endianness>::parse(&*data).unwrap();
        assert_eq!(elf.kind(), object::ObjectKind::Relocatable);
        assert!(elf.symbol_by_name("call").is_some());
        assert!(elf.symbol_by_name("_start").is_none());
        assert!(elf.symbol_by_name("__dso_handle").is_none());
        assert!(
            elf.section_by_name(".text")
                .unwrap()
                .relocations()
                .next()
                .is_some()
        );
    }
}

/// Copy relocations must expose the strong names glibc initializes at runtime.
#[test]
fn glibc_copy_relocations_share_weak_data_aliases() {
    let spec = "x86_64-unknown-linux-gnu.2.17";
    if !cfg!(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_env = "gnu"
    )) || !target_installed("x86_64-unknown-linux-gnu")
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(spec).unwrap()).is_err()
    {
        return;
    }
    let tmp = TempDir::new("glibc-copy-relocs");
    fs::write(
        tmp.path().join("main.c"),
        r#"
        #define _GNU_SOURCE
        #include <errno.h>
        #include <string.h>
        #include <time.h>
        #include <unistd.h>
        int main(int argc, char **argv, char **envp) {
            tzset();
            if (environ != envp) return 1;
            if (program_invocation_name != argv[0]) return 2;
            if (!program_invocation_short_name || strcmp(program_invocation_short_name, "app")) return 3;
            if (!daylight || timezone != 5 * 3600) return 4;
            return !tzname[0] || strcmp(tzname[0], "EST");
        }
        "#,
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(tmp.path())
        .args([
            "cc", "--target", spec, "-fno-pic", "-no-pie", "main.c", "-o", "app",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = Command::new(tmp.path().join("app"))
        .env("TZ", "EST5EDT,M3.2.0,M11.1.0")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

/// Multiple same-sized versions of a glibc data pair (`sys_nerr` / `_sys_nerr`)
/// must keep distinct per-version storage while unambiguous cross-version pairs
/// (`signgam` / `__signgam`) still share storage, so copy relocations never
/// collapse distinct versioned values to one address.
#[test]
fn glibc_versioned_data_aliases_keep_per_version_storage() {
    if !target_installed("x86_64-unknown-linux-gnu")
        || cross_sysroot::clang::find(
            &cargo_portable::Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap(),
        )
        .is_err()
    {
        return;
    }

    // 1. In glibc 2.17 libc.so.6, all four (sys_nerr@V, _sys_nerr@V) pairs must
    // share storage within each version and occupy four distinct addresses; in
    // glibc 2.23 libm.so.6, signgam@GLIBC_2.2.5 must share __signgam@GLIBC_2.23.
    let sysroot_dir = |spec: &str| {
        let out = Command::new(cargo_portable_bin())
            .args(["sysroot", "--target", spec])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        std::path::PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
    };
    let versioned_addrs = |path: &std::path::Path| {
        let bytes = fs::read(path).unwrap();
        let elf = goblin::elf::Elf::parse(&bytes).unwrap();
        let versym = elf.versym.unwrap();
        let mut verdefs = std::collections::HashMap::new();
        for vd in elf.verdef.unwrap().iter() {
            if vd.vd_flags == 0
                && let Some(aux) = vd.iter().next()
            {
                verdefs.insert(vd.vd_ndx, elf.dynstrtab.get_at(aux.vda_name).unwrap());
            }
        }
        let mut map = std::collections::HashMap::new();
        for (idx, sym) in elf.dynsyms.iter().enumerate() {
            if sym.st_shndx != 0
                && let Some(name) = elf.dynstrtab.get_at(sym.st_name)
                && let Some(vs) = versym.get_at(idx)
                && let Some(&ver) = verdefs.get(&(vs.vs_val & 0x7fff))
                && name != ver
            {
                map.insert((name.to_owned(), ver.to_owned()), sym.st_value);
            }
        }
        map
    };
    let libc_217 = versioned_addrs(&sysroot_dir("x86_64-unknown-linux-gnu.2.17").join("libc.so.6"));
    let mut nerr_addrs = std::collections::BTreeSet::new();
    for ver in ["GLIBC_2.2.5", "GLIBC_2.3", "GLIBC_2.4", "GLIBC_2.12"] {
        let pub_addr = libc_217[&("sys_nerr".into(), ver.into())];
        let priv_addr = libc_217[&("_sys_nerr".into(), ver.into())];
        assert_ne!(pub_addr, 0);
        assert_eq!(
            pub_addr, priv_addr,
            "sys_nerr@{ver} must alias _sys_nerr@{ver}"
        );
        assert!(nerr_addrs.insert(pub_addr), "duplicate storage at {ver}");
    }
    let libm_223 = versioned_addrs(&sysroot_dir("x86_64-unknown-linux-gnu.2.23").join("libm.so.6"));
    assert_eq!(
        libm_223[&("signgam".into(), "GLIBC_2.2.5".into())],
        libm_223[&("__signgam".into(), "GLIBC_2.23".into())],
    );

    // 2. Link and run copy-relocation executables paired with a DSO reading a
    // different version on both 2.17 (default GLIBC_2.12 vs compat GLIBC_2.2.5)
    // and 2.32 (all sys_nerr versions compat-only, as on modern glibc).
    let tmp = TempDir::new("glibc-versioned-data-aliases");
    for (spec, lib_symver, main_symver, main_sym, sub_order, expected_exports) in [
        (
            "x86_64-unknown-linux-gnu.2.17",
            ".symver probe_sym, sys_nerr@GLIBC_2.2.5",
            "",
            "sys_nerr",
            "subl %eax, %ebx\nmovl %ebx, %eax",
            &["sys_nerr", "_sys_nerr"][..],
        ),
        (
            "x86_64-unknown-linux-gnu.2.32",
            ".symver probe_sym, _sys_nerr@GLIBC_2.12",
            ".symver main_sym, sys_nerr@GLIBC_2.2.5",
            "main_sym",
            "subl %ebx, %eax",
            &["sys_nerr"][..],
        ),
    ] {
        let sub = tmp.path().join(spec);
        fs::create_dir_all(&sub).unwrap();
        fs::write(
            sub.join("lib.s"),
            format!(
                r#"
                .text
                .globl read_other
                .type read_other, %function
                {lib_symver}
                read_other:
                    movq probe_sym@GOTPCREL(%rip), %rax
                    movl (%rax), %eax
                    ret
                "#
            ),
        )
        .unwrap();
        fs::write(
            sub.join("main.s"),
            format!(
                r#"
                .text
                .globl main
                .type main, %function
                {main_symver}
                main:
                    pushq %rbx
                    movl {main_sym}(%rip), %ebx
                    call read_other
                    {sub_order}
                    cmpl $10, %eax
                    sete %al
                    movzbl %al, %eax
                    xorl $1, %eax
                    popq %rbx
                    ret
                "#
            ),
        )
        .unwrap();
        let cc = |args: &[&str]| {
            let out = Command::new(cargo_portable_bin())
                .current_dir(&sub)
                .args(["cc", "--target", spec])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{spec}: {out:?}");
        };
        cc(&["-shared", "-fPIC", "lib.s", "-o", "libprobe.so"]);
        cc(&[
            "-no-pie",
            "main.s",
            "./libprobe.so",
            "-Wl,-rpath,$ORIGIN",
            "-o",
            "app",
        ]);

        let bytes = fs::read(sub.join("app")).unwrap();
        let elf = goblin::elf::Elf::parse(&bytes).unwrap();
        for &wanted in expected_exports {
            let syms: Vec<_> = elf
                .dynsyms
                .iter()
                .filter(|s| s.st_shndx != 0 && elf.dynstrtab.get_at(s.st_name) == Some(wanted))
                .collect();
            assert_eq!(syms.len(), 1, "{spec}: expected one copied {wanted}");
            assert_eq!(syms[0].st_size, 4);
        }
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            let out = Command::new(sub.join("app"))
                .current_dir(&sub)
                .output()
                .unwrap();
            assert!(out.status.success(), "{spec}: {out:?}");
        }
    }
}

/// Unversioned BSD data aliases must also share storage so copy relocations
/// export the internal names (`_tzname`, `_C_compat_bsdctype`) libc writes to.
#[test]
fn netbsd_copy_relocations_share_unversioned_data_aliases() {
    let spec = "x86_64-unknown-netbsd";
    if !target_installed(spec)
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(spec).unwrap()).is_err()
    {
        return;
    }
    let tmp = TempDir::new("netbsd-copy-relocs");
    // Raw assembly avoids downloading the NetBSD C header pack in offline runs.
    fs::write(
        tmp.path().join("main.s"),
        r#"
        .text
        .globl main
        .type main, %function
        main:
            movq tzname(%rip), %rax
            movzbq _C_ctype_(%rip), %rcx
            xorl %eax, %eax
            ret
        "#,
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(tmp.path())
        .args(["cc", "--target", spec, "-no-pie", "main.s", "-o", "app"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    use object::ObjectSymbol as _;
    let bytes = fs::read(tmp.path().join("app")).unwrap();
    let elf = object::File::parse(&*bytes).unwrap();
    let dynsym = |name: &str| {
        elf.dynamic_symbols()
            .find(|s| s.name() == Ok(name))
            .unwrap_or_else(|| panic!("missing dynamic symbol {name}"))
    };
    let tz = dynsym("tzname");
    let internal_tz = dynsym("_tzname");
    assert_ne!(tz.address(), 0);
    assert_eq!(tz.address(), internal_tz.address());
    assert_eq!(tz.size(), 16);

    let ctype = dynsym("_C_ctype_");
    let compat_ctype = dynsym("_C_compat_bsdctype");
    assert_ne!(ctype.address(), 0);
    assert_eq!(ctype.address(), compat_ctype.address());
    assert_eq!(ctype.size(), 257);
}

/// The loader runs executable preinit once and each globally loaded DSO's own callbacks.
#[test]
fn glibc_preinit_runs_once_and_legacy_ctors_and_dtors_are_local_to_each_dso() {
    let spec = "x86_64-unknown-linux-gnu.2.17";
    if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
        || !target_installed("x86_64-unknown-linux-gnu")
        || cross_sysroot::clang::find(&cargo_portable::Target::parse(spec).unwrap()).is_err()
    {
        return;
    }
    let tmp = TempDir::new("glibc-ctors");
    let cc = |args: &[&str]| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(tmp.path())
            .args(["cc", "--target", spec])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    fs::write(
        tmp.path().join("lib.c"),
        r#"
        #include <stdio.h>
        #include <stdlib.h>
        #include <pthread.h>
        static void closed(void) { puts(NAME " closed"); }
        static void stale(void) { abort(); }
        __attribute__((constructor)) static void register_callbacks(void) {
            if (atexit(closed) || at_quick_exit(stale) || pthread_atfork(stale, NULL, NULL))
                abort();
        }
        static void first(void) { puts(NAME "1"); }
        static void second(void) { puts(NAME "2"); }
        // Force padding after each pointer-sized CRT sentinel.
        static void (*ctors[])(void) __attribute__((used, aligned(16), section(".ctors"))) = {first, second};
        static void (*dtors[])(void) __attribute__((used, aligned(16), section(".dtors"))) = {first, second};
        "#,
    )
    .unwrap();
    for name in ["a", "b"] {
        cc(&[
            "-shared",
            "-fPIC",
            &format!("-DNAME=\"{name}\""),
            "lib.c",
            "-o",
            &format!("{name}.so"),
        ]);
    }
    // Clang registers this destructor directly with __cxa_atexit. No C
    // registration wrapper should be needed to get cleanup at dlclose.
    fs::write(
        tmp.path().join("direct.cpp"),
        r#"
        extern "C" int puts(const char *);
        struct Guard { ~Guard() { puts("C++ closed"); } } guard;
        __attribute__((destructor)) static void ordinary() { puts("ordinary"); }
        __attribute__((destructor(101))) static void late() { puts("late"); }
        "#,
    )
    .unwrap();
    cc(&[
        "-fPIC",
        "-fno-exceptions",
        "-c",
        "direct.cpp",
        "-o",
        "direct.o",
    ]);
    cc(&["-shared", "direct.o", "-o", "direct.so"]);
    // A libc-free image must link with -z defs and unload without a provider.
    fs::write(tmp.path().join("empty.c"), "int value;").unwrap();
    cc(&[
        "-shared",
        "-nodefaultlibs",
        "-Wl,-z,defs",
        "empty.c",
        "-o",
        "empty.so",
    ]);
    fs::write(
        tmp.path().join("main.c"),
        r#"
        #define _GNU_SOURCE
        #include <dlfcn.h>
        #include <stdio.h>
        #include <stdlib.h>
        #include <sys/wait.h>
        #include <unistd.h>
        static int count;
        static void before(void) { ++count; }
        __attribute__((used, section(".preinit_array")))
        static void (*const preinit)(void) = before;
        void selected(void) { puts("selected"); }
        __attribute__((constructor)) static void init(void) { puts("ctor"); }
        int main(void) {
            printf("preinit: %d\n", count);
            void *empty = dlmopen(LM_ID_NEWLM, "./empty.so", RTLD_NOW);
            if (!empty || dlsym(empty, "__cxa_finalize") || dlclose(empty)) return 1;
            void *direct = dlopen("./direct.so", RTLD_NOW);
            if (!direct || dlclose(direct)) return 1;
            void *a = dlopen("./a.so", RTLD_NOW | RTLD_GLOBAL);
            void *b = dlopen("./b.so", RTLD_NOW | RTLD_GLOBAL);
            puts("loaded");
            if (!a || !b || dlclose(b) || dlclose(a)) return 1;
            // Neither fork nor quick_exit may call into the unloaded images.
            pid_t pid = fork();
            if (!pid) quick_exit(0);
            int status;
            return pid < 0 || waitpid(pid, &status, 0) != pid || status != 0;
        }
        "#,
    )
    .unwrap();
    cc(&["main.c", "-Wl,-init,selected", "-ldl", "-o", "main"]);
    let run = || {
        let out = Command::new(tmp.path().join("main"))
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "selected\nctor\npreinit: 1\nordinary\nC++ closed\nlate\na2\na1\nb2\nb1\nloaded\nb1\nb2\nb closed\na1\na2\na closed\n"
        );
    };
    run();
    let libc = cc(&["-print-file-name=libc.so.6"]);
    assert!(Path::new(libc.trim()).is_absolute());
    let resolved = tmp.path().join("libc-2.17.so");
    fs::copy(libc.trim(), &resolved).unwrap();
    fs::write(tmp.path().join("deps.rsp"), "-lc\n").unwrap();
    fs::write(tmp.path().join("deps.ld"), "INPUT(-lc)\n").unwrap();
    for input in [
        "-l:libc.so.6",
        libc.trim(),
        resolved.to_str().unwrap(),
        "-Wl,@deps.rsp",
        "deps.ld",
    ] {
        cc(&[
            "-shared",
            "-nodefaultlibs",
            "direct.o",
            input,
            "-o",
            "direct.so",
        ]);
        run();
    }
    // Growing the dynamic table can move it away from its link-time address.
    if Command::new("patchelf").arg("--version").output().is_ok() {
        let out = Command::new("patchelf")
            .current_dir(tmp.path())
            .args(["--add-needed", "libm.so.6", "main"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        run();
    }
}

/// `-Clink-arg=-fuse-ld=mold` (or wild, or `--ld-path=`) links with that linker instead of
/// rust-lld, with the same glibc 2.17 pin, and the binary runs.
#[test]
fn linux_glibc_links_with_mold_and_wild() {
    let spec = "x86_64-unknown-linux-gnu.2.17";
    if !(cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && target_installed("x86_64-unknown-linux-gnu"))
    {
        eprintln!("skipping {spec}: needs an x86_64 Linux host with the target installed");
        return;
    }
    for (linker, flag, comment) in [
        ("mold", "-fuse-ld=mold", "mold "),
        // clang's spelling, which takes precedence over rustc's -fuse-ld=lld.
        ("mold", "--ld-path=mold", "mold "),
        ("wild", "-fuse-ld=wild", "Wild "),
    ] {
        if Command::new(linker).arg("--version").output().is_err() {
            eprintln!("skipping {linker}: not on PATH");
            continue;
        }
        let tmp = TempDir::new(&format!("fuse-ld-{linker}"));
        let flags = format!("-Clink-arg={flag}");
        let bin = build_hello(spec, tmp.path(), &[("RUSTFLAGS", &flags)]);

        let bytes = fs::read(&bin).expect("read ELF");
        let elf = ElfFile64::<Endianness>::parse(&*bytes).expect("parse ELF");
        let section = elf.section_by_name(".comment").expect(".comment section");
        let text = String::from_utf8_lossy(section.data().unwrap()).into_owned();
        assert!(
            text.contains(comment),
            "{linker} did not link hello: {text:?}"
        );
        let max = elf_glibc_verneed_versions(&elf, &bytes).into_iter().max();
        assert!(max.is_some_and(|v| v <= (2, 17, 0)), "max GLIBC {max:?}");

        let run = Command::new(&bin).output().expect("run hello");
        assert!(run.status.success(), "hello exited with {:?}", run.status);
        assert!(String::from_utf8_lossy(&run.stdout).starts_with("hello "));
    }
}
