//! Resolve Setup's target-scoped inputs before either exporter rewrites them.

use std::ffi::OsString;

use anyhow::Result;
use cargo_config2::Flags;
use cargo_portable::env_vars::cargo_target_prefix;
use cargo_portable::{RustTarget, Toolchain, cross_sysroot};

use crate::cargo_config::{CargoConfig, UserFlags};

mod cargo;
mod env;
#[cfg(test)]
mod tests;

pub(super) use cargo::linker_in_rustflags;
pub(super) use env::rustflags_env;

struct TargetFlags<'a> {
    tools: &'a RustTarget,
    prefix: String,
    runtime: Option<String>,
    rust: UserFlags,
    doc: Option<UserFlags>,
}

fn resolve<'a>(
    tc: &Toolchain,
    targets: &'a [RustTarget],
    config: &CargoConfig,
    fields: &[&str],
    forwarded: &[OsString],
) -> Result<Vec<TargetFlags<'a>>> {
    let mut resolved = Vec::with_capacity(targets.len());
    for tools in targets {
        let triple = &tools.target.triple;
        let prefix = cargo_target_prefix(triple);
        let cfgs = config.matching_cfgs(&tc.rustc, triple, fields)?;
        let rust = config.user_flags(triple, &cfgs, &prefix, "rustflags");
        let doc = fields
            .contains(&"rustdocflags")
            .then(|| config.user_flags(triple, &cfgs, &prefix, "rustdocflags"));
        let runtime = profiler_flag(tc, tools, forwarded, &rust.effective.flags)?;
        resolved.push(TargetFlags {
            tools,
            prefix,
            runtime,
            rust,
            doc,
        });
    }
    Ok(resolved)
}

// Global flags mask target flags. Keep their precedence and argument boundaries
// by giving rustc one sysroot with a rustlib directory for each requested ABI.
fn shared_sysroot(tc: &Toolchain, targets: &[TargetFlags<'_>]) -> Result<Option<String>> {
    use cross_sysroot::cache;
    if let [target] = targets {
        return Ok(target.tools.sysroot_flag());
    }
    if !targets.iter().any(|t| t.tools.sysroot.is_some()) {
        return Ok(None);
    }
    let mut dirs = Vec::new();
    for t in targets {
        let root = t.tools.sysroot.as_ref().unwrap_or(&tc.sysroot);
        dirs.push(root.join("lib/rustlib").join(&t.tools.target.triple));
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
/// `cargo portable env`.
fn profiler_flag(
    tc: &Toolchain,
    tools: &RustTarget,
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
    let root = tools.sysroot.as_ref().unwrap_or(&tc.sysroot);
    Ok(cross_sysroot::profiler::prepare(tc, root, &tools.target)?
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
