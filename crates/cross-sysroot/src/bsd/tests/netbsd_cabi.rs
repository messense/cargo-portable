use super::*;
use crate::cabi;

#[test]
fn netbsd_release_sets_cover_supported_targets() -> Result<()> {
    let header = cabi::Header::parse(database(Bsd::NetBsd), "netbsd")?;
    let db = header.inflate()?;
    for triple in Target::supported_triples().filter(|t| t.contains("-netbsd")) {
        let target = Target::parse(triple)?;
        let key = abilists_target(&target, Bsd::NetBsd);
        for release in [[10, 1, 0], [11, 0, 0], [11, 1, 0]] {
            let snapshot = db.snapshot(&key, release);
            if target.arch() == "riscv64gc" && release[0] == 10 {
                assert!(snapshot.is_err());
                continue;
            }
            let snapshot = snapshot?;
            for lib in libs(Bsd::NetBsd) {
                assert!(!snapshot[lib.name].is_empty());
            }
            let libc = &snapshot["c"];
            let has = |name| {
                libc.iter()
                    .any(|e| e.name == name && e.kind == cabi::Kind::Function)
            };
            // Rust libc uses the two-underscore compatibility entry on both releases.
            assert!(has("__kevent50"));
            assert_eq!(has("___kevent50"), release[0] == 10);
            assert_eq!(has("___kevent100"), release[0] == 11);
            match target.arch() {
                "armv6" => assert!(has("__cpu_simple_lock")),
                "armv7" => assert!(!has("__cpu_simple_lock")),
                "aarch64" | "aarch64_be" => assert!(has("__mcount")),
                "sparc64" => assert!(has("_mcount")),
                "mipsel" => {
                    assert!(has("__adddf3") && has("htonl"));
                    assert!(!has("__atomic_add_fetch_4"));
                }
                _ => {}
            }
        }
    }
    Ok(())
}
