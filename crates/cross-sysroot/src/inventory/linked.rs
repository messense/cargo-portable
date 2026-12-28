//! Resolve measured link inputs without depending on a linker or SBOM format.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{Context, Result, ensure};
use object::{Object, ObjectSection};
use serde::{Deserialize, Serialize};

use super::{Inventory, Member, OPTIONAL_BUILTINS, Role, UNVERIFIED_BUILTINS, ar, fs, hex_sha256};

#[derive(Default, Serialize, Deserialize)]
pub struct LinkedInput {
    pub sha256: String,
    /// Archive member basename to contributing input section names.
    pub members: BTreeMap<String, BTreeSet<String>>,
}

// If any sibling is unreadable we cannot rule it out as a second owner.
fn section_owners<'a>(
    archive: &'a [(String, Vec<u8>)],
    ordinals: &[usize],
) -> Option<BTreeMap<&'a str, BTreeSet<usize>>> {
    let mut owners = BTreeMap::<_, BTreeSet<_>>::new();
    for &ordinal in ordinals {
        let obj = object::File::parse(archive[ordinal].1.as_slice()).ok()?;
        if obj.format() != object::BinaryFormat::Elf {
            return None;
        }
        for section in obj.sections().filter(|s| s.size() != 0) {
            owners
                .entry(section.name().ok()?)
                .or_default()
                .insert(ordinal);
        }
    }
    Some(owners)
}

impl Inventory {
    /// Select contributing files by canonical path and digest. For duplicate
    /// names, each uniquely attributable section proves one member ordinal.
    pub fn linked(mut self, mut inputs: BTreeMap<PathBuf, LinkedInput>) -> Result<Self> {
        ensure!(
            self.prepared,
            "no verified runtime inventory for {}",
            self.target
        );
        if !inputs.keys().any(|p| p.ends_with("libcompiler_rt.a")) {
            self.gaps.remove(OPTIONAL_BUILTINS);
            self.gaps.remove(UNVERIFIED_BUILTINS);
        }
        for (key, mut file) in std::mem::take(&mut self.materials) {
            if file.role == Role::LinkStub {
                continue;
            }
            let path = self
                .paths
                .get(&key)
                .context("missing inventory path")?
                .canonicalize()?;
            let Some(hit) = inputs.remove(&path) else {
                continue;
            };
            ensure!(
                hit.sha256 == file.sha256,
                "runtime changed after link: {key}"
            );
            if !hit.members.is_empty() {
                let bytes = fs::read(path)?;
                ensure!(
                    hex_sha256(&bytes) == file.sha256,
                    "archive changed after link: {key}"
                );
                let archive = ar::parse(&bytes)?;
                let mut candidates = BTreeMap::<&str, Vec<usize>>::new();
                for (ordinal, (name, _)) in archive.iter().enumerate() {
                    if hit.members.contains_key(name) {
                        candidates.entry(name).or_default().push(ordinal);
                    }
                }
                let mut selected = BTreeSet::new();
                for (name, sections) in hit.members {
                    let ordinals = candidates.remove(name.as_str()).unwrap_or_default();
                    if let [ordinal] = ordinals.as_slice() {
                        selected.insert(*ordinal);
                        continue;
                    }
                    let owners = section_owners(&archive, &ordinals).unwrap_or_default();
                    let mut unresolved = sections.is_empty();
                    for section in sections {
                        if let Some(ids) = owners.get(section.as_str())
                            && ids.len() == 1
                        {
                            selected.extend(ids);
                        } else {
                            unresolved = true;
                        }
                    }
                    if unresolved {
                        self.gaps.insert(format!(
                            "ambiguous or missing archive member: {key}({name})"
                        ));
                    }
                }
                if file.members.is_empty() {
                    for ordinal in selected {
                        let (name, data) = &archive[ordinal];
                        file.members.push(Member {
                            ordinal,
                            name: name.clone(),
                            sha256: hex_sha256(data),
                            source: None,
                        });
                    }
                } else {
                    file.members.retain(|m| selected.contains(&m.ordinal));
                }
            } else if path.extension().is_some_and(|ext| ext == "a") {
                file.members.clear();
                self.gaps
                    .insert(format!("missing archive member evidence: {key}"));
            }
            self.materials.insert(key, file);
        }
        for path in inputs.keys() {
            if path.ends_with("libcompiler_rt.a")
                || self
                    .paths
                    .values()
                    .any(|p| p.file_name() == path.file_name())
            {
                self.gaps
                    .insert("runtime input outside the verified inventory".into());
            }
        }
        self.paths.retain(|k, _| self.materials.contains_key(k));
        let linked = |(key, ordinal): &(String, Option<usize>)| {
            self.materials.get(key).is_some_and(|file| {
                ordinal.is_none_or(|n| file.members.iter().any(|m| m.ordinal == n))
            })
        };
        self.gap_inputs.retain(|gap, inputs| {
            let keep = inputs.iter().any(linked);
            if !keep {
                self.gaps.remove(gap);
            }
            keep
        });
        if self.materials.is_empty() {
            self.gaps.insert("no verified runtime contributions".into());
        }
        Ok(self)
    }
}
