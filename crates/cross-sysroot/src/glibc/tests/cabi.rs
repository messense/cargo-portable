use super::*;
use crate::gnu_arch::GNU_ARCHES;

#[test]
fn legacy_glibc_pins_are_native_only() -> Result<()> {
    for spec in [
        "x86_64-unknown-linux-gnu.2.11",
        "x86_64-unknown-linux-gnu.2.14.1",
        "x86_64-unknown-linux-gnuasan.2.16",
        "x86_64-unknown-linux-gnux32.2.16",
        "x86_64-oe-linux-gnu.2.16",
        "aarch64-unknown-linux-gnu.2.16",
    ] {
        assert!(
            check_native_version(&Target::parse(spec)?).is_err(),
            "{spec}"
        );
    }
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    for minor in 12..=16 {
        let target = Target::parse(&format!("x86_64-unknown-linux-gnu.2.{minor}"))?;
        assert!(check_version(&target).is_err());
        let (_, release) = selection(&target, true)?;
        let libs = db.snapshot("x86_64-linux-gnu", release)?;
        let libc = &libs["c"].exports;
        let default_version = |name: &str| {
            libc.iter()
                .find(|e| e.name == name && e.default)
                .and_then(|e| e.version)
        };
        let memcpy = if minor < 14 {
            "GLIBC_2.2.5"
        } else {
            "GLIBC_2.14"
        };
        assert_eq!(default_version("memcpy"), Some(memcpy));
        for (name, since) in [
            ("prlimit", 13),
            ("syncfs", 14),
            ("process_vm_readv", 15),
            ("aligned_alloc", 16),
        ] {
            assert_eq!(
                default_version(name),
                (minor >= since)
                    .then(|| format!("GLIBC_2.{since}"))
                    .as_deref(),
                "{target}: {name}"
            );
        }
        assert!(!libc.iter().any(|e| e.name == "clock_gettime"));
        assert_eq!(default_version("__secure_getenv"), Some("GLIBC_2.2.5"));
        assert!(!libc.iter().any(|e| e.name == "secure_getenv"));
        assert!(stub_asm(&libs["rt"].exports, true).contains("clock_gettime@@GLIBC_2.2.5"));
    }
    Ok(())
}

#[test]
fn linux_release_matrix_matches_rust_abi_floors_and_loader_sonames() -> Result<()> {
    let header = Header::parse(LINUX, "linux-gnu")?;
    let mut floors = BTreeMap::new();
    for arch in GNU_ARCHES.iter().filter(|a| a.abilists.contains("-linux-")) {
        let floor = floors.entry(arch.abilists).or_insert(arch.min_glibc);
        *floor = (*floor).min(arch.min_glibc);
    }
    assert!(header.targets.iter().eq(floors.keys()));
    for (target, floor) in &floors {
        for minor in 12..=44 {
            assert_eq!(
                header.cell(target, [2, minor, 0]).is_ok(),
                *target == "x86_64-linux-gnu" || minor >= u64::from(floor.minor),
                "{target} 2.{minor}"
            );
        }
    }
    let db = header.inflate()?;
    for arch in GNU_ARCHES.iter().filter(|a| a.abilists.contains("-linux-")) {
        if arch.ldso.contains("mipsn8") {
            continue;
        }
        let expected = Path::new(arch.ldso).file_name().unwrap().to_str().unwrap();
        let libs = db.snapshot(arch.abilists, [2, u64::from(arch.min_glibc.minor), 0])?;
        assert_eq!(libs["ld"].soname, expected, "{}", arch.abilists);
        assert_eq!(libs["c"].soname, "libc.so.6");
    }
    Ok(())
}

