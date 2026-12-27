use super::*;

#[test]
fn sanitizer_targets_keep_rust_identity_and_share_the_native_abi() {
    let base = "x86_64-unknown-linux-gnu";
    for suffix in ["asan", "msan", "tsan"] {
        let triple = format!("{base}{suffix}");
        assert!(Target::supported_triples().any(|t| t == triple));
        let target = Target::parse(&triple).unwrap();
        assert_eq!(target.triple, triple);
        assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 34, 0)));
        assert!(crate::glibc::sanitizer_warning(&target).is_none());
        assert_eq!(target.clang_triple(), base);
        let pinned = Target::parse(&format!("{triple}.2.17")).unwrap();
        assert_eq!(pinned.spec(), format!("{triple}.2.17"));
        assert!(crate::glibc::sanitizer_warning(&pinned).is_some());
    }
    assert!(Target::parse("x86_64-unknown-linux-gnuubsan").is_err());
}

#[test]
fn pointer_width_matches_the_glibc_table() {
    for arch in GNU_ARCHES {
        for triple in arch.rust {
            let target = Target::parse(triple).unwrap();
            assert_eq!(target.is_64_bit(), arch.ptr64, "{triple}");
        }
    }
}

#[test]
fn vendor_targets_keep_rust_identity_and_select_the_native_abi() {
    for &(triple, abi) in crate::gnu_arch::VENDOR_TARGETS {
        let target = Target::parse(triple).unwrap();
        let base = Target::parse(abi).unwrap();
        assert!(Target::supported_triples().any(|t| t == triple));
        assert_eq!(target.triple, triple);
        assert_eq!(target.clang_triple(), base.clang_triple());
        assert_eq!(target.requires_mold(), base.requires_mold());
        assert_eq!(
            crate::glibc::ldso(&target).unwrap(),
            crate::glibc::ldso(&base).unwrap()
        );
        crate::glibc::check_version(&target).unwrap();
        if triple.contains("-vega-") {
            assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 35, 0)));
            let old = Target::parse(&format!("{triple}.2.34")).unwrap();
            assert!(crate::glibc::check_version(&old).is_err());
        } else {
            assert_eq!(target.glibc(), base.glibc());
        }
    }
    assert!(Target::parse("powerpc64-vega-linux-gnu").is_err());
}

#[test]
fn powerpc64_elfv2_uses_the_v2_loader_without_mold() {
    let target = Target::parse("powerpc64-unknown-linux-gnuelfv2").unwrap();
    assert_eq!(target.clang_triple(), "powerpc64-unknown-linux-gnu");
    assert_eq!(crate::glibc::ldso(&target).unwrap(), "/lib64/ld64.so.2");
    assert!(!target.requires_mold());
    crate::glibc::check_version(&target).unwrap();
}

#[test]
fn dotted_architectures_are_not_version_suffixes() {
    for spec in [
        "thumbv8m.base-none-eabi",
        "thumbv8m.main-none-eabi",
        "thumbv8m.main-none-eabihf",
        "thumbv8m.main-nuttx-eabi",
    ] {
        let err = Target::parse(spec).unwrap_err().to_string();
        assert!(
            err.starts_with(&format!("unsupported target `{spec}`")),
            "{err}"
        );
    }
}

#[test]
fn android_requires_an_api_and_preserves_it_in_wrappers() {
    for triple in crate::android::TRIPLES {
        for suffix in ["", ".", ".20", ".21.0", ".+21", ".Q"] {
            assert!(Target::parse(&format!("{triple}{suffix}")).is_err());
        }
        let api = if triple == "riscv64-linux-android" {
            35
        } else {
            29
        };
        let t = Target::parse(&format!("{triple}.{api}")).unwrap();
        assert_eq!(t.triple, triple);
        assert_eq!(t.libc, Libc::Android(api));
        assert_eq!(Target::parse(&t.spec()).unwrap(), t);
    }
    assert!(Target::parse("riscv64-linux-android.34").is_err());
    // Like the NDK, every 32-bit ARM target uses its armeabi-v7a toolchain.
    for triple in [
        "arm-linux-androideabi",
        "armv7-linux-androideabi",
        "thumbv7neon-linux-androideabi",
    ] {
        let t = Target::parse(&format!("{triple}.24")).unwrap();
        assert_eq!(t.clang_triple(), "armv7a-linux-androideabi24");
    }
}

