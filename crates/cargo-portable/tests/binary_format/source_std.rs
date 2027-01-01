use super::*;
use object::read::elf::{FileHeader, ProgramHeader as _};
use object::{Endianness, Object as _, ObjectSection as _, elf};

#[test]
#[ignore = "requires i686 musl and x86_64 GNU std, clang and the header pack"]
fn multi_target_coverage_with_spaced_cache() {
    let dir = TempDir::new("multi-coverage");
    let musl = "i686-unknown-linux-musl";
    let out = Command::new(cargo_portable_bin())
        .args([
            "build",
            "--target",
            musl,
            "--target",
            "x86_64-unknown-linux-gnu",
            "--manifest-path",
        ])
        .arg(hello_manifest())
        .env("CARGO_TARGET_DIR", dir.path().join("target dir"))
        .env("CARGO_PORTABLE_CACHE_DIR", dir.path().join("cache dir"))
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env("CARGO_BUILD_RUSTFLAGS", "-Cinstrument-coverage")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read(dir.path().join("target dir").join(musl).join("debug/hello")).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    assert!(file.section_by_name("__llvm_covmap").is_some());
}

#[test]
fn source_cache_commands_require_matching_receipts() {
    let dir = TempDir::new("source-cache");
    let cache = |op: &str| {
        Command::new(cargo_portable_bin())
            .env("CARGO_PORTABLE_CACHE_DIR", dir.path())
            .args(["cache", op])
            .output()
            .unwrap()
    };
    let empty_digest = cross_sysroot::data::hex_sha256(&[]);
    let keys = [
        "glibc-runtime/test",
        "mingw/dxguid/test",
        "mingw/implib/i686/test",
        "mingw/implib/x86_64/test",
        "mingw/test",
        "musl-runtime/test",
        "rust-std/test",
        "sources/test",
    ];
    let ignored = [
        "unknown/test",
        "mingw/other/test",
        "mingw/implib/i686/extra/test",
    ];
    for key in ignored {
        let entry = dir.path().join(key);
        fs::create_dir_all(&entry).unwrap();
        fs::write(
            entry.join(".cargo-portable-v1"),
            format!("{key}\n{empty_digest}"),
        )
        .unwrap();
    }
    #[cfg(unix)]
    {
        let outside = dir.path().join("outside/test");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join(".cargo-portable-v1"),
            format!("mingw/implib/link/test\n{empty_digest}"),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("outside"),
            dir.path().join("mingw/implib/link"),
        )
        .unwrap();
    }
    for key in keys {
        let entry = dir.path().join(key);
        fs::create_dir_all(&entry).unwrap();
        fs::write(entry.with_extension("lock"), []).unwrap();
        let receipt = format!("{key}\n{empty_digest}");
        fs::write(entry.join(".cargo-portable-v1"), &receipt).unwrap();
        let foreign = entry.with_extension("other");
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join(".cargo-portable-v1"), receipt).unwrap();
    }
    let list = cache("list");
    assert!(list.status.success(), "{list:?}");
    assert_eq!(
        String::from_utf8(list.stdout)
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        keys
    );
    assert!(cache("verify").status.success());
    fs::write(dir.path().join("sources/test/extra"), []).unwrap();
    let invalid = cache("verify");
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid sources/test"));
    assert!(cache("clean").status.success());
    for key in ignored {
        assert!(dir.path().join(key).is_dir());
    }
    #[cfg(unix)]
    assert!(dir.path().join("outside/test").is_dir());
    for key in keys {
        assert!(!dir.path().join(key).exists());
        assert!(dir.path().join(key).with_extension("other").is_dir());
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn dragonfly_and_android_check_required_packs_before_building_std() {
    let dir = TempDir::new("pack-preflight");
    let cache = dir.path().join("cache");
    let android = "riscv64-linux-android.35";
    let asset = "cross-sysroot-android-20261223.tar.xz";
    fs::write(dir.path().join(asset), b"invalid").unwrap();
    for (target, local, expected) in [
        (
            "x86_64-unknown-dragonfly",
            false,
            "-dragonfly.tar.xz offline",
        ),
        (android, false, "-android-20261223.tar.xz offline"),
        (android, true, "has sha256"),
    ] {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir.path())
            .args(["prepare", "--target", target])
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .env_remove("CARGO_PORTABLE_ANDROID_SYSROOT")
            .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
            .env_remove("CARGO_PORTABLE_DATA")
            .env_remove("CARGO_NET_OFFLINE");
        if local {
            cmd.env("CARGO_PORTABLE_DATA", dir.path());
        } else {
            cmd.arg("--offline");
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains(expected),
            "{out:?}"
        );
        assert!(
            !stderr.contains("downloading") && !stderr.contains("building std"),
            "{stderr}"
        );
        assert!(!cache.join("rust-std").exists());
    }
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn source_musl_rejects_missing_or_invalid_inputs_before_building_std() {
    let dir = TempDir::new("musl-preflight");
    let cache = dir.path().join("cache");
    let bad = dir.path().join("bad.tar.gz");
    fs::write(&bad, b"not musl").unwrap();
    let check = |local: bool, expected: &str| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir.path())
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .env_remove("CARGO_PORTABLE_MUSL_SOURCE")
            .args(["prepare", "--target", "powerpc-unknown-linux-musl"]);
        if local {
            cmd.env("CARGO_PORTABLE_MUSL_SOURCE", &bad);
        } else {
            cmd.arg("--offline");
        }
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains(expected),
            "{out:?}"
        );
        assert!(!stderr.contains("downloading") && !stderr.contains("building std"));
        assert!(!cache.join("rust-std").exists());
    };
    check(false, "missing musl-1.2.5.tar.gz offline");
    check(true, "unexpected SHA-256");
    let source = cache.join("sources/musl-1.2.5");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("musl.tar.gz"), b"unowned").unwrap();
    check(false, "cannot repair unowned cache entry");
    assert_eq!(fs::read(source.join("musl.tar.gz")).unwrap(), b"unowned");
}

