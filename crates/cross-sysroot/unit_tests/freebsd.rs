use super::*;
use crate::cabi::{Header, Kind as AbiKind};

#[test]
fn release_sets_cover_supported_targets() -> Result<()> {
    let os = Bsd::FreeBsd;
    let header = Header::parse(database(os), "freebsd")?;
    assert_eq!(header.releases, [[14, 0, 0], [15, 0, 0]]);
    let db = header.inflate()?;
    for triple in Target::supported_triples().filter(|t| t.ends_with("-freebsd")) {
        let target = Target::parse(triple)?;
        let key = abilists_target(&target, os);
        let word = if target.is_64_bit() { 8 } else { 4 };
        for major in [14, 15] {
            let snapshot = db.snapshot(&key, [major, 0, 0])?;
            for lib in libs(os) {
                assert_eq!(
                    snapshot.get(lib.name).is_some_and(|s| !s.is_empty()),
                    lib.name != "sys" || major == 15,
                    "{key} {major} {}",
                    lib.name
                );
            }
            assert_eq!(snapshot.contains_key("sys"), major == 15);
            for (lib, exports) in &snapshot {
                let private: Vec<_> = exports
                    .iter()
                    .filter(|e| e.version == Some("FBSDprivate_1.0") && freebsd::expose(lib, e))
                    .map(|e| e.name)
                    .collect();
                if *lib == "c" {
                    assert_eq!(private, ["__sys_fsync", "__sys_writev"]);
                } else {
                    assert!(private.is_empty());
                }
            }
            let find = |lib: &str, name: &str, version: Option<&str>| {
                snapshot[lib]
                    .iter()
                    .find(|e| e.name == name && e.version == version)
                    .unwrap_or_else(|| panic!("{key} {major} {lib}: {name} {version:?}"))
            };
            let base = Some("FBSD_1.0");
            let new = Some("FBSD_1.8");
            assert!(find("ld", "dlopen", base).default);
            assert!(find("c", "__libc_start1", Some("FBSD_1.7")).default);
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
            assert_eq!(function.default, major == 14);
            if major == 15 {
                let object = find("c", "timezone", new);
                assert!(object.default);
                assert_eq!(object.kind, AbiKind::Object(word));
                assert!(find("util", "openpty", new).default);
                assert!(find("procstat", "procstat_get_kqueue_info", new).default);
            } else {
                assert!(!find("util", "openpty", None).default);
                assert!(snapshot.values().flatten().all(|e| e.version != new));
            }
        }
    }
    Ok(())
}
