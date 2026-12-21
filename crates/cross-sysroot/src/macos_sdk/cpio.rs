use std::io::{self, Read};

use anyhow::{Context, Result, bail};

pub(super) struct Header {
    pub mode: u32,
    pub namesize: usize,
    pub filesize: u64,
    pub name_pad: usize,
    pub data_pad: u64,
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..])? {
            0 if read == 0 => return Ok(false),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF in CPIO archive",
                ));
            }
            n => read += n,
        }
    }
    Ok(true)
}

fn parse_octal(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII octal field in CPIO header")?;
    u64::from_str_radix(s.trim(), 8).with_context(|| format!("invalid CPIO octal field `{s}`"))
}

fn parse_hex(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII hex field in CPIO header")?;
    u64::from_str_radix(s.trim(), 16).with_context(|| format!("invalid CPIO hex field `{s}`"))
}

pub(super) fn read_header(reader: &mut impl Read) -> Result<Option<Header>> {
    let mut magic = [0; 6];
    if !read_exact_or_eof(reader, &mut magic)? {
        return Ok(None);
    }
    let header = if &magic == b"070707" {
        let mut rest = [0u8; 70];
        reader
            .read_exact(&mut rest)
            .context("truncated odc CPIO header")?;
        let mode = parse_octal(&rest[12..18])? as u32;
        let namesize = parse_octal(&rest[53..59])? as usize;
        let filesize = parse_octal(&rest[59..70])?;
        Header {
            mode,
            namesize,
            filesize,
            name_pad: 0,
            data_pad: 0,
        }
    } else if &magic == b"070701" || &magic == b"070702" {
        let mut rest = [0u8; 104];
        reader
            .read_exact(&mut rest)
            .context("truncated newc CPIO header")?;
        let mode = parse_hex(&rest[8..16])? as u32;
        let filesize = parse_hex(&rest[48..56])?;
        let namesize = parse_hex(&rest[88..96])?;
        Header {
            mode,
            namesize: namesize as usize,
            filesize,
            name_pad: ((4 - (110 + namesize) % 4) % 4) as usize,
            data_pad: (4 - filesize % 4) % 4,
        }
    } else {
        bail!("unsupported CPIO header magic: {:?}", magic);
    };
    Ok(Some(header))
}