#[test]
fn linux_preserves_aliases_and_library_moves() -> Result<()> {
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    let snapshot = |minor| db.snapshot("x86_64-linux-gnu", [2, minor, 0]);
    let old = snapshot(17)?;
    let memcpy: Vec<_> = old["c"]
        .exports
        .iter()
        .filter(|e| e.name == "memcpy")
        .map(|e| (e.version.unwrap(), e.default))
        .collect();
    assert_eq!(memcpy, [("GLIBC_2.14", true), ("GLIBC_2.2.5", false)]);
    crate::cabi::assert_shared(&old["c"].exports, "environ", "__environ");
    assert_eq!(
        old["m"]
            .exports
            .iter()
            .find(|e| e.name == "signgam")
            .unwrap()
            .storage,
        None
    );
    crate::cabi::assert_shared(&snapshot(23)?["m"].exports, "signgam", "__signgam");
    let before = snapshot(31)?;
    assert!(
        !before["c"]
            .exports
            .iter()
            .any(|e| e.name == "pthread_sigmask")
    );
    assert!(
        before["pthread"]
            .exports
            .iter()
            .any(|e| e.name == "pthread_sigmask" && e.default)
    );
    let after = snapshot(32)?;
    assert!(
        !after["pthread"]
            .exports
            .iter()
            .any(|e| e.name == "pthread_sigmask")
    );
    let versions: Vec<_> = after["c"]
        .exports
        .iter()
        .filter(|e| e.name == "pthread_sigmask")
        .map(|e| (e.version.unwrap(), e.default))
        .collect();
    assert_eq!(versions, [("GLIBC_2.2.5", false), ("GLIBC_2.32", true)]);
    let merged = snapshot(34)?;
    assert_eq!(
        merged.keys().copied().collect::<Vec<_>>(),
        ["c", "ld", "m", "resolv"]
    );
    assert!(
        merged["c"]
            .exports
            .iter()
            .any(|e| e.name == "pthread_create" && e.default && e.version == Some("GLIBC_2.34"))
    );
    Ok(())
}

#[test]
fn linux_weak_bindings_follow_the_public_definition() -> Result<()> {
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    for (minor, lib, name, weak) in [
        (17, "c", "environ", true),
        (17, "c", "__environ", false),
        (21, "c", "in6addr_any", false),
        (22, "c", "in6addr_any", true),
        (22, "m", "signgam", false),
        (23, "m", "signgam", true),
        (25, "c", "read", true),
        (26, "c", "read", false),
        (26, "c", "write", true),
        (17, "c", "clock_gettime", false),
        (18, "c", "clock_gettime", true),
        (30, "c", "clock_gettime", true),
        (31, "c", "clock_gettime", false),
        (31, "c", "__send", false),
        (31, "pthread", "__send", true),
        (17, "c", "pthread_setcancelstate", true),
        (22, "c", "pthread_setcancelstate", true),
        (22, "pthread", "pthread_setcancelstate", false),
        (23, "c", "pthread_setcancelstate", false),
        (24, "c", "msgget", true),
        (25, "c", "msgget", false),
        (42, "c", "ffsll", true),
        (43, "c", "ffsll", false),
        (28, "m", "exp", true),
        (29, "m", "exp", false),
        (31, "ld", "malloc", true),
        (31, "c", "malloc", false),
        (21, "rt", "mq_setattr", true),
        (22, "rt", "mq_setattr", false),
        (20, "pthread", "pthread_once", false),
        (21, "pthread", "pthread_once", true),
        (33, "dl", "dlvsym", true),
        (34, "c", "dlvsym", false),
        (30, "c", "vswscanf", false),
        (31, "c", "vswscanf", true),
        (43, "c", "vswscanf", false),
        (41, "c", "calloc", true),
        (42, "c", "puts", true),
        (43, "c", "puts", false),
    ] {
        let libs = db.snapshot("x86_64-linux-gnu", [2, minor, 0])?;
        let export = libs[lib]
            .exports
            .iter()
            .find(|e| e.name == name && e.default)
            .unwrap();
        assert_eq!(export.weak, weak, "{lib}: {name} at 2.{minor}");
    }
    for (target, weak) in [("x86_64-linux-gnu", true), ("aarch64-linux-gnu", false)] {
        let libs = db.snapshot(target, [2, 17, 0])?;
        let poll = libs["c"]
            .exports
            .iter()
            .find(|e| e.name == "__poll")
            .unwrap();
        assert_eq!(poll.weak, weak, "{target}: __poll");
    }
    let libs = db.snapshot("s390x-linux-gnu", [2, 41, 0])?;
    for name in ["getcontext", "longjmp", "setjmp"] {
        let versions: Vec<_> = libs["c"]
            .exports
            .iter()
            .filter(|e| e.name == name)
            .collect();
        assert_eq!(versions.len(), 2);
        assert!(versions.iter().all(|e| e.weak == (name != "setjmp")));
    }
    Ok(())
}

