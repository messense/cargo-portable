use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::io::Write;

const FIXTURE: &[u8] = include_bytes!("snapshot.cabi");
const OLD: [u64; 3] = [14, 0, 0];
const NEW: [u64; 3] = [15, 0, 0];
const PATCH: [u64; 3] = [15, 0, 1];

#[test]
fn support_checks_do_not_inflate() {
    let header = Header::parse(FIXTURE, "freebsd").unwrap();
    let prefix = &FIXTURE[..FIXTURE.len() - header.compressed.len()];
    let h = Header::parse(prefix, "freebsd").unwrap();
    assert_eq!(h.releases, [OLD, NEW, PATCH]);
    assert_eq!(h.cell("t64", NEW).unwrap(), (17, 1));
    assert!(h.cell("t64", PATCH).is_err());
    assert!(h.cell("t00", [15, 1, 0]).is_err());
    assert!(h.cell("t65", OLD).is_err());
    assert!(h.inflate().is_err());
    assert!(Header::parse(FIXTURE, "netbsd").is_err());
}

#[test]
fn python_fixture_selects_exact_cells_and_preserves_aliases() -> Result<()> {
    let db = Header::parse(FIXTURE, "freebsd")?.inflate()?;
    let gap = Export {
        name: "gap",
        version: None,
        kind: Kind::Function,
        weak: true,
        default: false,
    };
    let old = db.snapshot("t00", OLD)?;
    assert!(old["empty"].is_empty());
    assert_eq!(old["c"][0], gap);
    assert_eq!(
        old["c"][1],
        Export {
            name: "timezone",
            version: Some("FBSD_1.0"),
            kind: Kind::Function,
            weak: false,
            default: true
        }
    );
    assert_eq!(db.snapshot("t64", OLD)?["c"], old["c"][1..]);
    assert!(db.snapshot("t63", OLD)?.is_empty());

    let new = db.snapshot("t00", NEW)?;
    assert_eq!(new.len(), 1);
    assert_eq!(
        new["c"],
        [
            Export {
                name: "legacy",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.0"),
                kind: Kind::Function,
                weak: false,
                default: false
            },
            Export {
                name: "timezone",
                version: Some("FBSD_1.8"),
                kind: Kind::Object(8),
                weak: false,
                default: true
            },
        ]
    );
    let wide = db.snapshot("t64", NEW)?;
    assert_eq!(wide["c"], std::slice::from_ref(&gap));
    assert_eq!(
        wide["sys"],
        [Export {
            name: "slot",
            version: None,
            kind: Kind::Tls(16384),
            weak: true,
            default: false
        }]
    );
    let patch = db.snapshot("t00", PATCH)?;
    assert_eq!(patch["c"][0], gap);
    assert_eq!(patch["c"][1].kind, Kind::Object(0));
    Ok(())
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
    bad[4] = 2;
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
        let result = Header::parse(&data, "freebsd")?.inflate();
        if size == MAX_BODY {
            assert_eq!(result?.body.len(), size);
        } else {
            assert!(result.is_err());
        }
    }
    Ok(())
}

#[test]
fn rejects_invalid_body_structure() {
    // One target, one release, one library and one unversioned function.
    let header = b"CABI\x01\x07freebsd\x01\x03t00\x01\x0e\0\0\x01";
    let check = |body: &[u8]| {
        let mut writer = ZlibEncoder::new(header.to_vec(), Compression::fast());
        writer.write_all(body).unwrap();
        read(&writer.finish().unwrap())
    };
    let body = [0, 1, 1, 1, 1, b'c', 0, 1, 1, b'f', 1, 0, 0, 0];
    check(&body).unwrap();
    for (offset, value) in [
        (2, 0),
        (2, 2),
        (6, 1),
        (9, 0),
        (10, 0),
        (11, 1),
        (12, 1),
        (13, 3),
        (13, 8),
        (13, 16),
    ] {
        let mut invalid = body;
        invalid[offset] = value;
        assert!(check(&invalid).is_err(), "{offset}: {value}");
    }
    assert!(check(&[&body[..], &[0]].concat()).is_err());
    assert!(check(&[&[0x80][..], &body].concat()).is_err());
    assert!(check(&[0xff; 10]).is_err());
}
