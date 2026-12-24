use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

static FIXTURE: &[u8] = include_bytes!("snapshot.cabi");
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
        alias: None,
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
            alias: None,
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
                alias: Some("__curbrk"),
            },
            Export {
                name: "__curbrk",
                version: Some("FBSD_1.0"),
                kind: Kind::Object(8),
                weak: false,
                default: true,
                protected: false,
                alias: None,
            },
            Export {
                name: "legacy",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false,
                protected: false,
                alias: None,
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false,
                protected: false,
                alias: None,
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.8"),
                kind: Kind::Object(8),
                weak: false,
                default: true,
                protected: false,
                alias: None,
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
            alias: None,
        }]
    );
    let patch = db.snapshot("t00", PATCH)?;
    assert_eq!(patch["c"].exports[0], gap);
    assert_eq!(patch["c"].exports[1].kind, Kind::Object(0));
    Ok(())
}

#[test]
fn stub_asm_emits_forward_aliases_protected_visibility_and_32bit_alignment() {
    let exports = [
        Export {
            name: "___brk_addr",
            version: Some("GLIBC_2.0"),
            kind: Kind::Object(4),
            weak: true,
            default: true,
            protected: false,
            alias: Some("__curbrk"),
        },
        Export {
            name: "__curbrk",
            version: Some("GLIBC_2.0"),
            kind: Kind::Object(4),
            weak: false,
            default: true,
            protected: false,
            alias: None,
        },
        Export {
            name: "_tzname",
            version: None,
            kind: Kind::Object(8),
            weak: false,
            default: false,
            protected: false,
            alias: None,
        },
        Export {
            name: "memcpy",
            version: None,
            kind: Kind::Function,
            weak: false,
            default: false,
            protected: true,
            alias: None,
        },
        Export {
            name: "orphan",
            version: None,
            kind: Kind::Object(4),
            weak: false,
            default: false,
            protected: false,
            alias: Some("filtered_private_target"),
        },
        Export {
            name: "tzname",
            version: None,
            kind: Kind::Object(8),
            weak: true,
            default: false,
            protected: false,
            alias: Some("_tzname"),
        },
    ];
    let asm = stub_asm(&exports, false, &["_IO_stdin_used"]);
    assert!(asm.contains(".protected memcpy\n"));
    assert!(asm.contains(".size __cabi_0, 4\n.set __cabi_0, __cabi_1\n"));
    assert!(asm.contains(".balign 8\n.globl _tzname\n"));
    assert!(asm.contains(".size tzname, 8\n.set tzname, _tzname\n"));
    assert!(asm.contains(".size orphan, 4\norphan: .fill 4, 1, 0\n"));
}

#[test]
fn stub_asm_binds_versioned_data_aliases_by_version_or_unambiguous_owner() {
    let obj = |name, version, weak, alias| Export {
        name,
        version: Some(version),
        kind: Kind::Object(4),
        weak,
        default: false,
        protected: false,
        alias,
    };
    let exports = [
        obj("__signgam", "GLIBC_2.23", false, None),
        obj("_sys_nerr", "GLIBC_2.2.5", false, None),
        obj("_sys_nerr", "GLIBC_2.12", false, None),
        obj("orphan_nerr", "GLIBC_2.99", true, Some("_sys_nerr")),
        obj("signgam", "GLIBC_2.2.5", true, Some("__signgam")),
        obj("sys_nerr", "GLIBC_2.2.5", false, Some("_sys_nerr")),
        obj("sys_nerr", "GLIBC_2.12", false, Some("_sys_nerr")),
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
    // Multi-version owners are ambiguous across versions without an exact match.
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
    body.extend_from_slice(&[0, 1, 0, 1, b'f', 0, 0]);
    check(&body).unwrap();
    let end = body.len();
    for (offset, value) in [
        (2, 0),          // zero coverage mask
        (2, 2),          // coverage bit outside support
        (5, 0),          // empty library name
        (7, 0),          // zero sonames
        (8, 1),          // non-zero prefix on first soname
        (end - 5, 1),    // non-zero prefix on first symbol
        (end - 4, 0),    // empty symbol name
        (end - 2, 3),    // invalid kind code 3
        (end - 2, 8),    // default without versioned
        (end - 2, 0x20), // alias on function
        (end - 2, 0x40), // versioned with empty label table
        (end - 1, 1),    // out-of-range coverage ID
    ] {
        let mut invalid = body.clone();
        invalid[offset] = value;
        assert!(check(&invalid).is_err(), "{offset}: {value}");
    }
    assert!(check(&[&body[..], &[0]].concat()).is_err());
    assert!(check(&[&[0x80][..], &body].concat()).is_err());
    assert!(check(&[0xff; 10]).is_err());
}