#[test]
fn linux_weak_bindings_distinguish_ports_and_compat_versions() -> Result<()> {
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    let x64 = "x86_64-linux-gnu";
    let x86 = "x86-linux-gnu";
    let s390 = "s390x-linux-gnu";
    let ppc = "powerpc64le-linux-gnu";
    let ppc32 = "powerpc-linux-gnueabihf";
    let sparc = "sparc-linux-gnu";
    let n64 = "mips64-linux-gnuabi64";
    for (target, minor, lib, name, version, weak) in [
        (ppc32, 20, "c", "strtoll", "GLIBC_2.0", false),
        (ppc32, 21, "c", "strtoll", "GLIBC_2.0", true),
        (ppc32, 24, "c", "setrlimit64", "GLIBC_2.1", false),
        (ppc32, 25, "c", "setrlimit64", "GLIBC_2.1", true),
        (ppc32, 32, "c", "time", "GLIBC_2.0", false),
        (ppc32, 33, "c", "time", "GLIBC_2.0", true),
        (ppc32, 41, "c", "longjmp", "GLIBC_2.0", true),
        (ppc32, 41, "c", "longjmp", "GLIBC_2.3.4", false),
        (ppc32, 41, "c", "isinfl", "GLIBC_2.0", true),
        (ppc32, 41, "c", "isinfl", "GLIBC_2.4", false),
        (ppc32, 41, "c", "__isinfl", "GLIBC_2.4", true),
        (sparc, 41, "c", "isinfl", "GLIBC_2.4", true),
        (sparc, 41, "c", "__isinfl", "GLIBC_2.4", false),
        (sparc, 21, "c", "getrlimit64", "GLIBC_2.1", false),
        (sparc, 22, "c", "getrlimit64", "GLIBC_2.1", true),
        (sparc, 21, "c", "dprintf", "GLIBC_2.4", false),
        (sparc, 22, "c", "dprintf", "GLIBC_2.4", true),
        (sparc, 43, "c", "dprintf", "GLIBC_2.4", true),
        (sparc, 28, "c", "vasprintf", "GLIBC_2.0", false),
        (sparc, 29, "c", "vasprintf", "GLIBC_2.0", true),
        (sparc, 28, "m", "expl", "GLIBC_2.0", false),
        (sparc, 29, "m", "expl", "GLIBC_2.0", true),
        (sparc, 29, "m", "expl", "GLIBC_2.4", false),
        (sparc, 42, "c", "strtold_l", "GLIBC_2.3", true),
        (sparc, 43, "c", "strtold_l", "GLIBC_2.3", false),
        (n64, 20, "m", "fegetenv", "GLIBC_2.2", false),
        (n64, 21, "m", "fegetenv", "GLIBC_2.2", true),
        (n64, 40, "c", "cacheflush", "GLIBC_2.0", true),
        (n64, 40, "c", "strtof128", "GLIBC_2.27", true),
        (ppc32, 20, "c", "chown", "GLIBC_2.1", false),
        (ppc32, 20, "c", "lchown", "GLIBC_2.0", true),
        (ppc32, 21, "c", "lchown", "GLIBC_2.0", false),
        (ppc32, 41, "c", "makecontext", "GLIBC_2.3.4", false),
        (n64, 26, "c", "globfree64", "GLIBC_2.2", true),
        (n64, 27, "c", "globfree64", "GLIBC_2.2", false),
        (n64, 40, "c", "posix_fadvise64", "GLIBC_2.3.3", false),
        (n64, 43, "c", "fts64_open", "GLIBC_2.23", false),
        (n64, 44, "c", "fts64_open", "GLIBC_2.23", true),
        (n64, 44, "c", "ftw", "GLIBC_2.0", true),
        (
            "mips64el-linux-gnuabi64",
            40,
            "c",
            "ftw64",
            "GLIBC_2.2",
            false,
        ),
        (x86, 17, "c", "msgget", "GLIBC_2.0", false),
        (x86, 41, "c", "res_init", "GLIBC_2.0", true),
        (x64, 42, "c", "pthread_atfork", "GLIBC_2.2.5", false),
        (x64, 43, "c", "pthread_atfork", "GLIBC_2.2.5", true),
        (x64, 44, "c", "pthread_atfork", "GLIBC_2.2.5", true),
        (x64, 17, "pthread", "pthread_once", "GLIBC_2.2.5", false),
        (
            "aarch64-linux-gnu",
            17,
            "pthread",
            "pthread_once",
            "GLIBC_2.17",
            true,
        ),
        ("arm-linux-gnueabi", 41, "c", "mcount", "GLIBC_2.4", true),
        ("arm-linux-gnueabihf", 41, "c", "mcount", "GLIBC_2.4", false),
        (ppc, 41, "m", "acoshl", "GLIBC_2.17", true),
        (ppc, 41, "m", "asinhl", "GLIBC_2.17", false),
        (ppc, 41, "c", "__isinfl", "GLIBC_2.17", true),
        (ppc, 41, "c", "isinfl", "GLIBC_2.17", false),
        (s390, 41, "c", "__isinfl", "GLIBC_2.4", false),
        (s390, 41, "c", "isinfl", "GLIBC_2.4", true),
        (s390, 41, "m", "expl", "GLIBC_2.2", true),
        (s390, 41, "m", "expl", "GLIBC_2.4", false),
        (x64, 42, "c", "__secure_getenv", "GLIBC_2.2.5", true),
        (x64, 43, "c", "__secure_getenv", "GLIBC_2.2.5", false),
        (x86, 31, "resolv", "res_query", "GLIBC_2.0", true),
        (x86, 41, "c", "chown", "GLIBC_2.1", false),
        (x64, 41, "c", "chown", "GLIBC_2.2.5", true),
        (s390, 41, "m", "canonicalizel", "GLIBC_2.25", true),
        (s390, 41, "m", "acoshl", "GLIBC_2.4", false),
        (s390, 41, "c", "__nldbl_snprintf", "GLIBC_2.4", true),
        (s390, 41, "c", "__nldbl_printf", "GLIBC_2.4", false),
    ] {
        let libs = db.snapshot(target, [2, minor, 0])?;
        let export = libs[lib]
            .exports
            .iter()
            .find(|e| e.name == name && e.version == Some(version))
            .unwrap();
        assert_eq!(
            export.weak, weak,
            "{target}: {lib} {name}@{version} at 2.{minor}"
        );
    }
    Ok(())
}