#[test]
fn macos_deployment_suffix() {
    let t = Target::parse("aarch64-apple-darwin.13.0.1").unwrap();
    assert_eq!(t.triple, "aarch64-apple-darwin");
    assert_eq!(t.clang_triple(), "arm64-apple-macosx13.0.1");
    assert_eq!(Target::parse(&t.spec()).unwrap(), t);
    assert!(Target::parse("x86_64-apple-darwin.10.12").is_ok());
    for bad in ["", "13", "13.", "13.a", "13.256", "13.1.2.3", "10.15"] {
        assert!(Target::parse(&format!("aarch64-apple-darwin.{bad}")).is_err());
    }
}

#[test]
fn parses_specs() {
    let t = Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap();
    assert_eq!(t.triple, "aarch64-unknown-linux-gnu");
    assert_eq!(t.glibc(), Some(GlibcVersion::new(2, 17, 0)));
    let t = Target::parse("x86_64-unknown-linux-gnu.2.2.5").unwrap();
    assert_eq!(t.glibc(), Some(GlibcVersion::new(2, 2, 5)));
    assert_eq!(t.spec(), "x86_64-unknown-linux-gnu.2.2.5");
    let t = Target::parse("armv7-unknown-linux-gnueabihf").unwrap();
    assert_eq!(t.glibc(), Some(GlibcVersion::new(2, 17, 0)));
    assert_eq!(
        Target::parse("aarch64-apple-darwin").unwrap().libc,
        Libc::Darwin
    );
    assert!(Target::parse("aarch64-apple-darwin.2.17").is_err());
    assert!(Target::parse("x86_64-unknown-linux-gnu.2").is_err());
    let msvc = Target::parse("aarch64-pc-windows-msvc").unwrap();
    assert_eq!(msvc.libc, Libc::Msvc);
    assert_eq!(msvc.clang_triple(), "aarch64-pc-windows-msvc");
    assert!(Target::parse("x86_64-pc-windows-msvc.10").is_err());
    let err = Target::parse("aarch64-pc-windows-gnu")
        .unwrap_err()
        .to_string();
    assert!(err.contains("aarch64-pc-windows-gnullvm"));
    assert!(err.contains("aarch64-pc-windows-msvc"));
    let t = Target::parse("x86_64-unknown-freebsd").unwrap();
    assert_eq!(t.bsd_version(), Some((14, 0)));
    assert_eq!(t.clang_triple(), "x86_64-unknown-freebsd14.0");
    let t = Target::parse("x86_64-unknown-dragonfly").unwrap();
    assert_eq!(t.bsd(), Some(Bsd::DragonFly));
    assert_eq!(t.spec(), "x86_64-unknown-dragonfly.6.4");
    assert_eq!(t.clang_triple(), "x86_64-unknown-dragonfly6.4");
    assert_eq!(t.pack_part(), "dragonfly");
    assert!(Target::parse("aarch64-unknown-dragonfly").is_err());
    assert!(Target::parse("x86_64-unknown-dragonfly.6.2").is_err());
    assert!(
        Target::parse("x86_64-unknown-dragonfly.6.4.2")
            .unwrap_err()
            .to_string()
            .contains("use `x86_64-unknown-dragonfly.6.4`")
    );
    let t = Target::parse("x86_64-unknown-netbsd.11").unwrap();
    assert_eq!(
        (t.bsd(), t.spec().as_str()),
        (Some(Bsd::NetBsd), "x86_64-unknown-netbsd.11")
    );

    let illumos = Target::parse("x86_64-unknown-illumos").unwrap();
    assert_eq!(illumos.libc, Libc::Solarish(Solarish::Illumos));
    assert_eq!(illumos.clang_triple(), "x86_64-pc-solaris2.11");
    assert_eq!(illumos.pack_part(), "illumos");
    assert!(illumos.is_elf());
    let arm = Target::parse("aarch64-unknown-illumos").unwrap();
    assert_eq!(arm.libc, illumos.libc);
    assert_eq!(arm.clang_triple(), "aarch64-unknown-solaris2.11");
    assert_eq!(arm.pack_part(), "illumos-arm64");
    assert!(!arm.requires_mold());
    let solaris = Target::parse("x86_64-pc-solaris").unwrap();
    assert_eq!(solaris.libc, Libc::Solarish(Solarish::Solaris));
    assert_eq!(solaris.clang_triple(), "x86_64-pc-solaris2.11");
    assert!(Target::parse("x86_64-pc-solaris.11").is_err());
    let sparc = Target::parse("sparcv9-sun-solaris").unwrap();
    assert_eq!(sparc.libc, solaris.libc);
    assert_eq!(sparc.arch_family(), "sparc64");
    assert_eq!(sparc.clang_triple(), "sparcv9-sun-solaris2.11");
    assert_eq!(sparc.pack_part(), "illumos");

    let wasip1 = Target::parse("wasm32-wasip1").unwrap();
    assert_eq!(wasip1.libc, Libc::Wasi);
    assert!(!wasip1.is_wasi_threads());
    assert_eq!(wasip1.clang_triple(), "wasm32-wasip1");
    assert_eq!(wasip1.pack_part(), "wasi");
    assert!(!wasip1.is_elf());

    let wasip2 = Target::parse("wasm32-wasip2").unwrap();
    assert_eq!(wasip2.libc, Libc::Wasi);
    assert!(!wasip2.is_wasi_threads());
    assert_eq!(wasip2.clang_triple(), "wasm32-wasip2");

    let threads = Target::parse("wasm32-wasip1-threads").unwrap();
    assert_eq!(threads.libc, Libc::Wasi);
    assert!(threads.is_wasi_threads());
    assert_eq!(threads.triple, "wasm32-wasip1-threads");
    assert_eq!(threads.spec(), "wasm32-wasip1-threads");
    assert_eq!(threads.clang_triple(), "wasm32-wasip1-threads");
    assert_eq!(threads.pack_part(), "wasi");
    assert!(!threads.is_elf());
    assert!(Target::parse("wasm32-wasip1-threads.1").is_err());
}

