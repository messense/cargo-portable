//! Private CABI v2 snapshot reader. The family resolves aliases and release
//! policy before lookup. Only a sysroot cache miss needs to inflate the body.

mod asm;
mod body;
pub(crate) use asm::{check_outputs, stub_asm, version_script};

use std::collections::BTreeMap;
use std::ops::Range;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Function,
    Object(u64),
    Tls(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Export<'a> {
    pub name: &'a str,
    pub version: Option<&'a str>,
    pub kind: Kind,
    pub weak: bool,
    pub default: bool,
    pub protected: bool,
    pub storage: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Library<'a> {
    pub soname: &'a str,
    pub exports: Vec<Export<'a>>,
}

#[cfg(test)]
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

#[derive(Clone, Copy)]
struct Span(usize, usize);

struct VariantRecord {
    coverage: usize,
    label: Option<usize>,
    kind: Kind,
    weak: bool,
    default: bool,
    protected: bool,
    storage: Option<usize>,
}

struct GroupRecord {
    name: Span,
    variants: Range<usize>,
}

struct LibRecord {
    name: Span,
    sonames: Vec<(Span, usize)>,
    groups: Range<usize>,
}

pub(crate) struct Database<'a> {
    header: Header<'a>,
    strings: String,
    labels: Vec<Span>,
    coverage: Vec<u8>,
    map_len: usize,
    libs: Vec<LibRecord>,
    groups: Vec<GroupRecord>,
    variants: Vec<VariantRecord>,
}

fn is_family(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn is_target(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_soname(s: &str) -> bool {
    let mut bytes = s.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

fn is_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    !s.starts_with("__cabi_")
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'.' | b'$'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'$'))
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

    fn raw_string(&mut self, valid: fn(&str) -> bool) -> Result<&'a str> {
        let n = self.index()?;
        let s = std::str::from_utf8(self.take(n)?)?;
        ensure!(valid(s), "invalid CABI string");
        Ok(s)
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

    fn front_string(
        &mut self,
        arena: &mut Vec<u8>,
        prev: &mut Option<Span>,
        valid: fn(&str) -> bool,
    ) -> Result<Span> {
        let prefix = self.index()?;
        let suffix_len = self.index()?;
        let suffix = self.take(suffix_len)?;
        Self::append(arena, prev, valid, prefix, suffix)
    }

    fn append(
        arena: &mut Vec<u8>,
        prev: &mut Option<Span>,
        valid: fn(&str) -> bool,
        prefix: usize,
        suffix: &[u8],
    ) -> Result<Span> {
        let prev_bytes = match *prev {
            Some(Span(a, b)) => &arena[a..b],
            None => &[],
        };
        // Proves non-empty output, zero prefix on element 0, strict lexical
        // ordering, and canonical maximal prefix sharing in O(1).
        ensure!(
            prefix <= prev_bytes.len()
                && !suffix.is_empty()
                && prev_bytes.get(prefix).is_none_or(|&b| suffix[0] > b),
            "invalid or unordered CABI string"
        );
        let start = arena.len();
        ensure!(
            start + prefix + suffix.len() <= MAX_BODY,
            "CABI string resource limit"
        );
        if let Some(Span(a, _)) = *prev {
            arena.extend_from_within(a..a + prefix);
        }
        arena.extend_from_slice(suffix);
        let end = arena.len();
        let text = std::str::from_utf8(&arena[start..end])?;
        ensure!(valid(text), "invalid CABI identifier");
        let span = Span(start, end);
        *prev = Some(span);
        Ok(span)
    }
}

impl<'a> Header<'a> {
    pub fn parse(data: &'a [u8], family: &str) -> Result<Self> {
        let mut outer = Reader(Bytes(data));
        ensure!(outer.take(5)? == b"CABI\x02", "unsupported CABI format");
        let header_len = outer.index()?;
        let consumed = data.len() - outer.0.len();
        ensure!(
            consumed.saturating_add(header_len) <= MAX_HEADER,
            "CABI header too large"
        );
        let mut r = Reader(Bytes(outer.take(header_len)?));
        let compressed = outer.0.0;
        ensure!(r.raw_string(is_family)? == family, "wrong CABI family");
        let targets = r.table(|r| r.raw_string(is_target))?;
        let releases = r.table(|r| Ok([r.number()?, r.number()?, r.number()?]))?;
        ensure!(
            !targets.is_empty() && !releases.is_empty(),
            "empty CABI axes"
        );
        let r_width = releases.len().div_ceil(8);
        let support = r.take(targets.len() * r_width)?;
        let padding = (r_width * 8 - releases.len()) as u32;
        let mut used = vec![0; r_width];
        for row in support.chunks_exact(r_width) {
            ensure!(row.iter().any(|&b| b != 0), "unused CABI target");
            for (a, b) in used.iter_mut().zip(row) {
                *a |= b;
            }
            ensure!(
                row[r_width - 1] <= u8::MAX >> padding,
                "invalid CABI release bits"
            );
        }
        ensure!(
            (0..releases.len()).all(|i| used[i / 8] & (1 << (i % 8)) != 0),
            "unused CABI release"
        );
        ensure!(r.0.is_empty(), "trailing CABI header data");
        Ok(Self {
            targets,
            releases,
            support,
            compressed,
        })
    }

    /// Target-major layout: each target starts a byte row, including when >64 releases exist.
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
        let offset = t * self.releases.len().div_ceil(8) + v / 8;
        let bit = 1 << (v % 8);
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
                return Database::parse(self, &body);
            }
            ensure!(
                produced > 0 || decoder.total_in() as usize > start,
                "truncated CABI stream"
            );
        }
    }
}

impl<'a> Database<'a> {
    fn str(&self, span: Span) -> &str {
        &self.strings[span.0..span.1]
    }

    /// Project the validated database onto `(target, release)`. A present
    /// library with no exports still gets a `Library` entry with its SONAME.
    pub fn snapshot(&self, target: &str, release: [u64; 3]) -> Result<BTreeMap<&str, Library<'_>>> {
        let (offset, bit) = self.header.cell(target, release)?;
        let active = |cid: usize| self.coverage[cid * self.map_len + offset] & bit != 0;
        let mut libraries = BTreeMap::new();
        for lib in &self.libs {
            let Some(&(soname, _)) = lib.sonames.iter().find(|&&(_, cid)| active(cid)) else {
                continue;
            };
            let lib_groups = &self.groups[lib.groups.clone()];
            let mut exports = Vec::new();
            for group in lib_groups {
                let name = self.str(group.name);
                for v in &self.variants[group.variants.clone()] {
                    if !active(v.coverage) {
                        continue;
                    }
                    exports.push(Export {
                        name,
                        version: v.label.map(|l| self.str(self.labels[l])),
                        kind: v.kind,
                        weak: v.weak,
                        default: v.default,
                        protected: v.protected,
                        storage: v.storage,
                    });
                }
            }
            libraries.insert(
                self.str(lib.name),
                Library {
                    soname: self.str(soname),
                    exports,
                },
            );
        }
        Ok(libraries)
    }
}

#[cfg(test)]
mod tests;