#[test]
fn linux_retains_retired_versions_without_exposing_them_to_new_links() -> Result<()> {
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    for (lib, name, version, retired) in [
        ("c", "cfree", "GLIBC_2.2.5", 26),
        ("pthread", "pthread_self", "GLIBC_2.2.5", 27),
        ("m", "__exp_finite", "GLIBC_2.15", 31),
        ("c", "xdr_int", "GLIBC_2.2.5", 32),
        ("c", "__malloc_hook", "GLIBC_2.2.5", 34),
        ("resolv", "_res_opcodes", "GLIBC_2.2.5", 40),
        ("c", "uimaxabs", "GLIBC_2.42", 43),
    ] {
        for minor in [retired - 1, retired] {
            let libs = db.snapshot("x86_64-linux-gnu", [2, minor, 0])?;
            let exports = &libs[lib].exports;
            assert!(
                exports
                    .iter()
                    .any(|e| e.name == name && e.version == Some(version))
            );
            assert_eq!(
                exports.iter().any(|e| e.name == name && e.default),
                minor < retired,
                "{lib}: {name} at 2.{minor}"
            );
        }
    }
    for (minor, default) in [(42, true), (43, false)] {
        let libs = db.snapshot("loongarch64-linux-gnu", [2, minor, 0])?;
        assert!(
            libs["c"]
                .exports
                .iter()
                .any(|e| e.name == "__pthread_rwlock_unlock"
                    && e.version == Some("GLIBC_2.36")
                    && e.default == default)
        );
    }
    for (target, lib, name, default) in [
        ("x86_64-linux-gnu", "m", "__finite", true),
        ("x86_64-linux-gnu", "c", "getrpcent", true),
        ("x86_64-linux-gnu", "c", "__pthread_mutex_lock", false),
        ("x86_64-linux-gnu", "c", "pthread_mutex_lock", true),
        ("arm-linux-gnueabi", "c", "mcount", true),
        ("arm-linux-gnueabihf", "c", "mcount", false),
        ("powerpc-linux-gnueabihf", "c", "__mcount_internal", true),
        ("powerpc-linux-gnueabihf", "c", "_mcount", false),
        ("powerpc-linux-gnueabihf", "c", "__ashldi3", false),
        ("sparc-linux-gnu", "m", "__sqrtl_finite", true),
        ("sparc64-linux-gnu", "m", "__sqrtl_finite", false),
    ] {
        let libs = db.snapshot(target, [2, 41, 0])?;
        let export = libs[lib].exports.iter().find(|e| e.name == name).unwrap();
        assert_eq!(export.default, default, "{target}: {name}");
    }
    Ok(())
}

