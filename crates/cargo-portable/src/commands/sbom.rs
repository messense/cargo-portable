//! CycloneDX runtime inventory and linked artifact export.

pub(crate) mod artifact;

use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::{Result, ensure};
use cargo_portable::Target;
use cargo_portable::cross_sysroot::{
    data::{hex_sha256, is_hex_len},
    inventory::{self, Inventory, Role, Source},
};
use serde_json::{Value, json};

use crate::cargo_config::CargoConfig;

pub(crate) fn run(target: &Target, strict: bool, config: &CargoConfig) -> Result<ExitCode> {
    let probe = config.probe_toolchain()?;
    let report = inventory::collect(&probe, target)?;
    ensure!(
        report.prepared && !report.materials.is_empty(),
        "no prepared runtime for {target}; run `cargo portable prepare --target {target}` with the same toolchain and cache"
    );
    if strict && !report.gaps.is_empty() {
        for gap in &report.gaps {
            eprintln!("inventory gap: {gap}");
        }
        anyhow::bail!(
            "incomplete runtime inventory for {target}; run `cargo portable prepare --compiler-rt --target {target}` online and review any remaining gaps"
        );
    }
    let mut output = serde_json::to_vec(&document(&report, target, None)?)?;
    output.push(b'\n');
    eprintln!(
        "runtime candidates only, not linked inputs; inventory gaps: {}",
        report.gaps.len()
    );
    io::stdout().lock().write_all(&output)?;
    Ok(ExitCode::SUCCESS)
}

const GAP: &str = "gap";

fn property_name(name: &str) -> String {
    format!("cargo-portable:{name}")
}

fn property(name: &str, value: impl serde::Serialize) -> Value {
    json!({"name": property_name(name), "value": value})
}

fn document(
    report: &Inventory,
    target: &Target,
    artifact: Option<(&std::path::Path, &str)>,
) -> Result<Value> {
    let (coverage, phase) = if artifact.is_some() {
        ("linked-runtime-sections", "build")
    } else {
        ("runtime-candidates", "pre-build")
    };
    let mut properties = vec![
        property("coverage", coverage),
        property("target", &report.target),
        property("target_spec", target.spec()),
        property("generator", report.generator),
        property("rust_release", &report.rust_release),
    ];
    for (key, value) in [
        ("glibc_floor", &report.glibc_floor),
        ("rust_commit", &report.rust_commit),
        ("rustc_llvm_version", &report.rustc_llvm_version),
        ("musl_version", &report.musl_version),
    ] {
        if let Some(value) = value {
            properties.push(property(key, value));
        }
    }
    if let Some(dist) = &report.rust_std {
        properties.push(property("rust_std_archive_sha256", &dist.archive_sha256));
        properties.push(property("rust_std_llvm_revision", &dist.llvm_revision));
    }
    if let Some(dist) = &report.rust_src {
        properties.push(property("rust_src_archive_sha256", &dist.archive_sha256));
        properties.push(property("rust_src_llvm_revision", &dist.llvm_revision));
    }
    properties.extend(report.gaps.iter().map(|gap| property(GAP, gap)));
    let mut components = Vec::new();
    for (path, file) in &report.materials {
        let mut item = component(
            report,
            path,
            file.role,
            &file.sha256,
            file.source.as_ref(),
            None,
        )?;
        if !file.members.is_empty() {
            let mut members = Vec::new();
            for member in &file.members {
                members.push(component(
                    report,
                    path,
                    file.role,
                    &member.sha256,
                    member.source.as_ref().or(file.source.as_ref()),
                    Some((member.ordinal, &member.name)),
                )?);
            }
            item["components"] = Value::Array(members);
        }
        components.push(item);
    }
    let mut metadata = json!({"lifecycles": [{"phase": phase}], "properties": properties});
    if let Some((path, hash)) = artifact {
        metadata["component"] = json!({"type":"file", "name":path.file_name().unwrap().to_string_lossy(), "hashes":[{"alg":"SHA-256","content":hash}]});
    }
    Ok(json!({
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": metadata,
        "components": components,
    }))
}

fn component(
    report: &Inventory,
    path: &str,
    role: Role,
    digest: &str,
    source: Option<&Source>,
    member: Option<(usize, &str)>,
) -> Result<Value> {
    ensure!(is_hex_len(digest, 64), "invalid SHA-256 for {path}");
    let mut properties = vec![property("role", role)];
    let (name, identity) = match member {
        Some((ordinal, name)) => {
            properties.push(property("ordinal", ordinal.to_string()));
            (name, json!([path, ordinal, name]))
        }
        None => (path, json!([path])),
    };
    let key = serde_json::to_vec(&(&report.target, &report.glibc_floor, identity, digest))?;
    let mut item = json!({
        "type": "file", "name": name, "bom-ref": format!("file-{}", hex_sha256(&key)),
        "hashes": [{"alg": "SHA-256", "content": digest}],
    });
    if role == Role::LinkStub {
        item["scope"] = json!("excluded");
    }
    if let Some(src) = source {
        properties.push(property("component", src.component));
        properties.push(property("basis", &src.basis));
        for (key, value) in [
            ("path", src.path.as_deref()),
            ("version", src.version.as_deref()),
            ("upstream_revision", src.upstream_revision),
            ("upstream_url", src.upstream_url.as_deref()),
            ("archive_sha256", src.archive_sha256),
        ] {
            if let Some(value) = value {
                properties.push(property(key, value));
            }
        }
        if let Some(expression) = src.declared_license {
            item["licenses"] = json!([{"expression": expression}]);
        }
    }
    item["properties"] = Value::Array(properties);
    Ok(item)
}
