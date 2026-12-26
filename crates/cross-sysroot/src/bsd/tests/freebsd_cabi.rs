use super::*;
use crate::cabi::{Header, Kind as AbiKind};

#[test]
fn checks_only_exposed_assembler_tokens() -> Result<()> {
    let os = Bsd::FreeBsd;
    let db = Header::parse(database(os), "freebsd")?.inflate()?;
    let mut libs = db.snapshot("x86_64-freebsd-none", [14, 0, 0])?;
    let mut local = libs["c"].exports[0].clone();
    local.name = ".Llocal";
    local.version = Some("FBSDprivate_1.0");
    libs.get_mut("c").unwrap().exports.push(local.clone());
    prepare_stubs(os, &mut libs)?;
    assert!(!libs["c"].exports.contains(&local));
    local.version = Some("FBSD_1.0");
    libs.get_mut("c").unwrap().exports.push(local);
    assert!(prepare_stubs(os, &mut libs).is_err());
    Ok(())
}

#[test]
fn release_sets_cover_supported_targets() -> Result<()> {
    let os = Bsd::FreeBsd;
    let header = Header::parse(database(os), "freebsd")?;
    assert_eq!(header.releases, [[13, 0, 0], [14, 0, 0], [15, 0, 0]]);
    let db = header.inflate()?;
    for triple in Target::supported_triples().filter(|t| t.ends_with("-freebsd")) {
        let target = Target::parse(triple)?;
        let key = abilists_target(&target, os);
        let word = if target.is_64_bit() { 8 } else { 4 };
        for major in [13, 14, 15] {
            if major == 13 && target.arch() != "x86_64" {
                assert!(db.snapshot(&key, [major, 0, 0]).is_err());
                continue;
            }
            let snapshot = db.snapshot(&key, [major, 0, 0])?;
            let util = if major < 15 {
                "libutil.so.9"
            } else {
                "libutil.so.10"
            };
            for (name, soname) in [
                ("c", "libc.so.7"),
                ("devstat", "libdevstat.so.7"),
                ("dl", "libdl.so.1"),
                ("execinfo", "libexecinfo.so.1"),
                ("geom", "libgeom.so.5"),
                ("kvm", "libkvm.so.7"),
                ("ld", "ld-elf.so.1"),
                ("m", "libm.so.5"),
                ("memstat", "libmemstat.so.3"),
                ("procstat", "libprocstat.so.1"),
                ("rt", "librt.so.1"),
                ("stdthreads", "libstdthreads.so.0"),
                ("thr", "libthr.so.3"),
                ("util", util),
            ] {
                let lib = &snapshot[name];
                assert_eq!(lib.soname, soname, "{key} {major} {name}");
                assert!(!lib.exports.is_empty(), "{key} {major} {name}");
            }
            assert_eq!(snapshot.contains_key("sys"), major == 15);
            if major == 15 {
                assert_eq!(snapshot["sys"].soname, "libsys.so.7");
                assert!(!snapshot["sys"].exports.is_empty());
            }
            for (name, lib) in &snapshot {
                let private: Vec<_> = lib
                    .exports
                    .iter()
                    .filter(|e| e.version == Some("FBSDprivate_1.0") && freebsd::expose(name, e))
                    .map(|e| e.name)
                    .collect();
                if *name == "c" {
                    assert_eq!(private, ["__sys_fsync", "__sys_writev"]);
                } else {
                    assert!(private.is_empty());
                }
            }
            let find = |lib: &str, name: &str, version: Option<&str>| {
                snapshot[lib]
                    .exports
                    .iter()
                    .find(|e| e.name == name && e.version == version)
                    .unwrap_or_else(|| panic!("{key} {major} {lib}: {name} {version:?}"))
            };
            let base = Some("FBSD_1.0");
            let new = Some("FBSD_1.8");
            assert!(find("ld", "dlopen", base).default);
            if major == 13 {
                assert!(find("c", "rand", Some("FBSD_1.6")).default);
                assert!(
                    snapshot
                        .values()
                        .flat_map(|l| &l.exports)
                        .all(|e| { e.name != "__libc_start1" && e.version != Some("FBSD_1.7") })
                );
            } else {
                assert!(find("c", "__libc_start1", Some("FBSD_1.7")).default);
            }
            for name in ["__sys_writev", "__sys_fsync"] {
                assert!(find("c", name, Some("FBSDprivate_1.0")).default);
            }
            let compat = find("c", "stat", base);
            assert!(compat.weak && !compat.default);
            assert!(find("c", "stat", Some("FBSD_1.5")).default);
            // memcpy is an IFUNC on both PowerPC64 ports.
            assert_eq!(find("c", "memcpy", base).kind, AbiKind::Function);
            assert_eq!(
                find("c", "_ThreadRuneLocale", Some("FBSD_1.3")).kind,
                AbiKind::Tls(word)
            );
            assert_eq!(
                find("devstat", "devstat_errbuf", None).kind,
                AbiKind::Object(2048)
            );
            // The old function remains linkable when a data symbol becomes default.
            let function = find("c", "timezone", base);
            assert_eq!(function.kind, AbiKind::Function);
            assert_eq!(function.default, major < 15);
            if major == 15 {
                let object = find("c", "timezone", new);
                assert!(object.default);
                assert_eq!(object.kind, AbiKind::Object(word));
                assert!(find("util", "openpty", new).default);
                assert!(find("procstat", "procstat_get_kqueue_info", new).default);
            } else {
                assert!(!find("util", "openpty", None).default);
                assert!(
                    snapshot
                        .values()
                        .flat_map(|l| &l.exports)
                        .all(|e| e.version != new)
                );
            }
        }
    }
    Ok(())
}