#[test]
fn hurd_preserves_htl_and_mig_aliases() -> Result<()> {
    let header = Header::parse(hurd::ABI, "hurd-gnu")?;
    assert_eq!(header.releases, [[2, 41, 0]]);
    let db = header.inflate()?;
    for (target, size, version, ldso) in [
        ("i686-hurd-gnu", 4, "GLIBC_2.12", "ld.so.1"),
        ("x86_64-hurd-gnu", 8, "GLIBC_2.38", "ld-x86-64.so.1"),
    ] {
        let libs = db.snapshot(target, [2, 41, 0])?;
        assert_eq!(libs["c"].soname, "libc.so.0.3");
        assert_eq!(libs["pthread"].soname, "libpthread.so.0.3");
        assert_eq!(libs["ld"].soname, ldso);
        assert_eq!(libs["machuser"].soname, "libmachuser.so.1");
        assert_eq!(libs["hurduser"].soname, "libhurduser.so.0.3");
        assert!(
            libs["pthread"]
                .exports
                .iter()
                .any(|e| e.name == "pthread_create" && e.default && e.version == Some(version))
        );
        let atfork = libs["pthread"]
            .exports
            .iter()
            .find(|e| e.name == "pthread_atfork");
        if target == "i686-hurd-gnu" {
            let compat = atfork.unwrap();
            assert_eq!(compat.version, Some("GLIBC_2.12"));
            assert!(!compat.default);
        } else {
            assert!(atfork.is_none());
        }
        assert!(
            libs["c"]
                .exports
                .iter()
                .any(|e| e.name == "__register_atfork" && e.default)
        );
        assert!(!libs["rt"].exports.is_empty());
        assert!(!libs["hurduser"].exports.is_empty());
        let mach = |name| {
            libs["machuser"]
                .exports
                .iter()
                .find(|e| e.name == name)
                .unwrap()
        };
        let table = mach("_S_exc_server_routines");
        assert_eq!(table.kind, Kind::Object(size));
        assert_eq!(table.version, None);
        assert!(mach("default_pager_info").weak);
        assert!(!mach("__default_pager_info").weak);
    }
    Ok(())
}
