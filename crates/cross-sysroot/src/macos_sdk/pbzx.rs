//! PBZX stream reader and Payload decompression dispatch.

use std::io::{self, Read};

use anyhow::{Result, bail};
use flate2::read::GzDecoder;

pub(super) const XZ_MAGIC: &[u8; 6] = &[0xFD, b'7', b'z', b'X', b'Z', 0x00];

/// Parse the 12-byte PBZX stream header and first 16-byte chunk header from a
/// (possibly truncated) range-request prefix, returning `(is_raw, chunk_prefix)`.
pub(super) fn first_chunk_prefix(data: &[u8]) -> Option<(bool, &[u8])> {
    if data.len() < 28 || &data[0..4] != b"pbzx" {
        return None;
    }
    let uncomp_sz = u64::from_be_bytes(data[12..20].try_into().unwrap());
    let comp_sz = u64::from_be_bytes(data[20..28].try_into().unwrap());
    let rest = &data[28..];
    let slice = usize::try_from(comp_sz)
        .ok()
        .and_then(|n| rest.get(..n))
        .unwrap_or(rest);
    Some((comp_sz == uncomp_sz, slice))
}

pub(super) fn open_payload_reader<'a>(payload: &'a [u8]) -> Result<Box<dyn Read + 'a>> {
    if payload.starts_with(b"pbzx") {
        Ok(Box::new(PbzxReader::new(payload)?))
    } else if payload.starts_with(&[0x1F, 0x8B]) {
        Ok(Box::new(GzDecoder::new(payload)))
    } else if payload.starts_with(XZ_MAGIC) {
        Ok(Box::new(lzma_rust2::XzReader::new(payload, false)))
    } else if payload.starts_with(b"070707")
        || payload.starts_with(b"070701")
        || payload.starts_with(b"070702")
    {
        Ok(Box::new(payload))
    } else {
        bail!("unrecognized Payload format (expected pbzx, gzip, xz, or cpio)");
    }
}

enum PbzxChunk<'a> {
    None,
    Raw(&'a [u8]),
    Xz(Box<lzma_rust2::XzReader<&'a [u8]>>),
}

struct PbzxReader<'a> {
    data: &'a [u8],
    pos: usize,
    chunk: PbzxChunk<'a>,
}

impl<'a> PbzxReader<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        if data.len() < 12 || &data[0..4] != b"pbzx" {
            bail!("invalid pbzx header");
        }
        Ok(Self {
            data,
            pos: 12,
            chunk: PbzxChunk::None,
        })
    }
}

impl Read for PbzxReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match &mut self.chunk {
                PbzxChunk::Raw(slice) => {
                    let n = slice.read(buf)?;
                    if n > 0 {
                        return Ok(n);
                    }
                    self.chunk = PbzxChunk::None;
                }
                PbzxChunk::Xz(xz) => {
                    let n = xz.read(buf)?;
                    if n > 0 {
                        return Ok(n);
                    }
                    self.chunk = PbzxChunk::None;
                }
                PbzxChunk::None => {
                    if self.pos >= self.data.len() {
                        return Ok(0);
                    }
                    if self.pos + 16 > self.data.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated pbzx chunk header",
                        ));
                    }
                    let uncompressed_size =
                        u64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
                    let compressed_size = u64::from_be_bytes(
                        self.data[self.pos + 8..self.pos + 16].try_into().unwrap(),
                    );
                    self.pos += 16;
                    let comp_len = usize::try_from(compressed_size).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "pbzx chunk size overflow")
                    })?;
                    let end = self.pos.checked_add(comp_len).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "pbzx chunk offset overflow")
                    })?;
                    if end > self.data.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated pbzx chunk body",
                        ));
                    }
                    let slice = &self.data[self.pos..end];
                    self.pos = end;
                    if compressed_size == uncompressed_size {
                        self.chunk = PbzxChunk::Raw(slice);
                    } else {
                        self.chunk =
                            PbzxChunk::Xz(Box::new(lzma_rust2::XzReader::new(slice, false)));
                    }
                }
            }
        }
    }
}
