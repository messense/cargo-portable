mod cabi;

use super::*;

fn libc_asm(arch: &str, v: GlibcVersion) -> String {
    let db = Header::parse(LINUX, "linux-gnu")
        .unwrap()
        .inflate()
        .unwrap();
    let libs = db
        .snapshot(arch, [v.major, v.minor, v.patch].map(u64::from))
        .unwrap();
    stub_asm(&libs["c"].exports, true)
}

#[test]
fn merged_pthread_aliases_do_not_override_libc_defaults() {
    let asm = libc_asm("x86-linux-gnu", GlibcVersion::new(2, 34, 0));
    assert!(asm.contains("open64@@GLIBC_2.1,"));
    assert!(asm.contains("open64@GLIBC_2.2,"));
    assert!(asm.contains("pthread_atfork@GLIBC_2.0,"));
    assert!(!asm.contains("pthread_atfork@@"));
}

#[test]
fn s390x_reverted_jump_buffer_versions_after_2_19() {
    let db = Header::parse(LINUX, "linux-gnu")
        .unwrap()
        .inflate()
        .unwrap();
    for minor in [19, 20, 21, 22, 33, 41] {
        let libs = db.snapshot("s390x-linux-gnu", [2, minor, 0]).unwrap();
        let libc = stub_asm(&libs["c"].exports, true);
        for name in [
            "setjmp",
            "_setjmp",
            "__sigsetjmp",
            "longjmp",
            "_longjmp",
            "siglongjmp",
            "getcontext",
            "__longjmp_chk",
        ] {
            let base = if name == "__longjmp_chk" { 11 } else { 2 };
            let (default, compat) = if minor == 19 { (19, base) } else { (base, 19) };
            assert!(libc.contains(&format!(", {name}@@GLIBC_2.{default},")));
            assert!(libc.contains(&format!(", {name}@GLIBC_2.{compat},")));
        }
        if minor < 34 {
            let pthread = stub_asm(&libs["pthread"].exports, true);
            for name in ["longjmp", "siglongjmp"] {
                assert_eq!(
                    pthread.contains(&format!(", {name}@@GLIBC_2.19,")),
                    minor == 19
                );
                assert_eq!(
                    pthread.contains(&format!(", {name}@@GLIBC_2.2,")),
                    matches!(minor, 20 | 21)
                );
            }
        }
    }
}

#[test]
fn only_legacy_stdio_needs_an_export_from_the_executable() {
    let version = GlibcVersion::new(2, 17, 0);
    assert!(libc_asm("x86-linux-gnu", version).contains(".globl _IO_stdin_used"));
    assert!(!libc_asm("x86_64-linux-gnu", version).contains(".globl _IO_stdin_used"));
}

#[test]
fn hurd_uses_its_own_thread_abi_and_headers() {
    for (triple, version) in [
        ("x86_64-unknown-hurd-gnu", "2.38"),
        ("i686-unknown-hurd-gnu", "2.12"),
    ] {
        let target = Target::parse(triple).unwrap();
        assert_eq!(target.pack_part(), "hurd");
        assert_eq!(target.clang_triple(), triple);
        assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 41, 0)));
        let (header, release) = selection(&target, false).unwrap();
        let db = header.inflate().unwrap();
        let libs = db
            .snapshot(target.gnu_arch().unwrap().abilists, release)
            .unwrap();
        assert!(
            stub_asm(&libs["pthread"].exports, target.is_64_bit())
                .contains(&format!("pthread_create@@GLIBC_{version},"))
        );
        for pin in ["2.40", "2.42"] {
            assert!(check_version(&Target::parse(&format!("{triple}.{pin}")).unwrap()).is_err());
        }
    }
    assert!(Target::parse("aarch64-unknown-hurd-gnu").is_err());
}

#[test]
fn riscv64_glibc_floors() {
    for (triple, floor, older) in [
        ("riscv64gc-unknown-linux-gnu", "2.29", "2.28"),
        ("riscv64a23-unknown-linux-gnu", "2.39", "2.38"),
    ] {
        let target = Target::parse(&format!("{triple}.{floor}")).unwrap();
        check_version(&target).unwrap();
        let old = Target::parse(&format!("{triple}.{older}")).unwrap();
        let err = check_version(&old).unwrap_err();
        assert!(err.to_string().contains(&format!("older than {floor}")));
    }
}

#[test]
fn powerpc_uses_hard_float_snapshots_through_2_44() {
    let target = Target::parse("powerpc-unknown-linux-gnu").unwrap();
    assert_eq!(target.glibc(), Some(GlibcVersion::new(2, 17, 0)));
    check_version(&target).unwrap();
    check_version(&Target::parse("powerpc-unknown-linux-gnu.2.44").unwrap()).unwrap();
    check_version(&Target::parse("powerpc64-unknown-linux-gnu.2.44").unwrap()).unwrap();
    let arch = target.gnu_arch().unwrap().abilists;
    let asm = libc_asm(arch, target.glibc().unwrap());
    assert!(asm.contains("__libc_start_main@@GLIBC_2.0"));
    assert!(asm.contains("clock_gettime@@GLIBC_2.17"));
    let asm = libc_asm(arch, GlibcVersion::new(2, 44, 0));
    for soft_float in ["__floatundidf", "__sim_round_mode", "__atomic_feholdexcept"] {
        assert!(
            !asm.contains(soft_float),
            "unexpected libc export {soft_float}"
        );
    }
}

#[test]
fn picks_newest_version_up_to_the_target_as_default() {
    // memcpy got a new version in 2.14; the 2.2.5 one stays as a compat symbol.
    let new = libc_asm("x86_64-linux-gnu", GlibcVersion::new(2, 17, 0));
    assert!(new.contains("memcpy@@GLIBC_2.14"));
    assert!(new.contains("memcpy@GLIBC_2.2.5,"));
    // Functions added after the target version are absent.
    assert!(!new.contains("getrandom"));
    assert!(
        libc_asm("x86_64-linux-gnu", GlibcVersion::new(2, 25, 0)).contains("getrandom@@GLIBC_2.25")
    );
    // aarch64 starts at 2.17.
    assert!(
        libc_asm("aarch64-linux-gnu", GlibcVersion::new(2, 17, 0)).contains("memcpy@@GLIBC_2.17")
    );
    // 32-bit SPARC Linux is present in abilists from 2.17 through 2.44.
    check_version(&Target::parse("sparc-unknown-linux-gnu.2.17").unwrap()).unwrap();
    check_version(&Target::parse("sparc-unknown-linux-gnu.2.44").unwrap()).unwrap();
    assert!(
        libc_asm("sparc-linux-gnu", GlibcVersion::new(2, 17, 0))
            .contains("__libc_start_main@@GLIBC_2.0")
    );
}
