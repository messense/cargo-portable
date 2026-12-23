use super::*;
use crate::cabi;

#[test]
fn release_sets_cover_supported_targets() -> Result<()> {
    let os = Bsd::OpenBsd;
    let header = cabi::Header::parse(database(os), "openbsd")?;
    let db = header.inflate()?;
    for triple in Target::supported_triples().filter(|t| t.ends_with("-openbsd")) {
        let key = abilists_target(&Target::parse(triple)?, os);
        for release in [[7, 8, 0], [7, 9, 0]] {
            let snapshot = db.snapshot(&key, release)?;
            assert_eq!(snapshot.len(), libs(os).len());
            for lib in libs(os) {
                assert!(!snapshot[lib.name].is_empty());
            }
            assert!(snapshot.values().flatten().all(|e| e.version.is_none()));
            assert!(
                snapshot["c"]
                    .iter()
                    .any(|e| e.name == "SHA256Transform" && e.weak)
            );
            assert!(!snapshot["c"].iter().any(|e| e.name == "getexecpath"));
            assert!(snapshot["util"].iter().any(|e| e.name == "imsg_get"));
        }
        let latest = db.snapshot(&key, [8, 0, 0])?;
        for lib in libs(os) {
            assert!(!latest[lib.name].is_empty());
        }
        assert!(
            latest["c"]
                .iter()
                .any(|e| e.name == "getexecpath" && e.weak)
        );
        assert!(!latest["c"].iter().any(|e| e.name == "SHA256Transform"));
        assert!(
            !latest["util"]
                .iter()
                .any(|e| matches!(e.name, "imsg_get" | "imsg_compose_ibuf"))
        );
        assert!(latest["util"].iter().any(|e| e.name == "imsg_add_strbuf"));
    }
    Ok(())
}
