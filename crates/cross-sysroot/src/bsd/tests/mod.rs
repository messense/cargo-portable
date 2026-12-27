mod freebsd_cabi;
mod netbsd_cabi;
mod openbsd_cabi;

use super::*;

#[test]
fn selects_latest_supported_snapshot_not_newer_than_target() -> Result<()> {
    for (spec, expected) in [
        ("x86_64-unknown-freebsd.14.3", [14, 0, 0]),
        ("x86_64-unknown-freebsd.16", [15, 0, 0]),
        ("x86_64-unknown-netbsd.10.5", [10, 1, 0]),
        ("riscv64gc-unknown-netbsd", [11, 0, 0]),
        ("i586-unknown-netbsd.11.2", [11, 1, 0]),
        ("x86_64-unknown-openbsd.8.1", [8, 0, 0]),
    ] {
        let target = Target::parse(spec)?;
        assert_eq!(select(&target, target.bsd().unwrap())?.2, expected);
    }
    for spec in [
        "x86_64-unknown-freebsd.13",
        "x86_64-unknown-netbsd.10",
        "x86_64-unknown-openbsd.7.7",
    ] {
        assert!(check_target(&Target::parse(spec)?).is_err());
    }
    Ok(())
}

fn libc_asm(spec: &str) -> String {
    let t = Target::parse(spec).unwrap();
    let os = t.bsd().unwrap();
    let (header, key, release) = select(&t, os).unwrap();
    let db = header.inflate().unwrap();
    let mut snapshot = db.snapshot(&key, release).unwrap();
    prepare_stubs(os, &mut snapshot).unwrap();
    stub(os, "c", &snapshot["c"].exports, t.is_64_bit())
}

#[test]
fn freebsd_release_picks_symbol_versions() {
    // FreeBSD 12 changed stat for 64-bit inodes: FBSD_1.5 is the
    // default from then on, and FBSD_1.0's stays as a compat symbol.
    let asm = libc_asm("x86_64-unknown-freebsd.14");
    assert!(asm.contains("stat@@FBSD_1.5"));
    assert!(asm.contains("stat@FBSD_1.0,"));
    // FreeBSD 14 is FBSD_1.7: nothing from 15's FBSD_1.8.
    assert!(!asm.contains("FBSD_1.8"));
    assert!(libc_asm("x86_64-unknown-freebsd.15").contains("FBSD_1.8"));
}

#[test]
fn freebsd_private_syscalls() {
    for release in [14, 15] {
        let asm = libc_asm(&format!("x86_64-unknown-freebsd.{release}"));
        assert!(asm.contains("__sys_writev@@FBSDprivate_1.0"));
        assert!(asm.contains("__sys_fsync@@FBSDprivate_1.0"));
        assert_eq!(asm.matches("FBSDprivate").count(), 2);
        assert!(asm.contains(".quad __progname") && asm.contains(".quad environ"));
    }
}

#[test]
fn openbsd_libc_follows_releases() {
    let old = libc_asm("x86_64-unknown-openbsd.7.9");
    assert!(old.contains(".weak SHA256Transform\n") && !old.contains("getexecpath"));
    let new = libc_asm("x86_64-unknown-openbsd");
    assert!(new.contains(".weak getexecpath\n") && !new.contains("SHA256Transform"));
}

#[test]
fn netbsd_exports_unversioned() {
    for spec in ["x86_64-unknown-netbsd", "sparc64-unknown-netbsd"] {
        let asm = libc_asm(spec);
        assert!(asm.contains(".globl malloc\n") && !asm.contains(".symver"));
    }
    let openbsd = libc_asm("sparc64-unknown-openbsd");
    assert!(openbsd.contains(".weak getexecpath\n") && !openbsd.contains(".symver"));
}
