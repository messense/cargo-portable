use std::ffi::OsString;

use anyhow::Result;
use cargo_config2::Flags;
use cargo_portable::{RustTarget, Toolchain, env_vars};

use super::{TargetFlags, has_sysroot, resolve, shared_sysroot};
use crate::cargo_config::{self, CargoConfig, UserFlags};

// A target array masks build flags. Cargo still merges target config and env.
fn add_override(
    overrides: &mut Vec<OsString>,
    triple: &str,
    kind: &str,
    user: &mut UserFlags,
    sysroot: Option<&str>,
    runtime: Option<String>,
) -> Result<()> {
    let mut generated = Vec::new();
    if !has_sysroot(&user.effective) {
        generated.extend(sysroot.map(str::to_owned));
    }
    generated.extend(runtime);
    if !generated.is_empty() {
        generated.extend(user.take_build_flags());
        let array = serde_json::to_string(&generated)?;
        overrides.push("--config".into());
        overrides.push(format!("target.\"{triple}\".{kind}={array}").into());
    }
    Ok(())
}

/// Cargo applies `target.<host triple>.linker` to build scripts and proc
/// macros as well (`target-applies-to-host` is unstable), so building for
/// the host triple and then for another target rebuilds every host artifact
/// and reruns every build script. With `--target`, rustflags reach only
/// target artifacts and key their build script OUT_DIRs. This also keeps
/// CMake from reconfiguring a previous compiler's build tree and losing
/// its cross settings. Global flags mask per-target flags in multi builds.
pub(in crate::commands) fn linker_in_rustflags(
    tc: &Toolchain,
    targets: &[RustTarget],
    config: &CargoConfig,
    cmd: &str,
    rest: &[OsString],
    env: &mut Vec<(String, String)>,
) -> Result<Vec<OsString>> {
    let mut overrides = Vec::new();
    let test = matches!(cmd, "test" | "t");
    let multi = targets.len() > 1;
    let docs = test || cmd == "doc";
    let forwarded = if cmd == "rustc" {
        rest.splitn(2, |a| a == "--").nth(1).unwrap_or_default()
    } else {
        &[]
    };
    let mut global_rust = cargo_config::global_flags("RUSTFLAGS").filter(|_| multi);
    let mut global_doc = cargo_config::global_flags("RUSTDOCFLAGS").filter(|_| multi && docs);
    // Global flags mask target settings, including fallible rustc cfg probes.
    let target_docs = docs
        && global_doc.is_none()
        && (global_rust.is_none() || targets.iter().any(|t| t.sysroot.is_some()));
    let fields: &[&str] = match (global_rust.is_none(), target_docs) {
        (true, true) => &["rustflags", "rustdocflags"],
        (true, false) => &["rustflags"],
        (false, true) => &["rustdocflags"],
        (false, false) => &[],
    };
    let resolved = resolve(tc, targets, config, fields, forwarded)?;
    if global_rust.is_some() || global_doc.is_some() {
        let root = shared_sysroot(tc, &resolved)?;
        let runtimes: Vec<_> = resolved.iter().filter_map(|t| t.runtime.clone()).collect();
        for (key, flags) in [
            ("RUSTFLAGS", &mut global_rust),
            ("RUSTDOCFLAGS", &mut global_doc),
        ] {
            let Some(flags) = flags else { continue };
            let sysroot = root.as_ref().filter(|_| !has_sysroot(flags));
            let runtimes = if key == "RUSTFLAGS" {
                &runtimes[..]
            } else {
                &[]
            };
            if sysroot.is_none() && runtimes.is_empty() {
                continue;
            }
            flags.flags.extend(sysroot.cloned());
            flags.flags.extend_from_slice(runtimes);
            env.push((format!("CARGO_ENCODED_{key}"), flags.encode()?));
        }
        if fields.is_empty() {
            return Ok(overrides);
        }
    }
    for TargetFlags {
        tools,
        prefix,
        mut runtime,
        rust: mut user,
        mut doc,
    } in resolved
    {
        let triple = &tools.target.triple;
        let mut sysroot = tools.sysroot_flag();
        let key = format!("{prefix}_LINKER");
        let target_key = format!("{prefix}_RUSTFLAGS");
        // Cargo splits target environment variables on spaces without quoting.
        // Scope generated paths to this triple even when the linker must
        // stay in CARGO_TARGET_*_LINKER or the user supplies a linker.
        let spaced_sysroot = sysroot.as_ref().is_some_and(|s| s.contains(' '));
        if multi && (runtime.is_some() || spaced_sysroot) {
            env.retain(|(k, _)| *k != target_key);
            if global_rust.is_none() {
                add_override(
                    &mut overrides,
                    triple,
                    "rustflags",
                    &mut user,
                    sysroot.as_deref(),
                    runtime.take(),
                )?;
            }
            if let Some(doc) = &mut doc {
                add_override(
                    &mut overrides,
                    triple,
                    "rustdocflags",
                    doc,
                    sysroot.as_deref(),
                    None,
                )?;
            }
            sysroot = None;
        }
        let linker = tools.linker.display();
        let keep_linker = multi && user.has_target_linker();
        let mut flags = Flags::from(vec![format!("-Clinker={linker}")]);
        // A custom doctest linker doesn't replace rustc's linker or rustdoc's sysroot.
        let doc = doc.filter(|_| test || sysroot.is_some()).and_then(|user| {
            let mut doc = if test && !(multi && user.has_target_linker()) {
                flags.clone()
            } else {
                Flags::default()
            };
            if !has_sysroot(&user.effective) {
                doc.flags.extend(sysroot.clone());
            }
            if doc.flags.is_empty() {
                return None;
            }
            doc.flags.extend(user.into_export(multi).flags);
            Some(doc)
        });
        // An environment from `cargo portable env` already has the sysroot,
        // and rustc rejects a second one.
        if !has_sysroot(&user.effective) {
            flags.flags.extend(sysroot);
        }
        flags.flags.extend(runtime);
        flags.flags.extend(user.into_export(multi).flags);
        if multi {
            // Unlike encoded flags, target variables cannot quote paths with spaces.
            let Ok(doc) = doc.map(|d| d.encode_space_separated()).transpose() else {
                continue;
            };
            if global_rust.is_none()
                && !keep_linker
                && let Ok(value) = flags.encode_space_separated()
            {
                env.retain(|(k, _)| *k != target_key && *k != key);
                env.push((target_key, value));
            }
            if let Some(doc) = doc {
                env.push((format!("{prefix}_RUSTDOCFLAGS"), doc));
            }
        } else {
            // Nested Cargo calls may clear encoded flags and rely on a usable sysroot.
            env.retain(|(k, _)| *k != key && !(spaced_sysroot && *k == target_key));
            env.push((env_vars::CARGO_ENCODED_RUSTFLAGS.into(), flags.encode()?));
            if let Some(doc) = doc {
                env.push((env_vars::CARGO_ENCODED_RUSTDOCFLAGS.into(), doc.encode()?));
            }
        }
    }
    Ok(overrides)
}
