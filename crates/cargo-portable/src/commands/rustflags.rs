//! Resolve Setup's target-scoped inputs before either exporter rewrites them.

use std::ffi::OsString;
use std::path::Path;

use anyhow::Result;
use cargo_config2::Flags;
use cargo_portable::{Target, Toolchain, cross_sysroot};

use crate::cargo_config::{CargoConfig, UserFlags};

mod cargo;
mod env;
#[cfg(test)]
mod tests;

pub(super) use cargo::linker_in_rustflags;
pub(super) use env::rustflags_env;

struct TargetFlags<'a> {
    triple: &'a str,
    prefix: String,
    sysroot: Option<String>,
    runtime: Option<String>,
    rust: UserFlags,
    doc: Option<UserFlags>,
}

fn resolve<'a>(
    tc: &Toolchain,
    targets: &'a [Target],
    config: &CargoConfig,
    env: &[(String, String)],
    docs: bool,
    forwarded: &[OsString],
) -> Result<Vec<TargetFlags<'a>>> {
    let fields: &[&str] = if docs {
        &["rustflags", "rustdocflags"]
    } else {
        &["rustflags"]
    };
    let mut resolved = Vec::with_capacity(targets.len());
    for target in targets {
        let triple = &target.triple;
        let prefix = target_prefix(triple);
        let key = format!("{prefix}_RUSTFLAGS");
        let sysroot = env.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
        let cfgs = config.matching_cfgs(&tc.rustc, triple, fields)?;
        let rust = config.user_flags(triple, &cfgs, &prefix, "rustflags");
        let doc = docs.then(|| config.user_flags(triple, &cfgs, &prefix, "rustdocflags"));
        let runtime = profiler_flag(
            tc,
            target,
            sysroot.as_deref(),
            forwarded,
            &rust.effective.flags,
        )?;
        resolved.push(TargetFlags {
            triple,
            prefix,
            sysroot,
            runtime,
            rust,
            doc,
        });
    }
    Ok(resolved)
}

pub(super) fn target_prefix(triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        triple.to_uppercase().replace(['-', '.'], "_")
    )
}

// Global flags mask target flags. Keep their precedence and argument boundaries
// by giving rustc one sysroot with a rustlib directory for each requested ABI.
fn shared_sysroot(tc: &Toolchain, targets: &[TargetFlags<'_>]) -> Result<Option<String>> {
    use cross_sysroot::cache;
    if let [target] = targets {
        return Ok(target.sysroot.clone());
    }
    if !targets.iter().any(|t| t.sysroot.is_some()) {
        return Ok(None);
    }
    let mut dirs = Vec::new();
    for t in targets {
        let root = t
            .sysroot
            .as_deref()
            .and_then(|v| v.strip_prefix("--sysroot="))
            .map(Path::new)
            .unwrap_or(&tc.sysroot);
        dirs.push(root.join("lib/rustlib").join(t.triple));
    }
    dirs.sort();
    dirs.dedup();
    let key = cache::hash(format!("{dirs:?}").as_bytes());
    let root = cache::entry(&format!("rust-std/multi-{key}"), |out| {
        let lib = out.join("lib/rustlib");
        std::fs::create_dir_all(&lib)?;
        for dir in &dirs {
            let dest = lib.join(dir.file_name().unwrap());
            #[cfg(unix)]
            std::os::unix::fs::symlink(dir, dest)?;
            #[cfg(windows)]
            std::os::windows::fs::symlink_dir(dir, dest)?;
        }
        Ok(())
    })?;
    Ok(Some(format!("--sysroot={}", root.display())))
}

/// `-Lall=` for the profile runtime when `flags` instrument a target whose
/// standard library lacks one and don't already search it, as after
/// `cargo portable env`. `sysroot` is the target's `--sysroot=` flag, if any.
fn profiler_flag(
    tc: &Toolchain,
    t: &Target,
    sysroot: Option<&str>,
    forwarded: &[OsString],
    flags: &[String],
) -> Result<Option<String>> {
    // Cargo passes `rustc -- ...` before configured rustflags on the final crate.
    let args = forwarded
        .iter()
        .filter_map(|a| a.to_str())
        .chain(flags.iter().map(String::as_str));
    if !cross_sysroot::profiler::requested(args) {
        return Ok(None);
    }
    let root = sysroot
        .and_then(|s| s.strip_prefix("--sysroot="))
        .map_or(tc.sysroot.as_path(), Path::new);
    Ok(cross_sysroot::profiler::prepare(tc, root, t)?
        // rustc looks the runtime up as a direct dependency of each
        // instrumented crate and, through every instrumented dependency it
        // loads, as a transitive one; `crate=` covers only the first.
        .map(|dir| format!("-Lall={}", dir.display()))
        .filter(|flag| !flags.contains(flag)))
}

fn has_sysroot(flags: &Flags) -> bool {
    flags
        .flags
        .iter()
        .any(|f| f == "--sysroot" || f.starts_with("--sysroot="))
}
