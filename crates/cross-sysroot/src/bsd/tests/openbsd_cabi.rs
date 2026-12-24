use super::*;
use crate::cabi;

#[test]
fn release_sets_cover_supported_targets() -> Result<()> {
    let os = Bsd::OpenBsd;
    let header = cabi::Header::parse(database(os), "openbsd")?;
    let db = header.inflate()?;
    let expected_libs = [
        ("c", "libc.so"),
        ("execinfo", "libexecinfo.so"),
        ("ld", "ld.so"),
        ("m", "libm.so"),
        ("pthread", "libpthread.so"),
        ("util", "libutil.so"),
    ];
    for triple in Target::supported_triples().filter(|t| t.ends_with("-openbsd")) {
        let key = abilists_target(&Target::parse(triple)?, os);
        for release in [[7, 8, 0], [7, 9, 0]] {
            let snapshot = db.snapshot(&key, release)?;
            assert_eq!(snapshot.len(), expected_libs.len());
            for (name, soname) in expected_libs {
                assert_eq!(snapshot[name].soname, soname);
                assert!(!snapshot[name].exports.is_empty());
            }
            assert!(
                snapshot
                    .values()
                    .flat_map(|l| &l.exports)
                    .all(|e| e.version.is_none())
            );
            assert!(
                snapshot["c"]
                    .exports
                    .iter()
                    .any(|e| e.name == "SHA256Transform" && e.weak)
            );
            assert!(
                !snapshot["c"]
                    .exports
                    .iter()
                    .any(|e| e.name == "getexecpath")
            );
            assert!(
                snapshot["util"]
                    .exports
                    .iter()
                    .any(|e| e.name == "imsg_get")
            );
        }
        let latest = db.snapshot(&key, [8, 0, 0])?;
        for (name, soname) in expected_libs {
            assert_eq!(latest[name].soname, soname);
            assert!(!latest[name].exports.is_empty());
        }
        assert!(
            latest["c"]
                .exports
                .iter()
                .any(|e| e.name == "getexecpath" && e.weak)
        );
        assert!(
            latest["c"]
                .exports
                .iter()
                .any(|e| e.name == "memcpy" && e.protected)
        );
        assert_eq!(
            latest["c"]
                .exports
                .iter()
                .find(|e| e.name == "sys_errlist")
                .unwrap()
                .alias,
            Some("_sys_errlist")
        );
        assert!(
            !latest["c"]
                .exports
                .iter()
                .any(|e| e.name == "SHA256Transform")
        );
        assert!(
            !latest["util"]
                .exports
                .iter()
                .any(|e| matches!(e.name, "imsg_get" | "imsg_compose_ibuf"))
        );
        assert!(
            latest["util"]
                .exports
                .iter()
                .any(|e| e.name == "imsg_add_strbuf")
        );
    }
    Ok(())
}
