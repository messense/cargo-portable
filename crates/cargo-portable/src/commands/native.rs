//! The solver is only linked for explicit lock updates. Cargo builds consume
//! exact pins from the workspace root, never live channel metadata.
use crate::cargo_config::CargoConfig;
use anyhow::{Context, Result, ensure};
use cargo_portable::{Target, env_vars, target_env_keys};
use cross_sysroot::native::{self, Package};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(feature = "native-lock")]
mod solve;

const TARGET: &str = "aarch64-unknown-linux-gnu";
const VIRTUAL: [&str; 4] = [
    "__glibc=2.17=0",
    "__linux=5.10=0",
    "__unix=0=0",
    "__archspec=1=aarch64",
];

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Request {
    packages: Vec<String>,
    #[serde(rename = "pkg-config")]
    modules: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    version: u32,
    target: String,
    virtual_packages: Vec<String>,
    request: Request,
    packages: Vec<Package>,
}

fn request(metadata: &Value, target: &Target) -> Result<Request> {
    ensure!(
        target.spec() == "aarch64-unknown-linux-gnu.2.17",
        "native locks currently support only {TARGET} with glibc 2.17"
    );
    let table = metadata
        .as_object()
        .context("expected workspace.metadata.portable.native")?;
    let mut matches = table
        .iter()
        .filter(|(key, _)| *key == TARGET || **key == target.spec());
    let (_, value) = matches
        .next()
        .context("missing native request for aarch64-unknown-linux-gnu")?;
    ensure!(
        matches.next().is_none(),
        "duplicate native target with and without glibc suffix"
    );
    let req: Request = serde_json::from_value(value.clone())
        .context("invalid workspace.metadata.portable.native request")?;
    ensure!(
        !req.packages.is_empty()
            && !req.modules.is_empty()
            && req
                .modules
                .iter()
                .all(|m| !m.trim().is_empty() && !m.trim().starts_with('-')),
        "expected packages and pkg-config module names"
    );
    Ok(req)
}

#[cfg(feature = "native-lock")]
pub(crate) fn lock(target: &Target, manifest: Option<&Path>) -> Result<()> {
    let project = super::cargo::project_metadata(manifest, None, &[])?;
    let request = request(&project.metadata["portable"]["native"], target)?;
    let path = project.workspace_root.join("Portable.lock");
    let packages = solve::resolve(&request)?;
    let lock = Lock {
        version: 1,
        target: target.spec(),
        virtual_packages: VIRTUAL.map(String::from).into(),
        request,
        packages,
    };
    let mut bytes = serde_json::to_vec_pretty(&lock)?;
    bytes.push(b'\n');
    crate::atomic_file::write_if_changed(&path, &bytes, false)?;
    eprintln!(
        "Locked {} native packages in {}",
        lock.packages.len(),
        path.display()
    );
    Ok(())
}

pub(crate) fn requested(metadata: &Value, target: &Target) -> bool {
    metadata.get(&target.triple).is_some() || metadata.get(target.spec()).is_some()
}

// Doctor checks the same declaration and lock as builds, without preparing
// a prefix or downloading anything.
pub(crate) fn check_lock(metadata: &Value, target: &Target, workspace: &Path) -> Result<()> {
    read_lock(workspace, target, request(metadata, target)?)?;
    Ok(())
}

fn read_lock(workspace: &Path, target: &Target, req: Request) -> Result<Lock> {
    let path = workspace.join("Portable.lock");
    let hint = format!("run `cargo portable native lock --target {TARGET}`");
    let bytes =
        fs::read(&path).with_context(|| format!("cannot read {}; {hint}", path.display()))?;
    let lock: Lock =
        serde_json::from_slice(&bytes).with_context(|| format!("invalid Portable.lock; {hint}"))?;
    ensure!(
        lock.version == 1
            && lock.target == target.spec()
            && lock.virtual_packages == VIRTUAL
            && lock.request == req,
        "stale Portable.lock; {hint}"
    );
    Ok(lock)
}

pub(super) fn locked_prefix(
    metadata: &Value,
    workspace: Option<&Path>,
    targets: &[Target],
    manual: Option<&Path>,
    host: &str,
    config: &CargoConfig,
) -> Result<Option<(PathBuf, String)>> {
    if metadata.is_null() {
        return Ok(None);
    }
    ensure!(
        metadata.is_object(),
        "expected workspace.metadata.portable.native table"
    );
    let Some(target) = targets.iter().find(|t| requested(metadata, t)) else {
        return Ok(None);
    };
    ensure!(
        targets.len() == 1 && manual.is_none(),
        "native locks require a single target without --native-prefix"
    );
    let req = request(metadata, target)?;
    let keys = target_env_keys(env_vars::PKG_CONFIG, target, target.triple == host);
    for key in &keys {
        ensure!(
            std::env::var_os(key).is_none(),
            "unset {key} to use locked native pkg-config"
        );
    }
    // Setup exports the underscored key. Only the higher priority dashed key
    // or a forced replacement of the exported key can bypass that wrapper.
    for (key, inherited) in [(&keys[0], false), (&keys[1], true)] {
        ensure!(
            config.env_override(key, inherited)?.is_none(),
            "remove Cargo env.{key} to use locked native pkg-config"
        );
    }
    let lock = read_lock(workspace.context("missing workspace root")?, target, req)?;
    let (prefix, tree) = native::prepare(&lock.packages, &lock.request.modules)?;
    if prefix.join("lib/libssl.so").is_file() || prefix.join("lib/libcrypto.so").is_file() {
        // A header-only override leaves no trace on the link line.
        let triple = env_vars::tool_target_suffix(&target.triple).to_ascii_uppercase();
        let check = |name: &str, subdir: &str| -> Result<bool> {
            for key in [format!("{triple}_{name}"), name.to_owned()] {
                let inherited = std::env::var_os(&key).map(PathBuf::from);
                let Some(path) = config
                    .env_override(&key, inherited.is_some())?
                    .or(inherited)
                else {
                    continue;
                };
                let expected = prefix.join(subdir);
                ensure!(
                    path.canonicalize().ok() == Some(expected.canonicalize()?),
                    "unset {key}: {} conflicts with locked {}",
                    path.display(),
                    expected.display()
                );
                return Ok(true);
            }
            Ok(false)
        };
        let lib = check(env_vars::OPENSSL_LIB_DIR, "lib")?;
        let include = check(env_vars::OPENSSL_INCLUDE_DIR, "include")?;
        if !lib || !include {
            check(env_vars::OPENSSL_DIR, "")?;
        }
    }
    Ok(Some((prefix, tree)))
}
