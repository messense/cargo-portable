//! Decode the global tables once, then validate each library's assignments.

use super::*;

// Bound expanded records and bitmap work independently of the zlib limit.
struct Budget(usize);

impl Budget {
    fn charge(&mut self, count: usize, cost: usize) -> Result<()> {
        self.0 = self
            .0
            .checked_sub(count.saturating_mul(cost))
            .context("CABI resource limit")?;
        Ok(())
    }
}

fn presence(map: &[u8], width: usize) -> impl Iterator<Item = bool> {
    map.chunks_exact(width)
        .rev()
        .map(|row| row.iter().any(|&b| b != 0))
}

fn subset(map: &[u8], allowed: &[u8]) -> bool {
    map.iter().zip(allowed).all(|(a, b)| a & !b == 0)
}

fn insert(union: &mut [u8], map: &[u8]) -> Result<()> {
    for (a, b) in union.iter_mut().zip(map) {
        ensure!(*a & b == 0, "overlapping CABI definitions");
        *a |= b;
    }
    Ok(())
}

impl Reader<'_> {
    fn coverage(&mut self, header: &Header<'_>) -> Result<Vec<u8>> {
        let count = self.index()?;
        let width = header.releases.len().div_ceil(8);
        let len = header.support.len();
        let wire = self.take(count.checked_mul(len).context("CABI coverage overflow")?)?;
        let mut maps = vec![0; wire.len()];
        let mut prev: Option<&[u8]> = None;
        for (id, map) in maps.chunks_exact_mut(len).enumerate() {
            for (t, row) in map.chunks_exact_mut(width).enumerate() {
                let start = (t * count + id) * width;
                row.copy_from_slice(&wire[start..start + width]);
            }
            ensure!(
                map.iter().any(|&b| b != 0) && subset(map, header.support),
                "invalid CABI coverage"
            );
            if let Some(p) = prev {
                ensure!(
                    presence(p, width)
                        .cmp(presence(map, width))
                        .then_with(|| p.cmp(map))
                        .is_lt(),
                    "unordered CABI coverage"
                );
            }
            prev = Some(map);
        }
        Ok(maps)
    }

    fn chain(
        &mut self,
        variants: &mut Vec<VariantRecord>,
        labels: &mut [bool],
        masks: &mut [bool],
        budget: &mut Budget,
    ) -> Result<Range<usize>> {
        let start = variants.len();
        let mut previous = None;
        loop {
            budget.charge(1, 128)?;
            let flags = self.take(1)?[0];
            let coverage = self.index()?;
            *masks
                .get_mut(coverage)
                .context("invalid CABI coverage ID")? = true;
            let label = if flags & 0x40 != 0 {
                let id = self.index()?;
                *labels.get_mut(id).context("invalid CABI label ID")? = true;
                Some(id)
            } else {
                None
            };
            let default = flags & 8 != 0;
            ensure!(!default || label.is_some(), "unversioned CABI default");
            let size = if flags & 3 == 0 { 0 } else { self.number()? };
            let kind = match flags & 3 {
                0 => Kind::Function,
                1 => Kind::Object(size),
                2 => Kind::Tls(size),
                _ => anyhow::bail!("reserved CABI kind"),
            };
            let storage = if flags & 0x20 != 0 {
                ensure!(size > 0, "invalid shared CABI size");
                Some(self.index()?)
            } else {
                None
            };
            let key = (label, flags & 0x7f, size, storage);
            ensure!(previous.is_none_or(|p| p < key), "unordered CABI variant");
            previous = Some(key);
            variants.push(VariantRecord {
                coverage,
                label,
                kind,
                weak: flags & 4 != 0,
                default,
                protected: flags & 16 != 0,
                storage,
            });
            if flags & 0x80 == 0 {
                return Ok(start..variants.len());
            }
        }
    }
}

// Definitions arrive in key order. The first key must cover every later
// member with the same kind and size. Its own variants are already disjoint.
struct Storage {
    minimum: (usize, Option<usize>),
    allowed: BTreeMap<Kind, Vec<u8>>,
    unmatched: Vec<u8>,
}

fn member(
    groups: &mut Vec<Storage>,
    id: usize,
    key: (usize, Option<usize>),
    kind: Kind,
    mask: &[u8],
) -> Result<()> {
    if id == groups.len() {
        ensure!(
            groups.last().is_none_or(|g| g.minimum < key),
            "duplicate CABI storage minimum"
        );
        groups.push(Storage {
            minimum: key,
            allowed: BTreeMap::new(),
            unmatched: vec![0; mask.len()],
        });
    }
    let group = groups.get_mut(id).context("non-dense CABI storage ID")?;
    if group.minimum == key {
        insert(&mut group.unmatched, mask)?;
        insert(
            group
                .allowed
                .entry(kind)
                .or_insert_with(|| vec![0; mask.len()]),
            mask,
        )?;
    } else {
        ensure!(
            group
                .allowed
                .get(&kind)
                .is_some_and(|allowed| subset(mask, allowed)),
            "inconsistent CABI storage"
        );
        for (a, b) in group.unmatched.iter_mut().zip(mask) {
            *a &= !b;
        }
    }
    Ok(())
}

