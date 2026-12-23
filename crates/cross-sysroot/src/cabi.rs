//! Private CABI v1 snapshot reader. The family resolves aliases and release
//! policy before lookup. Only a sysroot cache miss needs to inflate the body.

mod asm;
pub(crate) use asm::{stub_asm, version_script};

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use flate2::{Decompress, FlushDecompress, Status};
use object::read::Bytes;

const MAX_HEADER: usize = 64 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

pub(crate) struct Header<'a> {
    pub targets: Vec<&'a str>,
    pub releases: Vec<[u64; 3]>,
    support: &'a [u8],
    compressed: &'a [u8],
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Function,
    Object(u64),
    Tls(u64),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Export<'a> {
    pub name: &'a str,
    pub version: Option<&'a str>,
    pub kind: Kind,
    pub weak: bool,
    pub default: bool,
}

pub(crate) struct Database<'a> {
    header: Header<'a>,
    body: Vec<u8>,
}

struct Reader<'a>(Bytes<'a>);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        Ok(self.0.read_bytes(n).ok().context("truncated CABI data")?.0)
    }

    fn number(&mut self) -> Result<u64> {
        let before = self.0.len();
        let value = self.0.read_uleb128().ok().context("invalid CABI integer")?;
        let bits = (64 - value.leading_zeros()).max(1);
        ensure!(
            before - self.0.len() == bits.div_ceil(7) as usize,
            "noncanonical CABI integer"
        );
        Ok(value)
    }

    fn index(&mut self) -> Result<usize> {
        Ok(self.number()?.try_into()?)
    }

    fn string(&mut self) -> Result<&'a str> {
        let n = self.index()?;
        let bytes = self.take(n)?;
        ensure!(n != 0 && !bytes.contains(&0), "invalid CABI string");
        Ok(std::str::from_utf8(bytes)?)
    }

    fn table<T: Ord>(&mut self, read: impl Fn(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let mut values = Vec::new();
        for _ in 0..self.index()? {
            let value = read(self)?;
            ensure!(
                values.last().is_none_or(|v| v < &value),
                "unordered CABI table"
            );
            values.push(value);
        }
        Ok(values)
    }
}

impl<'a> Header<'a> {
    pub fn parse(data: &'a [u8], family: &str) -> Result<Self> {
        let prefix = &data[..data.len().min(MAX_HEADER)];
        let mut r = Reader(Bytes(prefix));
        ensure!(r.take(5)? == b"CABI\x01", "unsupported CABI format");
        ensure!(r.string()? == family, "wrong CABI family");
        let targets = r.table(Reader::string)?;
        let releases = r.table(|r| Ok([r.number()?, r.number()?, r.number()?]))?;
        ensure!(
            !targets.is_empty() && !releases.is_empty(),
            "empty CABI axes"
        );
        let width = targets.len().div_ceil(8);
        let support = r.take(width * releases.len())?;
        let padding = (width * 8 - targets.len()) as u32;
        for row in support.chunks_exact(width) {
            ensure!(
                row[width - 1] <= u8::MAX >> padding,
                "invalid CABI target bits"
            );
        }
        let compressed = &data[prefix.len() - r.0.len()..];
        Ok(Self {
            targets,
            releases,
            support,
            compressed,
        })
    }

    /// Each release starts a new byte row, including when there are >64 targets.
    pub fn cell(&self, target: &str, release: [u64; 3]) -> Result<(usize, u8)> {
        let t = self
            .targets
            .binary_search(&target)
            .ok()
            .context("unknown CABI target")?;
        let v = self
            .releases
            .binary_search(&release)
            .ok()
            .context("unknown CABI release")?;
        let offset = v * self.targets.len().div_ceil(8) + t / 8;
        let bit = 1 << (t % 8);
        ensure!(self.support[offset] & bit != 0, "unsupported CABI snapshot");
        Ok((offset, bit))
    }

    pub fn inflate(self) -> Result<Database<'a>> {
        // Require StreamEnd: EOF alone doesn't guarantee a complete zlib trailer.
        let mut decoder = Decompress::new(true);
        let mut body = Vec::new();
        let mut buf = [0; 32768];
        loop {
            let start = decoder.total_in() as usize;
            let status =
                decoder.decompress(&self.compressed[start..], &mut buf, FlushDecompress::None)?;
            let end = decoder.total_out() as usize;
            ensure!(end <= MAX_BODY, "CABI body too large");
            let produced = end - body.len();
            body.extend_from_slice(&buf[..produced]);
            if status == Status::StreamEnd {
                ensure!(
                    decoder.total_in() as usize == self.compressed.len(),
                    "trailing CABI stream data"
                );
                return Ok(Database { header: self, body });
            }
            ensure!(
                produced > 0 || decoder.total_in() as usize > start,
                "truncated CABI stream"
            );
        }
    }
}

