//! Per-invocation ELF link evidence. Neither the map nor input paths belong in a BOM.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use cross_sysroot::{Target, inventory::LinkedInput};
use serde::{Deserialize, Serialize};

use crate::{env_vars, link};

#[derive(Default, Serialize, Deserialize)]
pub struct Evidence {
    pub inputs: BTreeMap<PathBuf, LinkedInput>,
    pub gaps: BTreeSet<String>,
}

pub fn digest(path: &Path) -> Result<String> {
    Ok(cross_sysroot::data::hex_sha256_file(path)?)
}

fn record(dir: &Path, target: &Target, sha256: &str) -> PathBuf {
    dir.join(format!("{}-{sha256}.json", target.triple))
}

pub fn read(dir: &Path, target: &Target, sha256: &str) -> Result<Evidence> {
    Ok(serde_json::from_slice(&fs::read(record(
        dir, target, sha256,
    ))?)?)
}

pub(crate) struct Capture {
    map: tempfile::TempPath,
    output: PathBuf,
    evidence: Evidence,
}

impl Capture {
    pub(crate) fn start(
        cmd: &mut Command,
        linker: &link::Linker,
        args: &[String],
    ) -> Result<Option<Self>> {
        let Some(dir) = std::env::var_os(env_vars::CARGO_PORTABLE_LINK_EVIDENCE) else {
            return Ok(None);
        };
        if link::is_relocatable(args) {
            return Ok(None);
        };
        ensure!(
            matches!(linker, link::Linker::RustLld),
            "--sbom requires rust-lld"
        );
        let mut output = None;
        let mut evidence = Evidence::default();
        for (arg, value) in link::options(args) {
            ensure!(
                !matches!(arg, "-M" | "--print-map" | "-print-map")
                    && !arg.starts_with("-Map")
                    && !arg.starts_with("--Map"),
                "--sbom cannot be combined with a user linker map"
            );
            if arg == "-o" || arg == "--output" {
                output = value.map(PathBuf::from);
                continue;
            }
            if link::is_script_or_response_option(arg, value)
                || (arg.trim_start_matches('-').starts_with("icf=") && !arg.ends_with("=none"))
            {
                evidence.gaps.insert(
                    "linker script, response file or folding may obscure input identity".into(),
                );
            }
        }
        let Some(output) = output else {
            return Ok(None);
        };
        let map = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
        cmd.arg("-Map").arg(&map);
        Ok(Some(Self {
            map,
            output,
            evidence,
        }))
    }

    pub(crate) fn finish(mut self, target: &Target) -> Result<()> {
        self.evidence.parse(&fs::read_to_string(&self.map)?)?;
        for (path, input) in &mut self.evidence.inputs {
            input.sha256 = digest(path)?;
        }
        let path = record(self.map.parent().unwrap(), target, &digest(&self.output)?);
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer(&mut tmp, &self.evidence)?;
        if let Err(err) = tmp.persist_noclobber(&path) {
            ensure!(
                fs::read(&path)? == serde_json::to_vec(&self.evidence)?,
                "conflicting link evidence for identical artifact: {err}"
            );
        }
        Ok(())
    }
}

impl Evidence {
    fn parse(&mut self, map: &str) -> Result<()> {
        let mut lines = map.lines();
        ensure!(
            lines
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .eq(["VMA", "LMA", "Size", "Align", "Out", "In", "Symbol"]),
            "unrecognized rust-lld ELF map"
        );
        let mut inputs = BTreeMap::<&str, BTreeMap<String, BTreeSet<String>>>::new();
        for line in lines {
            // LLD indents input sections by eight more columns than outputs,
            // and symbols by another eight. Paths may themselves contain spaces.
            let Some((input, section)) = line.strip_suffix(')').and_then(|s| s.rsplit_once(":("))
            else {
                continue;
            };
            let mut row = input;
            let mut size = 0;
            for n in 0..4 {
                let field_start = row.trim_start();
                let (field, rest) =
                    field_start.split_at(field_start.find(' ').context("invalid ELF map row")?);
                if n == 2 {
                    size = u64::from_str_radix(field, 16)?;
                }
                row = rest;
            }
            let Some(name) = row.strip_prefix("         ") else {
                continue;
            };
            if name.starts_with(' ') || name == "<internal>" || size == 0 {
                continue;
            }
            if name.ends_with("lto.tmp") {
                self.gaps
                    .insert("link-time optimization obscures input identity".into());
            }
            // LLD keeps debug sections for functions it discards. They also
            // repeat in every same-named member, obscuring its unique sections.
            if section.starts_with(".debug_") {
                continue;
            }
            if let Some((archive, member)) =
                name.strip_suffix(')').and_then(|s| s.rsplit_once(".a("))
            {
                // LLD prints individual unwind records as .eh_frame+0xNN.
                let section = if section.starts_with(".eh_frame+0x") {
                    ".eh_frame"
                } else {
                    section
                };
                inputs
                    .entry(&name[..archive.len() + 2])
                    .or_default()
                    .entry(member.to_owned())
                    .or_default()
                    .insert(section.to_owned());
            } else if name.ends_with(".o") {
                inputs.entry(name).or_default();
            }
        }
        for (path, members) in inputs {
            let Ok(path) = fs::canonicalize(path) else {
                self.gaps.insert("unresolved native linker input".into());
                continue;
            };
            let input = self.inputs.entry(path).or_default();
            for (name, sections) in members {
                input.members.entry(name).or_default().extend(sections);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nonempty_sections_other_than_debug_information_count() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("my runtime.a");
        fs::write(&archive, [])?;
        let a = archive.display();
        let mut evidence = Evidence::default();
        evidence.parse(&format!(
            "VMA LMA Size Align Out In Symbol\n\
            10 10 a 4 .text\n\
            10 10 a 4         {a}(used.o):(.text)\n\
            20 20 8 8         {a}(used.o):(.eh_frame+0x18)\n\
            0 0 8 1         {a}(used.o):(.debug_info)\n\
            8 8 8 1         {a}(discarded.o):(.debug_info)\n\
            0 0 8 1         {a}.o:(.debug_line)\n\
            10 10 a 4                 {a}(symbol.o):(.text)\n\
            1a 1a 0 1         {a}(zero.o):(.data)\n\
            1a 1a 1 1         <internal>:(.data)\n"
        ))?;
        assert!(evidence.gaps.is_empty());
        assert_eq!(evidence.inputs.len(), 1);
        assert_eq!(
            evidence.inputs[&archive.canonicalize()?].members,
            BTreeMap::from([(
                "used.o".into(),
                BTreeSet::from([".text".into(), ".eh_frame".into()])
            )])
        );
        assert!(evidence.parse("Address Size Align Out In Symbol").is_err());
        Ok(())
    }
}
