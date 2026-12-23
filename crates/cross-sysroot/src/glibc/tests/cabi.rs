use super::*;
use crate::gnu_arch::GNU_ARCHES;

#[test]
fn linux_release_matrix_matches_rust_abi_floors() -> Result<()> {
    let header = Header::parse(LINUX, "linux-gnu")?;
    let mut floors = BTreeMap::new();
    for arch in GNU_ARCHES.iter().filter(|a| a.abilists.contains("-linux-")) {
        let floor = floors.entry(arch.abilists).or_insert(arch.min_glibc);
        *floor = (*floor).min(arch.min_glibc);
    }
    assert!(header.targets.iter().eq(floors.keys()));
    for (target, floor) in floors {
        for minor in 17..=44 {
            assert_eq!(
                header.cell(target, [2, minor, 0]).is_ok(),
                minor >= u64::from(floor.minor),
                "{target} 2.{minor}"
            );
        }
    }
    Ok(())
}

#[test]
fn linux_preserves_aliases_and_library_moves() -> Result<()> {
    let db = Header::parse(LINUX, "linux-gnu")?.inflate()?;
    let snapshot = |minor| db.snapshot("x86_64-linux-gnu", [2, minor, 0]);
    let old = snapshot(17)?;
    let memcpy: Vec<_> = old["c"]
        .iter()
        .filter(|e| e.name == "memcpy")
        .map(|e| (e.version.unwrap(), e.default))
        .collect();
    assert_eq!(memcpy, [("GLIBC_2.14", true), ("GLIBC_2.2.5", false)]);
    let before = snapshot(31)?;
    assert!(!before["c"].iter().any(|e| e.name == "pthread_sigmask"));
    assert!(
        before["pthread"]
            .iter()
            .any(|e| e.name == "pthread_sigmask" && e.default)
    );
    let after = snapshot(32)?;
    assert!(!after["pthread"].iter().any(|e| e.name == "pthread_sigmask"));
    let versions: Vec<_> = after["c"]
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
            .iter()
            .any(|e| e.name == "pthread_create" && e.default && e.version == Some("GLIBC_2.34"))
    );
    Ok(())
}

#[test]
fn hurd_preserves_htl_and_mig_aliases() -> Result<()> {
    let header = Header::parse(hurd::ABI, "hurd-gnu")?;
    assert_eq!(header.releases, [[2, 41, 0]]);
    let db = header.inflate()?;
    for (target, size, version) in [
        ("i686-hurd-gnu", 4, "GLIBC_2.12"),
        ("x86_64-hurd-gnu", 8, "GLIBC_2.38"),
    ] {
        let libs = db.snapshot(target, [2, 41, 0])?;
        assert!(
            libs["pthread"]
                .iter()
                .any(|e| e.name == "pthread_create" && e.default && e.version == Some(version))
        );
        let atfork = libs["pthread"].iter().find(|e| e.name == "pthread_atfork");
        if target == "i686-hurd-gnu" {
            let compat = atfork.unwrap();
            assert_eq!(compat.version, Some("GLIBC_2.12"));
            assert!(!compat.default);
        } else {
            assert!(atfork.is_none());
        }
        assert!(
            libs["c"]
                .iter()
                .any(|e| e.name == "__register_atfork" && e.default)
        );
        assert!(!libs["rt"].is_empty());
        assert!(!libs["hurduser"].is_empty());
        let mach = |name| libs["machuser"].iter().find(|e| e.name == name).unwrap();
        let table = mach("_S_exc_server_routines");
        assert_eq!(table.kind, Kind::Object(size));
        assert_eq!(table.version, None);
        assert!(mach("default_pager_info").weak);
        assert!(!mach("__default_pager_info").weak);
    }
    Ok(())
}
