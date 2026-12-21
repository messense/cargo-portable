use super::*;
use object::read::elf::{FileHeader, ProgramHeader as _};
use object::{Endianness, Object as _, elf};

#[test]
#[ignore = "requires nightly with rust-src"]
fn source_std_multi_target_global_flags() {
    let dir = TempDir::new("source-multi");
    fs::create_dir(dir.path().join(".cargo")).unwrap();
    fs::write(
        dir.path().join(".cargo/config.toml"),
        "[target.aarch64_be-unknown-linux-gnu]\nrustflags=['--cfg','masked']\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\n[package]\nname='multi'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n",
    ).unwrap();
    for (key, flags, expected) in [
        ("RUSTFLAGS", "--cfg plain", "plain"),
        (
            "CARGO_ENCODED_RUSTFLAGS",
            "--cfg\x1fmode=\"two words\"",
            "mode=\"two words\"",
        ),
    ] {
        fs::write(dir.path().join("lib.rs"), format!(
            "#[cfg(any(masked,not({expected})))] compile_error!(\"wrong flags\");\npub fn name() -> String {{ String::new() }}"
        )).unwrap();
        let out = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .args([
                "build",
                "--target",
                "aarch64_be-unknown-linux-gnu",
                "--target",
                "mipsisa64r6el-unknown-linux-gnuabi64",
            ])
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env("RUSTFLAGS", "--cfg masked")
            .env(key, flags)
            .output()
            .unwrap();
        assert!(out.status.success(), "{key}: {out:?}");
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn source_std_doc_preserves_rustdocflags() {
    let dir = TempDir::new("source-doc");
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\n[package]\nname='manual'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("lib.rs"),
        "#[cfg(not(docs_enabled))] compile_error!(\"lost rustdoc flags\");\npub fn name() -> String { String::new() }",
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .args([
            "doc",
            "--no-deps",
            "--target",
            "riscv32gc-unknown-linux-gnu",
        ])
        .env_remove("CARGO_ENCODED_RUSTDOCFLAGS")
        .env("RUSTDOCFLAGS", "--cfg docs_enabled")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
#[ignore = "requires nightly with rust-src, clang, make and network access for musl"]
fn linux_source_std_abis() {
    use cargo_portable::{Target, audit::Audit};
    let dir = TempDir::new("source-std");
    for (triple, interpreter) in [
        (
            "aarch64_be-unknown-linux-gnu",
            "/lib/ld-linux-aarch64_be.so.1",
        ),
        ("mips-unknown-linux-gnu", "/lib/ld.so.1"),
        ("mips64el-unknown-linux-gnuabi64", "/lib64/ld.so.1"),
        (
            "mipsisa32r6el-unknown-linux-gnu",
            "/lib/ld-linux-mipsn8.so.1",
        ),
        (
            "mipsisa64r6-unknown-linux-gnuabi64",
            "/lib64/ld-linux-mipsn8.so.1",
        ),
        (
            "riscv32gc-unknown-linux-gnu",
            "/lib/ld-linux-riscv32-ilp32d.so.1",
        ),
        ("mips64-openwrt-linux-musl", "/lib/ld-musl-mips64-sf.so.1"),
        ("mips64-unknown-linux-muslabi64", "/lib/ld-musl-mips64.so.1"),
        ("mipsel-unknown-linux-musl", "/lib/ld-musl-mipsel-sf.so.1"),
    ] {
        let exe = build_hello(triple, dir.path(), &[]);
        let elf = Audit::parse(&fs::read(exe).unwrap()).unwrap();
        elf.check_arch(&Target::parse(triple).unwrap()).unwrap();
        assert_eq!(elf.interpreter.as_deref(), Some(interpreter), "{triple}");
    }
}

#[test]
#[ignore = "requires nightly with rust-src, clang, make and network access for musl"]
fn musl_32bit_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    let dir = TempDir::new("musl32");
    for (triple, loader) in [
        (
            "thumbv7neon-unknown-linux-musleabihf",
            "/lib/ld-musl-armhf.so.1",
        ),
        ("powerpc-unknown-linux-musl", "/lib/ld-musl-powerpc.so.1"),
        (
            "powerpc-unknown-linux-muslspe",
            "/lib/ld-musl-powerpc-sf.so.1",
        ),
    ] {
        let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        audit.check_arch(&Target::parse(triple).unwrap()).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some(loader), "{triple}");
        assert!(
            audit.needed.iter().any(|n| n == "libgcc_s.so.1"),
            "{triple}"
        );
        if triple.starts_with("thumb") {
            let header = elf::FileHeader32::<Endianness>::parse(&*bytes).unwrap();
            assert_ne!(
                header.e_flags(header.endian().unwrap()) & elf::EF_ARM_ABI_FLOAT_HARD,
                0
            );
            assert_eq!(header.e_entry(header.endian().unwrap()) & 1, 1);
        }
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn openbsd_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    fn check_headers<H: FileHeader>(bytes: &[u8]) {
        const PT_OPENBSD_NOBTCFI: u32 = 0x65a3_dbe8;
        let header = H::parse(bytes).unwrap();
        let endian = header.endian().unwrap();
        assert_eq!(header.e_ident().os_abi, elf::ELFOSABI_OPENBSD);
        assert!(
            header
                .program_headers(endian, bytes)
                .unwrap()
                .iter()
                .any(|ph| ph.p_type(endian) == PT_OPENBSD_NOBTCFI)
        );
    }
    let dir = TempDir::new("openbsd");
    for triple in [
        "x86_64-unknown-openbsd",
        "i686-unknown-openbsd",
        "aarch64-unknown-openbsd",
        "powerpc-unknown-openbsd",
        "powerpc64-unknown-openbsd",
        "riscv64gc-unknown-openbsd",
    ] {
        let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        audit.check_arch(&Target::parse(triple).unwrap()).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some("/usr/libexec/ld.so"));
        assert!(audit.needed.iter().any(|n| n == "libc++abi.so"), "{triple}");
        if audit.is_64 {
            check_headers::<elf::FileHeader64<Endianness>>(&bytes);
        } else {
            check_headers::<elf::FileHeader32<Endianness>>(&bytes);
        }
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn freebsd_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    let dir = TempDir::new("freebsd");
    for triple in [
        "armv6-unknown-freebsd",
        "armv7-unknown-freebsd",
        "powerpc-unknown-freebsd",
        "riscv64gc-unknown-freebsd",
        "powerpc64-unknown-freebsd",
        "powerpc64le-unknown-freebsd",
    ] {
        let audit = Audit::parse(&fs::read(build_hello(triple, dir.path(), &[])).unwrap()).unwrap();
        audit.check_arch(&Target::parse(triple).unwrap()).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some("/libexec/ld-elf.so.1"));
        assert!(audit.needed.iter().any(|n| n == "libc.so.7"), "{triple}");
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn netbsd_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    let dir = TempDir::new("netbsd");
    for triple in [
        "aarch64-unknown-netbsd",
        "aarch64_be-unknown-netbsd",
        "armv6-unknown-netbsd-eabihf",
        "armv7-unknown-netbsd-eabihf",
        "mipsel-unknown-netbsd",
        "powerpc-unknown-netbsd",
        "i586-unknown-netbsd",
        "i686-unknown-netbsd",
        "riscv64gc-unknown-netbsd",
    ] {
        let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
        // MIPS lld expects __start and can silently leave e_entry at zero.
        assert_ne!(object::File::parse(&*bytes).unwrap().entry(), 0, "{triple}");
        let audit = Audit::parse(&bytes).unwrap();
        audit.check_arch(&Target::parse(triple).unwrap()).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some("/usr/libexec/ld.elf_so"));
        assert!(audit.needed.iter().any(|n| n == "libc.so.12"), "{triple}");
    }
}
