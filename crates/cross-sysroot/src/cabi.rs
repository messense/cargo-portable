//! Private CABI v2 snapshot reader. The family resolves aliases and release
//! policy before lookup. Only a sysroot cache miss needs to inflate the body.

mod asm;
pub(crate) use asm::{stub_asm, version_script};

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
    pub alias: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Library<'a> {
    pub soname: &'a str,
    pub exports: Vec<Export<'a>>,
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
    alias: Option<usize>,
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
        for row in support.chunks_exact(r_width) {
            ensure!(
                row[r_width - 1] <= u8::MAX >> padding,
                "invalid CABI release bits"
            );
        }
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
    fn parse(header: Header<'a>, body: &[u8]) -> Result<Self> {
        let mut r = Reader(Bytes(body));
        let mut arena = Vec::new();

        let mut labels = Vec::new();
        let mut prev = None;
        for _ in 0..r.index()? {
            labels.push(r.front_string(&mut arena, &mut prev, is_ident)?);
        }

        let map_len = header.support.len();
        let cov_count = r.index()?;
        let mut coverage = Vec::new();
        for _ in 0..cov_count {
            let map = r.take(map_len)?;
            ensure!(
                map.iter().any(|&b| b != 0)
                    && map.iter().zip(header.support).all(|(m, s)| m & !s == 0),
                "invalid CABI coverage"
            );
            coverage.extend_from_slice(map);
        }
        let mut ref_counts = vec![0usize; cov_count];
        let mask_of = |cid: usize, counts: &mut [usize]| -> Result<&[u8]> {
            let count = counts.get_mut(cid).context("invalid CABI coverage ID")?;
            *count += 1;
            Ok(&coverage[cid * map_len..(cid + 1) * map_len])
        };

        let mut libs = Vec::new();
        let mut groups = Vec::new();
        let mut variants = Vec::new();
        let mut lib_mask = vec![0u8; map_len];
        let mut label_mask = vec![0u8; map_len];
        let mut plain_mask = vec![0u8; map_len];
        let mut target_mask = vec![0u8; map_len];

        let mut prev_lib = None;
        for _ in 0..r.index()? {
            let lib_name = r.front_string(&mut arena, &mut prev_lib, is_ident)?;
            let sn_count = r.index()?;
            ensure!(sn_count != 0, "empty CABI library sonames");
            lib_mask.fill(0);
            let mut sonames = Vec::new();
            let mut prev_sn = None;
            for _ in 0..sn_count {
                let sn = r.front_string(&mut arena, &mut prev_sn, is_soname)?;
                let cid = r.index()?;
                let mask = mask_of(cid, &mut ref_counts)?;
                ensure!(
                    lib_mask.iter().zip(mask).all(|(a, b)| a & b == 0),
                    "conflicting CABI sonames"
                );
                for (a, b) in lib_mask.iter_mut().zip(mask) {
                    *a |= b;
                }
                sonames.push((sn, cid));
            }

            let group_count = r.index()?;
            let groups_start = groups.len();
            let mut prev_sym = None;
            for g_idx in 0..group_count {
                let sym_name = r.front_string(&mut arena, &mut prev_sym, is_ident)?;
                let variants_start = variants.len();
                plain_mask.fill(0);
                let mut prev_key = None;
                let mut cur_label: Option<Option<usize>> = None;
                loop {
                    let flags = r.take(1)?[0];
                    let more = flags & 0x80 != 0;
                    let versioned = flags & 0x40 != 0;
                    let has_alias = flags & 0x20 != 0;
                    let protected = flags & 0x10 != 0;
                    let default = flags & 0x08 != 0;
                    let weak = flags & 0x04 != 0;
                    let kind_code = flags & 0x03;
                    ensure!(
                        kind_code != 3 && (!default || versioned) && (!has_alias || kind_code != 0),
                        "invalid CABI flags"
                    );
                    let cid = r.index()?;
                    let mask = mask_of(cid, &mut ref_counts)?;
                    ensure!(
                        mask.iter().zip(&lib_mask).all(|(m, l)| m & !l == 0),
                        "CABI exports for absent library"
                    );
                    let label = if versioned {
                        let l = r.index()?;
                        ensure!(l < labels.len(), "invalid CABI label ID");
                        Some(l)
                    } else {
                        None
                    };
                    let size = if kind_code == 0 { 0 } else { r.number()? };
                    let kind = match kind_code {
                        0 => Kind::Function,
                        1 => Kind::Object(size),
                        2 => Kind::Tls(size),
                        _ => unreachable!(),
                    };
                    let alias = if has_alias {
                        let a = r.index()?;
                        ensure!(a < group_count && a != g_idx, "invalid CABI alias ID");
                        Some(a)
                    } else {
                        None
                    };
                    let key = (label, flags & 0x7f, size, alias);
                    ensure!(prev_key.is_none_or(|p| p < key), "unordered CABI variant");
                    prev_key = Some(key);

                    if cur_label != Some(label) {
                        cur_label = Some(label);
                        label_mask.fill(0);
                    }
                    ensure!(
                        label_mask.iter().zip(mask).all(|(a, b)| a & b == 0),
                        "duplicate CABI definition"
                    );
                    for (a, b) in label_mask.iter_mut().zip(mask) {
                        *a |= b;
                    }
                    if !versioned || default {
                        ensure!(
                            plain_mask.iter().zip(mask).all(|(a, b)| a & b == 0),
                            "conflicting CABI defaults"
                        );
                        for (a, b) in plain_mask.iter_mut().zip(mask) {
                            *a |= b;
                        }
                    }

                    variants.push(VariantRecord {
                        coverage: cid,
                        label,
                        kind,
                        weak,
                        default,
                        protected,
                        alias,
                    });
                    if !more {
                        break;
                    }
                }
                groups.push(GroupRecord {
                    name: sym_name,
                    variants: variants_start..variants.len(),
                });
            }

            // Every aliased data/TLS export must resolve in every active cell to
            // a concrete non-aliased definition of the same kind and byte size.
            let lib_groups = &groups[groups_start..];
            for group in lib_groups {
                for v in &variants[group.variants.clone()] {
                    let Some(target_idx) = v.alias else {
                        continue;
                    };
                    target_mask.fill(0);
                    for tv in &variants[lib_groups[target_idx].variants.clone()] {
                        if tv.alias.is_none() && tv.kind == v.kind {
                            let t_cov =
                                &coverage[tv.coverage * map_len..(tv.coverage + 1) * map_len];
                            for (a, b) in target_mask.iter_mut().zip(t_cov) {
                                *a |= b;
                            }
                        }
                    }
                    let v_cov = &coverage[v.coverage * map_len..(v.coverage + 1) * map_len];
                    ensure!(
                        v_cov.iter().zip(&target_mask).all(|(m, t)| m & !t == 0),
                        "missing CABI alias target"
                    );
                }
            }

            libs.push(LibRecord {
                name: lib_name,
                sonames,
                groups: groups_start..groups.len(),
            });
        }
        ensure!(r.0.is_empty(), "trailing CABI body data");

        // The encoder interns bitmaps by (ref_count DESC, little_endian_int ASC).
        for (i, &count) in ref_counts.iter().enumerate() {
            ensure!(count != 0, "unused CABI coverage");
            if i > 0 {
                let prev_map = &coverage[(i - 1) * map_len..i * map_len];
                let cur_map = &coverage[i * map_len..(i + 1) * map_len];
                ensure!(
                    ref_counts[i - 1] > count
                        || (ref_counts[i - 1] == count
                            && prev_map.iter().rev().cmp(cur_map.iter().rev()).is_lt()),
                    "unordered CABI coverage"
                );
            }
        }

        Ok(Self {
            header,
            strings: String::from_utf8(arena)?,
            labels,
            coverage,
            map_len,
            libs,
            groups,
            variants,
        })
    }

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
                        alias: v.alias.map(|a| self.str(lib_groups[a].name)),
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
