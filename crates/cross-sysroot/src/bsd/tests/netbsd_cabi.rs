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
            for (name, soname) in [
                ("c", "libc.so.12"),
                ("execinfo", "libexecinfo.so.0"),
                ("ld", "ld.elf_so"),
                ("m", "libm.so.0"),
                ("pthread", "libpthread.so.1"),
                ("rt", "librt.so.1"),
                ("util", "libutil.so.7"),
            ] {
                assert_eq!(snapshot[name].soname, soname);
                assert!(!snapshot[name].exports.is_empty());
            }
            let libc = &snapshot["c"].exports;
            let has = |name| {
                libc.iter()
                    .any(|e| e.name == name && e.kind == cabi::Kind::Function)
            };
            // Rust libc uses the two-underscore compatibility entry on both releases.
            assert!(has("__kevent50"));
            assert_eq!(has("___kevent50"), release[0] == 10);
            assert_eq!(has("___kevent100"), release[0] == 11);
            // Co-located weak data aliases share storage with internal symbols.
            assert_eq!(
                libc.iter().find(|e| e.name == "tzname").unwrap().alias,
                Some("_tzname")
            );
            assert_eq!(
                libc.iter().find(|e| e.name == "_C_ctype_").unwrap().alias,
                Some("_C_compat_bsdctype")
            );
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