#[test]
fn sparc_targets_and_linker_requirements() {
    for triple in [
        "sparc-unknown-linux-gnu",
        "sparc64-unknown-linux-gnu",
        "sparc64-unknown-netbsd",
        "sparc64-unknown-openbsd",
        "sparcv9-sun-solaris",
    ] {
        assert!(Target::supported_triples().any(|t| t == triple), "{triple}");
    }
    let sparc32 = Target::parse("sparc-unknown-linux-gnu").unwrap();
    assert_eq!(sparc32.glibc(), Some(GlibcVersion::new(2, 17, 0)));
    assert!(!sparc32.requires_mold());
    assert_eq!(sparc32.bfd_emulation(), Some("elf32_sparc"));
    assert_eq!(sparc32.clang_triple(), "sparc-unknown-linux-gnu");

    for triple in [
        "sparc64-unknown-linux-gnu",
        "sparc64-unknown-netbsd",
        "sparc64-unknown-openbsd",
        "sparcv9-sun-solaris",
    ] {
        let t = Target::parse(triple).unwrap();
        assert!(t.requires_mold(), "{triple}");
        assert_eq!(t.bfd_emulation(), None, "{triple}");
    }
    assert_eq!(
        Target::parse("sparc64-unknown-netbsd")
            .unwrap()
            .clang_triple(),
        "sparc64-unknown-netbsd10.1"
    );
    assert_eq!(
        Target::parse("sparc64-unknown-openbsd")
            .unwrap()
            .clang_triple(),
        "sparc64-unknown-openbsd8.0"
    );
}