#[test]
#[ignore = "requires nightly with rust-src, PowerPC clang, musl source and the C++ pack"]
fn source_musl_cxx_uses_shared_unwinder() {
    let dir = TempDir::new("musl-cxx");
    fs::write(
        dir.path().join("throw.cpp"),
        "int main() { try { throw 1; } catch (int) { return 0; } }",
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir.path())
        .args([
            "c++",
            "--target",
            "powerpc-unknown-linux-musl",
            "throw.cpp",
            "-o",
            "throw",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read(dir.path().join("throw")).unwrap();
    let audit = cargo_portable::audit::Audit::parse(&bytes).unwrap();
    assert!(audit.needed.iter().any(|lib| lib == "libgcc_s.so.1"));
}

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
        (
            "CARGO_BUILD_RUSTFLAGS",
            "--cfg plain",
            "any(all(target_arch=\"aarch64\",masked,not(plain)),all(target_arch=\"mips64r6\",plain,not(masked)))",
        ),
        ("RUSTFLAGS", "--cfg plain", "all(plain,not(masked))"),
        (
            "CARGO_ENCODED_RUSTFLAGS",
            "--cfg\x1fmode=\"two words\"",
            "all(mode=\"two words\",not(masked))",
        ),
    ] {
        fs::write(dir.path().join("lib.rs"), format!(
            "#[cfg(not({expected}))] compile_error!(\"wrong flags\");\npub fn name() -> String {{ String::new() }}"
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
            .env(
                "CARGO_PORTABLE_CACHE_DIR",
                dir.path().join("cache with spaces"),
            )
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTFLAGS")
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
#[ignore = "requires nightly with rust-src, clang and musl source"]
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
        ("sparc-unknown-linux-gnu", "/lib/ld-linux.so.2"),
        ("mips64-openwrt-linux-musl", "/lib/ld-musl-mips64-sf.so.1"),
        ("mips64-unknown-linux-muslabi64", "/lib/ld-musl-mips64.so.1"),
        ("mipsel-unknown-linux-musl", "/lib/ld-musl-mipsel-sf.so.1"),
    ] {
        let target = Target::parse(triple).unwrap();
        if let Some(emulation) = target.bfd_emulation()
            && cross_sysroot::toolchain::find_bfd(emulation).is_err()
        {
            eprintln!("skipping {triple}: GNU ld ({emulation}) is not on PATH");
            continue;
        }
        let exe = build_hello(triple, dir.path(), &[]);
        let elf = Audit::parse(&fs::read(exe).unwrap()).unwrap();
        elf.check_arch(&target).unwrap();
        assert_eq!(elf.interpreter.as_deref(), Some(interpreter), "{triple}");
    }
}

#[test]
#[ignore = "requires nightly with rust-src, clang and musl source"]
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
#[ignore = "requires nightly with rust-src, clang and the DragonFly pack"]
fn dragonfly_source_std_supports_both_panic_strategies() {
    let dir = TempDir::new("panic-strategy");
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.rs"), "fn main() { panic!() }").unwrap();
    let manifest = "[workspace]\n[package]\nname='probe'\nversion='0.1.0'\nedition='2021'\n";
    // Share only our std cache. Cargo must link a fresh executable each time.
    for case in ["env-abort", "default", "manifest-abort"] {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir.path())
            .args(["build", "--release", "--target", "x86_64-unknown-dragonfly"])
            .env("CARGO_PORTABLE_CACHE_DIR", dir.path().join("cache"))
            .env("CARGO_TARGET_DIR", dir.path().join(case))
            .env_remove("CARGO_PROFILE_RELEASE_PANIC")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS");
        if case == "env-abort" {
            cmd.env("CARGO_PROFILE_RELEASE_PANIC", "abort");
        }
        let profile = if case == "manifest-abort" {
            "[profile.release]\npanic='abort'\n"
        } else {
            ""
        };
        fs::write(
            dir.path().join("Cargo.toml"),
            format!("{manifest}{profile}"),
        )
        .unwrap();
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{case}: {out:?}");
    }
}

#[test]
#[ignore = "requires nightly with rust-src, clang and the DragonFly pack"]
fn dragonfly_source_std_and_c_elf() {
    use cargo_portable::{Target, audit::Audit};
    use object::{ObjectSection as _, ObjectSymbol as _, SymbolKind};

    let dir = TempDir::new("dragonfly");
    let triple = "x86_64-unknown-dragonfly";
    let out = Command::new(cargo_portable_bin())
        .args(["build", "--locked", "--target", triple, "--manifest-path"])
        .arg(workspace_root().join("tests/fixtures/dragonfly/Cargo.toml"))
        .arg("--target-dir")
        .arg(dir.path())
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = fs::read(dir.path().join(triple).join("debug/dragonfly")).unwrap();
    let audit = Audit::parse(&bytes).unwrap();
    audit.check(&Target::parse(triple).unwrap()).unwrap();
    assert_eq!(
        audit.interpreter.as_deref(),
        Some("/usr/libexec/ld-elf.so.2")
    );
    assert_eq!(audit.needed, ["libpthread.so.0", "libc.so.8"]);
    let file = object::File::parse(&*bytes).unwrap();
    let notes = file.section_by_name(".note.tag").unwrap().data().unwrap();
    assert_eq!(
        notes.windows(10).filter(|s| *s == b"DragonFly\0").count(),
        2
    );
    for name in ["environ", "__progname"] {
        assert!(
            file.dynamic_symbols()
                .any(|s| s.name() == Ok(name) && s.is_definition())
        );
    }
    assert!(
        file.dynamic_symbols()
            .any(|s| s.name() == Ok("errno") && s.kind() == SymbolKind::Tls)
    );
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
    let has_mold = Command::new("mold").arg("--version").output().is_ok();
    let dir = TempDir::new("openbsd");
    for triple in [
        "x86_64-unknown-openbsd",
        "i686-unknown-openbsd",
        "aarch64-unknown-openbsd",
        "powerpc-unknown-openbsd",
        "powerpc64-unknown-openbsd",
        "riscv64gc-unknown-openbsd",
        "sparc64-unknown-openbsd",
    ] {
        let target = Target::parse(triple).unwrap();
        if target.requires_mold() && !has_mold {
            eprintln!("skipping {triple}: mold is not on PATH");
            continue;
        }
        let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        audit.check_arch(&target).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some("/usr/libexec/ld.so"));
        assert!(audit.needed.iter().any(|n| n == "libc++abi.so"), "{triple}");
        if target.requires_mold() {
            let file = object::File::parse(&*bytes).unwrap();
            assert!(
                file.section_by_name(".note.openbsd.ident").is_some(),
                "{triple}"
            );
        } else if audit.is_64 {
            check_headers::<elf::FileHeader64<Endianness>>(&bytes);
        } else {
            check_headers::<elf::FileHeader32<Endianness>>(&bytes);
        }
    }
}

