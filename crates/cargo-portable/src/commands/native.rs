//! The solver is only linked for explicit lock updates. Cargo builds consume
//! exact pins from the workspace root, never live channel metadata.
use crate::cargo_config::CargoConfig;
use anyhow::{Context, Result, ensure};
use cargo_portable::{Target, env_vars, target_env_keys};
use cross_sysroot::native;
use serde_json::Value;
use std::path::{Path, PathBuf};

mod lockfile;
mod manifest;
#[cfg(feature = "native-lock")]
mod solve;

use manifest::Request;

#[cfg(feature = "native-lock")]
pub(crate) fn lock(target: Option<&Target>, manifest: Option<&Path>) -> Result<()> {
    let project = super::cargo::project_metadata(manifest, None, &[])?;
    let requests = manifest::requests(&project.metadata["portable"]["native"])?;
    lockfile::update(&project.workspace_root, requests, target)
}

pub(crate) fn check_lock(metadata: &Value, target: &Target, workspace: &Path) -> Result<bool> {
    let requests = manifest::requests(metadata)?;
    let Some((spec, req)) = manifest::select(&requests, target)? else {
        return Ok(false);
    };
    lockfile::read_entry(workspace, spec, req)?;
    Ok(true)
}

pub(super) fn locked_prefix(
    metadata: &Value,
    workspace: Option<&Path>,
    targets: &[Target],
    manual: Option<&Path>,
    host: &str,
    config: &CargoConfig,
) -> Result<Option<(PathBuf, String)>> {
    let requests = manifest::requests(metadata)?;
    let mut matched = None;
    for target in targets {
        if let Some(req) = manifest::select(&requests, target)? {
            matched = Some((target, req));
        }
    }
    let Some((target, (spec, req))) = matched else {
        return Ok(None);
    };
    ensure!(
        targets.len() == 1 && manual.is_none(),
        "native locks require a single target without --native-prefix"
    );
    if target.libc == cargo_portable::Libc::Darwin {
        ensure!(
            config
                .env_override(env_vars::MACOSX_DEPLOYMENT_TARGET, true)?
                .is_none(),
            "remove forced Cargo env.MACOSX_DEPLOYMENT_TARGET to use the locked deployment target"
        );
    }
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
    let (platform, pins) =
        lockfile::read_entry(workspace.context("missing workspace root")?, spec, req)?;
    let (prefix, tree) = native::prepare(platform, &pins, &req.module_names())?;
    if ["ssl", "crypto"].iter().any(|lib| {
        prefix
            .join(format!("lib/lib{lib}{}", platform.format().suffix()))
            .is_file()
    }) {
        // A header-only override leaves no trace on the link line.
        let triple = env_vars::tool_target_suffix(&target.triple).to_ascii_uppercase();
        let setting = |name: &str| -> Result<Option<(String, PathBuf)>> {
            for key in [format!("{triple}_{name}"), name.to_owned()] {
                let inherited = std::env::var_os(&key).map(PathBuf::from);
                if let Some(value) = config
                    .env_override(&key, inherited.is_some())?
                    .or(inherited)
                {
                    return Ok(Some((key, value)));
                }
            }
            Ok(None)
        };
        let expected_libs = match target.libc {
            cargo_portable::Libc::Msvc => Some("libssl:libcrypto"),
            cargo_portable::Libc::Darwin if target.triple == host => Some("ssl:crypto"),
            _ => None,
        };
        if let Some(libs) = expected_libs {
            if let Some((key, value)) = setting(env_vars::OPENSSL_STATIC)? {
                ensure!(
                    value.as_os_str() == "0",
                    "unset {key}: locked OpenSSL requires dynamic linking"
                );
            }
            if let Some((key, value)) = setting(env_vars::OPENSSL_LIBS)? {
                ensure!(
                    value.as_os_str() == libs,
                    "unset {key}: locked OpenSSL requires {libs}"
                );
            }
        }
        let check = |name: &str, subdir: &str| -> Result<bool> {
            if let Some((key, path)) = setting(name)? {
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
