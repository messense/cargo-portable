use super::*;
use crate::cabi::Kind;

#[test]
fn haiku_snapshots_cover_both_x86_architectures() -> Result<()> {
    let db = Header::parse(ABI, "haiku")?.inflate()?;
    for arch in ["i686", "x86_64"] {
        let libs = db.snapshot(arch, [0, 0, 0])?;
        for (name, soname) in [
            ("bsd", "libbsd.so"),
            ("gnu", "libgnu.so"),
            ("network", "libnetwork.so"),
            ("root", "libroot.so"),
        ] {
            assert_eq!(libs[name].soname, soname);
            assert!(!libs[name].exports.is_empty());
        }
        assert_eq!(
            libs["root"]
                .exports
                .iter()
                .any(|e| e.name == "___tls_get_addr"),
            arch == "i686"
        );
        assert!(libs["root"].exports.iter().any(|e| {
            e.name == "pthread_sigmask" && e.version == Some("LIBROOT_1_ALPHA4") && e.default
        }));
        assert!(
            libs["bsd"]
                .exports
                .iter()
                .any(|e| { e.name == "wait4" && e.version == Some("LIBBSD_1_BETA3") && e.default })
        );
        assert!(
            libs["network"]
                .exports
                .iter()
                .any(|e| e.name == "in6addr_any" && e.kind == Kind::Object(16))
        );
    }
    Ok(())
}