#[test]
#[ignore = "requires nightly with rust-src, clang and the hurd header part"]
fn hurd_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    use object::ObjectSymbol as _;

    let dir = TempDir::new("hurd");
    for (triple, loader) in [
        ("x86_64-unknown-hurd-gnu", "/lib/ld-x86-64.so.1"),
        ("i686-unknown-hurd-gnu", "/lib/ld.so"),
    ] {
        let out = Command::new(cargo_portable_bin())
            .current_dir(workspace_root().join("tests/fixtures/hurd"))
            .args(["build", "--locked", "--target", triple])
            .env("CARGO_TARGET_DIR", dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let bytes = fs::read(dir.path().join(triple).join("debug/hurd-probe")).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        let target = Target::parse(triple).unwrap();
        assert!(audit.check(&target).unwrap().is_empty());
        assert_eq!(audit.interpreter.as_deref(), Some(loader));
        let position = |lib: &str| audit.needed.iter().position(|n| n == lib).unwrap();
        assert!(
            position("libpthread.so.0.3") < position("libc.so.0.3"),
            "{triple}"
        );
        for lib in ["libmachuser.so.1", "libhurduser.so.0.3", "libgcc_s.so.1"] {
            assert!(audit.needed.iter().any(|n| n == lib), "{triple}: {lib}");
        }
        let file = object::File::parse(&*bytes).unwrap();
        // Even with -lpthread first, i686's compatibility symbol must not
        // preempt the DSO-aware wrapper in libc_nonshared.a.
        let imports = file.imports().unwrap();
        assert!(
            !imports.iter().any(|i| i.name() == b"pthread_atfork"),
            "{triple}"
        );
        assert!(
            imports.iter().any(|i| i.name() == b"__register_atfork"),
            "{triple}"
        );
        assert!(
            file.symbols()
                .any(|s| s.name() == Ok("pthread_atfork") && s.is_definition() && s.is_local()),
            "{triple}"
        );
        let tag = file
            .section_by_name(".note.ABI-tag")
            .unwrap()
            .data()
            .unwrap();
        assert_eq!(
            &tag[16..],
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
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
#[ignore = "requires nightly with rust-src, AArch64 clang and the illumos-arm64 header pack"]
fn illumos_arm64_source_std_elf() {
    let dir = TempDir::new("illumos-arm64");
    let triple = "aarch64-unknown-illumos";
    let out = Command::new(cargo_portable_bin())
        .args(["build", "--audit", "--locked", "--target", triple])
        .arg("--manifest-path")
        .arg(workspace_root().join("tests/fixtures/illumos/Cargo.toml"))
        .arg("--target-dir")
        .arg(dir.path())
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read(dir.path().join(triple).join("debug/illumos")).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    assert_ne!(file.entry(), 0);
    assert!(
        file.imports()
            .unwrap()
            .iter()
            .any(|i| i.name() == b"__register_frame")
    );
    let audit = cargo_portable::audit::Audit::parse(&bytes).unwrap();
    audit
        .check_arch(&cargo_portable::Target::parse(triple).unwrap())
        .unwrap();
    assert_eq!(audit.interpreter.as_deref(), Some("/usr/lib/ld.so.1"));
    assert!(audit.needed.iter().any(|n| n == "libc.so.1"));
    assert!(audit.needed.iter().any(|n| n == "libm.so.0"));
    assert!(!audit.needed.iter().any(|n| n == "libssp.so.0"));
}

#[test]
#[ignore = "requires nightly with rust-src"]
fn netbsd_source_std_elf() {
    use cargo_portable::{Target, audit::Audit};
    let has_mold = Command::new("mold").arg("--version").output().is_ok();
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
        "sparc64-unknown-netbsd",
    ] {
        let target = Target::parse(triple).unwrap();
        if target.requires_mold() && !has_mold {
            eprintln!("skipping {triple}: mold is not on PATH");
            continue;
        }
        let bytes = fs::read(build_hello(triple, dir.path(), &[])).unwrap();
        // MIPS lld expects __start and can silently leave e_entry at zero.
        let file = object::File::parse(&*bytes).unwrap();
        assert_ne!(file.entry(), 0, "{triple}");
        if target.requires_mold() {
            let imports = file.imports().unwrap();
            for hook in ["__register_frame_info", "__deregister_frame_info"] {
                assert!(
                    imports.iter().any(|i| i.name() == hook.as_bytes()),
                    "{triple}: missing {hook}"
                );
            }
        }
        let audit = Audit::parse(&bytes).unwrap();
        audit.check_arch(&target).unwrap();
        assert_eq!(audit.interpreter.as_deref(), Some("/usr/libexec/ld.elf_so"));
        assert!(audit.needed.iter().any(|n| n == "libc.so.12"), "{triple}");
    }
}
