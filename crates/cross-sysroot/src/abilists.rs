//! Byte encodings shared by Zig's glibc and BSD abilists.

use anyhow::{Context, Result};

pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn u8(&mut self) -> Result<u8> {
        let (&byte, rest) = self
            .0
            .split_first()
            .context("abilists: unexpected end of data")?;
        self.0 = rest;
        Ok(byte)
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes([self.u8()?, self.u8()?]))
    }

    pub fn cstr(&mut self) -> Result<&'a str> {
        let end = self
            .0
            .iter()
            .position(|&c| c == 0)
            .context("abilists: unterminated string")?;
        let (bytes, rest) = self.0.split_at(end);
        self.0 = &rest[1..];
        Ok(std::str::from_utf8(bytes)?)
    }

    pub fn leb(&mut self) -> Result<u64> {
        let (mut r, mut shift) = (0u64, 0);
        loop {
            let b = self.u8()?;
            r |= u64::from(b & 0x7f) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                return Ok(r);
            }
        }
    }
}
