use super::*;

#[test]
fn symbol_lists_and_sonames() -> Result<()> {
    let db = Header::parse(ABI, "illumos")?.inflate()?;
    let amd64 = db.snapshot("amd64", [0, 0, 0])?;
    assert_eq!(amd64["c"].soname, "libc.so.1");
    assert_eq!(amd64["m"].soname, "libm.so.2");
    assert_eq!(amd64["posix4"].soname, "libposix4.so.1");
    assert_eq!(amd64["ssp"].soname, "libssp.so.0");
    fn find<'a>(
        libs: &'a std::collections::BTreeMap<&str, cabi::Library<'a>>,
        lib: &str,
        name: &str,
    ) -> Option<&'a Export<'a>> {
        libs.get(lib)
            .and_then(|l| l.exports.iter().find(|e| e.name == name))
    }
    assert_eq!(
        find(&amd64, "c", "pthread_create").unwrap().kind,
        Kind::Function
    );
    assert_eq!(find(&amd64, "c", "_iob").unwrap().kind, Kind::Object(2560));
    cabi::assert_shared(&amd64["c"].exports, "environ", "_environ");
    assert_eq!(
        find(&amd64, "socket", "accept4").unwrap().kind,
        Kind::Function
    );
    // SUNWprivate, but <assert.h> calls it.
    assert_eq!(
        find(&amd64, "c", "__assert_c99").unwrap().kind,
        Kind::Function
    );
    assert_eq!(
        find(&amd64, "c", "__flt_rounds").unwrap().kind,
        Kind::Object(4)
    );
    assert!(find(&amd64, "c", "_Qp_mul").is_none());

    let sparc = db.snapshot("sparcv9", [0, 0, 0])?;
    assert_eq!(sparc["m"].soname, "libm.so.2");
    assert_eq!(
        find(&sparc, "c", "_sys_fpelist").unwrap().kind,
        Kind::Object(64)
    );
    assert_eq!(
        find(&sparc, "c", "__flt_rounds").unwrap().kind,
        Kind::Function
    );
    assert_eq!(find(&sparc, "c", "_Qp_mul").unwrap().kind, Kind::Function);
    cabi::assert_shared(&sparc["c"].exports, "environ", "_environ");
    assert!(find(&sparc, "c", "__fpstart").is_none());

    let arm64 = db.snapshot("aarch64", [0, 0, 0])?;
    assert_eq!(arm64["m"].soname, "libm.so.0");
    assert!(!arm64.contains_key("posix4"));
    assert!(!arm64.contains_key("ssp"));
    assert_eq!(find(&arm64, "c", "__fpstart").unwrap().kind, Kind::Function);
    assert_eq!(
        find(&arm64, "c", "__flt_rounds").unwrap().kind,
        Kind::Function
    );
    assert_eq!(
        find(&arm64, "c", "_sys_fpelist").unwrap().kind,
        Kind::Object(64)
    );
    assert!(find(&arm64, "c", "_Qp_mul").is_none());
    assert_eq!(find(&arm64, "m", "signgam").unwrap().kind, Kind::Object(4));
    assert_eq!(find(&arm64, "m", "fmal").unwrap().kind, Kind::Function);
    assert!(find(&arm64, "m", "_isnand").is_none());
    Ok(())
}

#[test]
fn libc_stub_leaves_crt_objects_to_the_executable() -> Result<()> {
    let zero = cabi::stub_asm(
        &[Export {
            name: "empty",
            version: None,
            kind: Kind::Object(0),
            weak: false,
            default: false,
            protected: false,
            storage: None,
        }],
        true,
        &[],
    );
    assert!(zero.contains(".size empty, 0\nempty: .fill 1, 1, 0"));
    let db = Header::parse(ABI, "illumos")?.inflate()?;
    let libc = db.snapshot("amd64", [0, 0, 0])?.remove("c").unwrap();
    let asm = libc_stub(libc.exports.clone(), false);
    assert!(asm.contains(".globl __xpg4\n.quad __xpg4\n"));
    assert!(!asm.contains("__xpg4:"));
    assert!(!asm.contains("__sysconf_xpg7"));
    assert!(libc_stub(libc.exports, true).contains("__sysconf_xpg7:"));
    Ok(())
}
