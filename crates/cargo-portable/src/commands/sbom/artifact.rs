//! Match Cargo images to individual links, never by output name or timestamp.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use cargo_portable::cross_sysroot::{data::hex_sha256, inventory};
use cargo_portable::{Target, Toolchain, link_evidence};
use serde_json::{Value, json};

use super::{GAP, document, property, property_name};
use crate::{atomic_file, build};

const CHECKSUM: &str = "report_sha256";

fn checksum(bom: &Value) -> Result<Value> {
    Ok(property(CHECKSUM, hex_sha256(&serde_json::to_vec(bom)?)))
}

fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".cdx.json");
    name.into()
}

pub(crate) fn write(
    tc: &Toolchain,
    targets: &[Target],
    artifacts: &build::Artifacts,
    dir: &Path,
) -> Result<()> {
    let probe = tc.into();
    let mut found = false;
    for (path, triple) in &artifacts.images {
        let Some(target) = targets.iter().find(|t| t.triple == *triple) else {
            continue;
        };
        found = true;
        let hash = link_evidence::digest(path)?;
        if artifacts.fresh.contains(path) {
            checked(path, &hash, Some(target), false).context("Cargo reused an artifact without matching evidence; rebuild with --sbom in a new --target-dir")?;
            continue;
        }
        let evidence = link_evidence::read(dir, target, &hash).with_context(|| {
            format!(
                "no matching rust-lld evidence for {}; rebuild with --sbom without post-processing",
                path.display()
            )
        })?;
        let mut report = inventory::collect(&probe, target)?.linked(evidence.inputs)?;
        report.gaps.extend(evidence.gaps);
        let mut bom = document(&report, target, Some((path, &hash)))?;
        // Detect accidental edits to the sidecar. This is not a signature.
        let checksum = checksum(&bom)?;
        bom["metadata"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(checksum);
        let mut bytes = serde_json::to_vec(&bom)?;
        bytes.push(b'\n');
        let dest = sidecar(path);
        atomic_file::write_if_changed(&dest, &bytes, false)?;
        eprintln!(
            "{}: {} runtime inventory gap(s)",
            dest.display(),
            report.gaps.len()
        );
    }
    ensure!(
        found,
        "--sbom: Cargo reported no target executable or shared library"
    );
    Ok(())
}

fn checked(path: &Path, hash: &str, target: Option<&Target>, strict: bool) -> Result<Vec<u8>> {
    let bytes =
        fs::read(sidecar(path)).context("missing .cdx.json; use cargo portable build --sbom")?;
    let mut bom: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        bom["metadata"]["component"]["hashes"][0] == json!({"alg":"SHA-256","content":hash}),
        "artifact SHA-256 mismatch"
    );
    let props = bom
        .pointer_mut("/metadata/properties")
        .and_then(Value::as_array_mut)
        .context("missing evidence checksum")?;
    // The writer appends one checksum. Reject reordered or ambiguous evidence.
    let name = property_name(CHECKSUM);
    let index = props
        .iter()
        .position(|p| p["name"] == name)
        .context("missing evidence checksum")?;
    ensure!(
        index + 1 == props.len(),
        "expected a single final evidence checksum"
    );
    let recorded = props.remove(index);
    ensure!(
        recorded == checksum(&bom)?,
        "artifact report SHA-256 mismatch"
    );
    let props = bom["metadata"]["properties"].as_array().unwrap();
    ensure!(
        props.contains(&property("coverage", "linked-runtime-sections")),
        "not a linked runtime report"
    );
    if let Some(target) = target {
        ensure!(
            props.contains(&property("target_spec", target.spec())),
            "artifact target mismatch"
        );
    }
    if strict {
        let mut incomplete = false;
        let name = property_name(GAP);
        for gap in props.iter().filter(|p| p["name"] == name) {
            eprintln!("inventory gap: {}", gap["value"]);
            incomplete = true;
        }
        ensure!(!incomplete, "incomplete linked runtime inventory");
    }
    Ok(bytes)
}

pub(crate) fn export(path: &Path, strict: bool) -> Result<ExitCode> {
    let bytes = checked(path, &link_evidence::digest(path)?, None, strict)?;
    io::stdout().lock().write_all(&bytes)?;
    Ok(ExitCode::SUCCESS)
}