impl<'a> Database<'a> {
    pub(super) fn parse(header: Header<'a>, body: &[u8]) -> Result<Self> {
        let mut r = Reader(Bytes(body));
        let mut budget = Budget(64 * 1024 * 1024);
        let mut arena = Vec::new();
        let mut labels = Vec::new();
        let mut prev = None;
        let count = r.index()?;
        budget.charge(count, 32)?;
        for _ in 0..count {
            labels.push(r.front_string(&mut arena, &mut prev, is_ident)?);
        }
        let map_len = header.support.len();
        let coverage = r.coverage(&header)?;
        let mut masks = vec![false; coverage.len() / map_len];
        let mut libs = Vec::new();
        let mut groups = Vec::new();
        let mut prev_lib = None;
        for _ in 0..r.index()? {
            budget.charge(1, 128)?;
            let name = r.front_string(&mut arena, &mut prev_lib, is_ident)?;
            let mut sonames = Vec::new();
            let mut prev_sn = None;
            let n = r.index()?;
            ensure!(n != 0, "empty CABI library sonames");
            budget.charge(n, 64 + map_len)?;
            for _ in 0..n {
                let sn = r.front_string(&mut arena, &mut prev_sn, is_soname)?;
                let cid = r.index()?;
                *masks.get_mut(cid).context("invalid CABI coverage ID")? = true;
                sonames.push((sn, cid));
            }
            let start = groups.len();
            let count = r.index()?;
            budget.charge(count, 64)?;
            let mut prefixes = Reader(r.0);
            for _ in 0..count {
                r.index()?;
            }
            let mut prev_sym = None;
            for _ in 0..count {
                let suffix = r.0.read_string().ok().context("unterminated CABI symbol")?;
                let name = Reader::append(
                    &mut arena,
                    &mut prev_sym,
                    is_ident,
                    prefixes.index()?,
                    suffix,
                )?;
                groups.push(GroupRecord {
                    name,
                    variants: 0..0,
                });
            }
            libs.push(LibRecord {
                name,
                sonames,
                groups: start..groups.len(),
            });
        }
        let mut used_labels = vec![false; labels.len()];
        let mut variants = Vec::new();
        let mut chains = Vec::new();
        let mut previous = &[][..];
        for _ in 0..r.index()? {
            let before = r.0.0;
            let range = r.chain(&mut variants, &mut used_labels, &mut masks, &mut budget)?;
            let bytes = &before[..before.len() - r.0.len()];
            ensure!(previous < bytes, "unordered CABI chains");
            previous = bytes;
            chains.push((range, false));
        }
        for group in &mut groups {
            let (range, used) = chains
                .get_mut(r.index()?)
                .context("invalid CABI chain ID")?;
            budget.charge(range.len(), 256 + 2 * map_len)?;
            group.variants = range.clone();
            *used = true;
        }
        ensure!(r.0.is_empty(), "trailing CABI body data");
        ensure!(
            chains.iter().all(|c| c.1)
                && used_labels.iter().all(|&b| b)
                && masks.iter().all(|&b| b),
            "unused CABI table entry"
        );
        let db = Self {
            header,
            strings: String::from_utf8(arena)?,
            labels,
            coverage,
            map_len,
            libs,
            groups,
            variants,
        };
        db.validate()?;
        Ok(db)
    }

    fn validate(&self) -> Result<()> {
        let mask = |id: usize| &self.coverage[id * self.map_len..(id + 1) * self.map_len];
        let mut library = vec![0; self.map_len];
        let mut plain = vec![0; self.map_len];
        let mut definition = vec![0; self.map_len];
        for lib in &self.libs {
            library.fill(0);
            for &(_, cid) in &lib.sonames {
                insert(&mut library, mask(cid))?;
            }
            let mut storage = Vec::new();
            for i in lib.groups.clone() {
                plain.fill(0);
                let mut label = None;
                for v in &self.variants[self.groups[i].variants.clone()] {
                    let cells = mask(v.coverage);
                    ensure!(subset(cells, &library), "CABI exports for absent library");
                    if label != Some(v.label) {
                        definition.fill(0);
                        label = Some(v.label);
                    }
                    insert(&mut definition, cells)?;
                    if v.label.is_none() || v.default {
                        insert(&mut plain, cells)?;
                    }
                    if let Some(id) = v.storage {
                        member(&mut storage, id, (i, v.label), v.kind, cells)?;
                    }
                }
            }
            ensure!(
                storage.iter().all(|g| g.unmatched.iter().all(|&b| b == 0)),
                "singleton CABI storage"
            );
        }
        Ok(())
    }
}
