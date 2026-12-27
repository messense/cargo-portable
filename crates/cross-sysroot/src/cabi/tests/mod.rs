use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

pub(crate) fn assert_shared(exports: &[Export<'_>], a: &str, b: &str) {
    let storage = |name| {
        exports
            .iter()
            .find(|e| e.name == name)
            .unwrap()
            .storage
            .unwrap()
    };
    assert_eq!(storage(a), storage(b));
}

static FIXTURE: &[u8] = include_bytes!("snapshot.cabi");
static MINIMAL: &[u8] = include_bytes!("minimal.cabi");
const OLD: [u64; 3] = [14, 0, 0];
const NEW: [u64; 3] = [15, 0, 0];
const PATCH: [u64; 3] = [15, 0, 1];
const LATE: [u64; 3] = [15, 0, 8];

#[test]
fn support_checks_do_not_inflate() {
    let header = Header::parse(FIXTURE, "freebsd").unwrap();
    let prefix = &FIXTURE[..FIXTURE.len() - header.compressed.len()];
    let h = Header::parse(prefix, "freebsd").unwrap();
    assert_eq!(h.targets, ["t00", "t01", "t02"]);
    assert_eq!(h.releases.len(), 9);
    assert_eq!(h.releases[0], OLD);
    assert_eq!(h.releases[1], NEW);
    assert_eq!(h.releases[2], PATCH);
    assert_eq!(h.releases[8], LATE);
    // Target 2 (row offset 4), release index 8 (second byte of target row, bit 0).
    assert_eq!(h.cell("t02", LATE).unwrap(), (5, 1));
    assert!(h.cell("t02", PATCH).is_err());
    assert!(h.cell("t00", [15, 1, 0]).is_err());
    assert!(h.cell("t03", OLD).is_err());
    assert!(h.inflate().is_err());
    assert!(Header::parse(FIXTURE, "netbsd").is_err());
}

#[test]
fn python_fixture_selects_exact_cells_sonames_visibility_and_aliases() -> Result<()> {
    let db = Header::parse(FIXTURE, "freebsd")?.inflate()?;
    let gap = Export {
        name: "gap",
        version: None,
        kind: Kind::Function,
        weak: true,
        default: false,
        protected: true,
        storage: None,
    };
    let old = db.snapshot("t00", OLD)?;
    assert_eq!(old["empty"].soname, "libempty.so.0");
    assert!(old["empty"].exports.is_empty());
    assert_eq!(old["util"].soname, "libutil.so.9");
    assert_eq!(old["c"].soname, "libc.so.7");
    assert_eq!(old["c"].exports[0], gap);
    assert_eq!(
        old["c"].exports[1],
        Export {
            name: "timezone",
            version: Some("FBSD_1.0"),
            kind: Kind::Function,
            weak: false,
            default: true,
            protected: false,
            storage: None,
        }
    );
    assert_eq!(db.snapshot("t02", OLD)?["c"].exports, old["c"].exports[1..]);
    assert!(db.snapshot("t01", OLD)?.is_empty());

    let new = db.snapshot("t00", NEW)?;
    assert_eq!(new.len(), 2);
    assert_eq!(new["util"].soname, "libutil.so.10");
    assert_eq!(
        new["c"].exports,
        [
            Export {
                name: "___brk_addr",
                version: Some("FBSD_1.0"),
                kind: Kind::Object(8),
                weak: true,
                default: true,
                protected: false,
                storage: Some(0),
            },
            Export {
                name: "__curbrk",
                version: Some("FBSD_1.0"),
                kind: Kind::Object(8),
                weak: false,
                default: true,
                protected: false,
                storage: Some(0),
            },
            Export {
                name: "legacy",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false,
                protected: false,
                storage: None,
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false,
                protected: false,
                storage: None,
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.8"),
                kind: Kind::Object(8),
                weak: false,
                default: true,
                protected: false,
                storage: None,
            },
        ]
    );
    let late = db.snapshot("t02", LATE)?;
    assert_eq!(late["c"].exports, std::slice::from_ref(&gap));
    assert_eq!(late["sys"].soname, "libsys.so.7");
    assert_eq!(
        late["sys"].exports,
        [Export {
            name: "slot",
            version: None,
            kind: Kind::Tls(16384),
            weak: true,
            default: false,
            protected: false,
            storage: None,
        }]
    );
    let patch = db.snapshot("t00", PATCH)?;
    assert_eq!(patch["c"].exports[0], gap);
    assert_eq!(patch["c"].exports[1].kind, Kind::Object(0));
    Ok(())
}

#[test]
fn stub_asm_emits_shared_storage_protected_visibility_and_32bit_alignment() {
    let exports = [
        Export {
            name: "___brk_addr",
            version: Some("GLIBC_2.0"),
            kind: Kind::Object(4),
            weak: true,
            default: true,
            protected: false,
            storage: Some(0),
        },
        Export {
            name: "__curbrk",
            version: Some("GLIBC_2.0"),
            kind: Kind::Object(4),
            weak: false,
            default: true,
            protected: false,
            storage: Some(0),
        },
        Export {
            name: "_tzname",
            version: None,
            kind: Kind::Object(8),
            weak: false,
            default: false,
            protected: false,
            storage: Some(1),
        },
        Export {
            name: "memcpy",
            version: None,
            kind: Kind::Function,
            weak: false,
            default: false,
            protected: true,
            storage: None,
        },
        Export {
            name: "orphan",
            version: None,
            kind: Kind::Object(4),
            weak: false,
            default: false,
            protected: false,
            storage: Some(2),
        },
        Export {
            name: "tzname",
            version: None,
            kind: Kind::Object(8),
            weak: true,
            default: false,
            protected: false,
            storage: Some(1),
        },
    ];
    let asm = stub_asm(&exports, false, &["_IO_stdin_used"]);
    assert!(asm.contains(".protected memcpy\n"));
    assert!(asm.contains(".size __cabi_1, 4\n.set __cabi_1, __cabi_0\n"));
    assert!(asm.contains(".balign 8\n.globl _tzname\n"));
    assert!(asm.contains(".size tzname, 8\n.set tzname, _tzname\n"));
    assert!(asm.contains(".size orphan, 4\norphan: .fill 4, 1, 0\n"));
}

#[test]
fn stub_asm_uses_only_explicit_storage_ids() {
    let obj = |name, version, weak, storage| Export {
        name,
        version: Some(version),
        kind: Kind::Object(4),
        weak,
        default: false,
        protected: false,
        storage,
    };
    let exports = [
        obj("__signgam", "GLIBC_2.23", false, Some(0)),
        obj("_sys_nerr", "GLIBC_2.2.5", false, Some(1)),
        obj("_sys_nerr", "GLIBC_2.12", false, Some(2)),
        obj("orphan_nerr", "GLIBC_2.99", true, None),
        obj("signgam", "GLIBC_2.2.5", true, Some(0)),
        obj("sys_nerr", "GLIBC_2.2.5", false, Some(1)),
        obj("sys_nerr", "GLIBC_2.12", false, Some(2)),
    ];
    let asm = stub_asm(&exports, true, &[]);
    // Concrete versioned definitions keep distinct storage allocations.
    assert!(asm.contains(".size __cabi_1, 4\n__cabi_1: .fill 4, 1, 0\n"));
    assert!(asm.contains(".size __cabi_2, 4\n__cabi_2: .fill 4, 1, 0\n"));
    // Matching versions bind to their corresponding versioned owner, never all to the first.
    assert!(asm.contains(".size __cabi_5, 4\n.set __cabi_5, __cabi_1\n"));
    assert!(asm.contains(".size __cabi_6, 4\n.set __cabi_6, __cabi_2\n"));
    // Cross-version resolution still works when the concrete owner is unique.
    assert!(asm.contains(".size __cabi_4, 4\n.set __cabi_4, __cabi_0\n"));
    // A definition without a group has independent storage.
    assert!(asm.contains(".size __cabi_3, 4\n__cabi_3: .fill 4, 1, 0\n"));
}

fn read(data: &[u8]) -> Result<()> {
    Header::parse(data, "freebsd")?
        .inflate()?
        .snapshot("t00", OLD)?;
    Ok(())
}

#[test]
fn rejects_truncation_corruption_and_trailing_data() {
    for end in 0..FIXTURE.len() {
        assert!(read(&FIXTURE[..end]).is_err(), "accepted {end} bytes");
    }
    let mut bad = FIXTURE.to_vec();
    *bad.last_mut().unwrap() ^= 1;
    assert!(read(&bad).is_err());
    assert!(read(&[FIXTURE, FIXTURE].concat()).is_err());
    let mut bad = FIXTURE.to_vec();
    bad[4] = 1;
    assert!(read(&bad).is_err());
}

#[test]
fn inflate_enforces_the_limit_across_chunks() -> Result<()> {
    let header = Header::parse(FIXTURE, "freebsd")?;
    let prefix = &FIXTURE[..FIXTURE.len() - header.compressed.len()];
    for size in [MAX_BODY, MAX_BODY + 1] {
        let mut writer = ZlibEncoder::new(prefix.to_vec(), Compression::fast());
        writer.write_all(&vec![42; size])?;
        let data = writer.finish()?;
        let err = Header::parse(&data, "freebsd")?.inflate().err().unwrap();
        if size == MAX_BODY {
            assert!(!err.to_string().contains("too large"), "{err}");
        } else {
            assert!(err.to_string().contains("too large"), "{err}");
        }
    }
    Ok(())
}

#[test]
fn rejects_invalid_body_structure() {
    // One target, one release, one library (libc.so.7) and one unversioned function.
    let header = b"CABI\x02\x12\x07freebsd\x01\x03t00\x01\x0e\0\0\x01";
    let check = |body: &[u8]| {
        let mut writer = ZlibEncoder::new(header.to_vec(), Compression::fast());
        writer.write_all(body).unwrap();
        read(&writer.finish().unwrap())
    };
    let mut body = vec![0, 1, 1, 1, 0, 1, b'c', 1, 0, 9];
    body.extend_from_slice(b"libc.so.7");
    body.extend_from_slice(&[0, 1, 0, b'f', 0, 1, 0, 0, 0]);
    check(&body).unwrap();
    let end = body.len();
    for (offset, value) in [
        (2, 0),          // zero coverage mask
        (2, 2),          // coverage bit outside support
        (5, 0),          // empty library name
        (7, 0),          // zero sonames
        (8, 1),          // non-zero prefix on first soname
        (end - 7, 1),    // non-zero prefix on first symbol
        (end - 6, 0),    // empty symbol name
        (end - 5, 1),    // missing terminator
        (end - 3, 3),    // invalid kind code 3
        (end - 3, 8),    // default without versioned
        (end - 3, 0x20), // storage on function
        (end - 3, 0x40), // versioned with empty label table
        (end - 2, 1),    // out-of-range coverage ID
        (end - 1, 1),    // out-of-range chain ID
    ] {
        let mut invalid = body.clone();
        invalid[offset] = value;
        assert!(check(&invalid).is_err(), "{offset}: {value}");
    }
    assert!(check(&[&body[..], &[0]].concat()).is_err());
    assert!(check(&[&[0x80][..], &body].concat()).is_err());
    assert!(check(&[0xff; 10]).is_err());
    check(&[0; 4]).unwrap();
    for tail in [
        [2, 0, 0, 0, 0, 0],    // duplicate chain
        [2, 4, 0, 0, 0, 0],    // reversed chains
        [2, 0, 0, 4, 0, 0],    // unused chain
        [1, 0x80, 0, 4, 0, 0], // overlapping definitions
    ] {
        assert!(check(&[&body[..end - 4], &tail].concat()).is_err());
    }
}

#[test]
fn shared_python_vectors() -> Result<()> {
    let minimal = Header::parse(MINIMAL, "test")?.inflate()?;
    let libs = minimal.snapshot("x", [1, 0, 0])?;
    assert_shared(&libs["c"].exports, "aa", "ab");
    assert_eq!(libs["c"].exports[2].kind, Kind::Function);
    let db = Header::parse(include_bytes!("storage.cabi"), "test")?.inflate()?;
    for (release, size, id) in [(OLD, 4, 0), (NEW, 8, 0), (PATCH, 8, 1)] {
        let libs = db.snapshot("x", release)?;
        let objects = &libs["c"].exports;
        assert_eq!(objects.len(), 2);
        assert!(
            objects
                .iter()
                .all(|e| e.kind == Kind::Object(size) && e.storage == Some(id))
        );
        let tls = &libs["m"].exports;
        assert_eq!(tls.len(), 2);
        assert!(
            tls.iter()
                .all(|e| e.kind == Kind::Tls(4) && e.storage == Some(0))
        );
        assert!(stub_asm(tls, true, &[]).contains(".set __cabi_1, __cabi_0"));
    }
    let wide = Header::parse(include_bytes!("wide.cabi"), "test")?.inflate()?;
    for i in 0..9 {
        let libs = wide.snapshot("x", [1, 0, i])?;
        let actual = libs["c"].exports.iter().map(|e| e.name).collect::<Vec<_>>();
        let expected = (1..=257)
            .filter(|m| m & (1 << i) != 0)
            .map(|m| format!("f{m:03}"))
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }
    Ok(())
}

#[test]
fn validates_storage_outside_the_selected_cell() {
    // Two releases. a and b share four bytes in the first, eight in the second.
    let header = b"CABI\x02\x15\x07freebsd\x01\x03t00\x02\x0e\0\0\x0f\0\0\x03";
    let prefix = b"\0\x03\x01\x02\x03\x01\0\x01c\x01\0\x01c\x02\x02\0\0a\0b\0";
    let check = |tail: &[u8]| {
        let mut writer = ZlibEncoder::new(header.to_vec(), Compression::fast());
        writer.write_all(prefix).unwrap();
        writer.write_all(tail).unwrap();
        read(&writer.finish().unwrap())
    };
    check(&[1, 0xa1, 0, 4, 0, 0x21, 1, 8, 0, 0, 0]).unwrap();
    for (flags, size, id) in [(0x21, 9, 0), (0x22, 8, 0), (0x21, 0, 0), (0x21, 8, 1)] {
        // Weak binding keeps the second chain lexically after the first.
        let first = [0xa1, 0, 4, 0, 0x21, 1, 8, 0];
        let second = [0xa1, 0, 4, 0, flags | 4, 1, size, id];
        assert!(check(&[&[2][..], &first, &second, &[0, 1]].concat()).is_err());
    }
    assert!(check(&[2, 0x21, 0, 4, 0, 0xa1, 0, 4, 0, 0x21, 1, 8, 0, 1, 0]).is_err());
    // The second definition cannot extend coverage beyond the minimum key.
    assert!(check(&[2, 0x21, 0, 4, 0, 0xa1, 0, 4, 0, 0x21, 1, 8, 0, 0, 1]).is_err());
}

#[test]
fn rejects_conflicts_before_emission() -> Result<()> {
    let db = Header::parse(MINIMAL, "test")?.inflate()?;
    let mut libs = db.snapshot("x", [1, 0, 0])?;
    check_outputs(&libs, |_, _| false, &[])?;
    assert!(check_outputs(&libs, |_, _| true, &[]).is_err());
    assert!(check_outputs(&libs, |_, _| false, &["LIBC.SO"]).is_err());
    for name in ["..", "a.b", "a$b"] {
        let lib = Library {
            soname: "libc.so",
            exports: vec![],
        };
        assert!(check_outputs(&BTreeMap::from([(name, lib)]), |_, _| false, &[]).is_err());
    }
    libs.get_mut("c").unwrap().exports[0].name = ".div";
    check_outputs(&libs, |_, _| false, &[])?;
    for name in [".", ".Llocal", "$0"] {
        libs.get_mut("c").unwrap().exports[0].name = name;
        assert!(check_outputs(&libs, |_, _| false, &[]).is_err());
    }
    Ok(())
}

#[test]
fn coverage_order_uses_all_target_bits() -> Result<()> {
    // Each mask has exactly one target. Lexical bytes alone reverse this order.
    let support = [1; 129];
    let header = Header {
        targets: vec!["x"; 129],
        releases: vec![OLD],
        support: &support,
        compressed: &[],
    };
    let mut body = vec![0, 3];
    for t in 0..129 {
        body.extend([u8::from(t == 63), u8::from(t == 64), u8::from(t == 128)]);
    }
    // Three disjoint SONAMEs and no symbols.
    body.extend_from_slice(b"\x01\0\x01c\x03\0\x01a\0\0\x01b\x01\0\x01c\x02\0\0");
    let check = |data: &[u8]| {
        Database::parse(
            Header {
                targets: header.targets.clone(),
                releases: header.releases.clone(),
                ..header
            },
            data,
        )
    };
    check(&body)?;
    body.swap(2 + 64 * 3 + 1, 2 + 64 * 3 + 2);
    body.swap(2 + 128 * 3 + 1, 2 + 128 * 3 + 2);
    assert!(check(&body).is_err());
    Ok(())
}