impl<'a> Reader<'a> {
    fn coverage(&mut self, support: &[u8], offset: usize, bit: u8) -> Result<Vec<bool>> {
        let mut selected = Vec::new();
        let mut previous: Option<&[u8]> = None;
        for _ in 0..self.index()? {
            let map = self.take(support.len())?;
            ensure!(
                map.iter().any(|&b| b != 0) && map.iter().zip(support).all(|(m, s)| m & !s == 0),
                "invalid CABI coverage"
            );
            // The encoder interns bitmaps in ascending little-endian integer order.
            ensure!(
                previous.is_none_or(|p| p.iter().rev().cmp(map.iter().rev()).is_lt()),
                "unordered CABI coverage"
            );
            previous = Some(map);
            selected.push(map[offset] & bit != 0);
        }
        Ok(selected)
    }

    fn active(&mut self, selected: &[bool]) -> Result<bool> {
        selected
            .get(self.index()?)
            .copied()
            .context("invalid CABI coverage ID")
    }

    fn symbols(&mut self, labels: &[&'a str], selected: &[bool]) -> Result<Vec<Export<'a>>> {
        let mut exports = Vec::new();
        let mut last_name = "";
        for _ in 0..self.index()? {
            let name = self.string()?;
            ensure!(name > last_name, "unordered CABI symbol");
            last_name = name;
            let count = self.index()?;
            ensure!(count != 0, "empty CABI symbol group");
            let mut previous = None;
            let mut last_label = None;
            let mut plain = false;
            for _ in 0..count {
                let active = self.active(selected)?;
                let label = self.index()?;
                let version = match label {
                    0 => None,
                    n => Some(*labels.get(n - 1).context("invalid CABI label ID")?),
                };
                let flags = self.take(1)?[0];
                let default = flags & 8 != 0;
                ensure!(flags < 16 && (!default || label != 0), "invalid CABI flags");
                let size = if flags & 3 == 0 { 0 } else { self.number()? };
                let kind = match flags & 3 {
                    0 => Kind::Function,
                    1 => Kind::Object(size),
                    2 => Kind::Tls(size),
                    _ => anyhow::bail!("invalid CABI kind"),
                };
                let key = (label, flags, size);
                ensure!(previous.is_none_or(|p| p < key), "unordered CABI variant");
                previous = Some(key);
                if !active {
                    continue;
                }
                ensure!(
                    last_label != Some(label),
                    "duplicate CABI definition of {name}"
                );
                last_label = Some(label);
                if default || label == 0 {
                    ensure!(!plain, "conflicting CABI defaults for {name}");
                    plain = true;
                }
                exports.push(Export {
                    name,
                    version,
                    kind,
                    weak: flags & 4 != 0,
                    default,
                });
            }
        }
        Ok(exports)
    }
}

impl Database<'_> {
    /// Walk all libraries once, retaining only the selected records. A present
    /// library with no exports still gets an entry in the result.
    pub fn snapshot(
        &self,
        target: &str,
        release: [u64; 3],
    ) -> Result<BTreeMap<&str, Vec<Export<'_>>>> {
        let (offset, bit) = self.header.cell(target, release)?;
        let mut r = Reader(Bytes(&self.body));
        let labels = r.table(Reader::string)?;
        let selected = r.coverage(self.header.support, offset, bit)?;
        let mut libraries = BTreeMap::new();
        let mut last_lib = "";
        for _ in 0..r.index()? {
            let lib = r.string()?;
            ensure!(lib > last_lib, "unordered CABI library");
            last_lib = lib;
            let present = r.active(&selected)?;
            let exports = r.symbols(&labels, &selected)?;
            if present {
                libraries.insert(lib, exports);
            } else {
                ensure!(exports.is_empty(), "CABI exports for absent library {lib}");
            }
        }
        ensure!(r.0.is_empty(), "trailing CABI body data");
        Ok(libraries)
    }
}

#[cfg(test)]
#[path = "../unit_tests/gnu.rs"]
mod gnu;
#[cfg(test)]
#[path = "../unit_tests/cabi.rs"]
mod tests;
