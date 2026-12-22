use anyhow::{Result, bail};
use cargo_portable::{RustTarget, Toolchain, env_vars};

use super::{has_sysroot, resolve, shared_sysroot};
use crate::cargo_config::{self, CargoConfig};

/// Cargo splits target variables on spaces. Only encoded global flags can
/// carry a path with spaces when we can't pass `--config` to Cargo ourselves.
pub(in crate::commands) fn rustflags_env(
    tc: &Toolchain,
    targets: &[RustTarget],
    config: &CargoConfig,
    vars: &mut Vec<(String, String)>,
) -> Result<()> {
    let resolved = resolve(tc, targets, config, &["rustflags"], &[])?;
    if !resolved
        .iter()
        .any(|t| t.runtime.is_some() || t.tools.sysroot.is_some())
    {
        return Ok(());
    }
    let mut exports = Vec::new();
    let mut encoded = cargo_config::global_flags("RUSTFLAGS").is_some();
    for t in &resolved {
        if t.runtime.is_none() && t.tools.sysroot.is_none() {
            continue;
        }
        let mut export = t.rust.target_env().clone();
        if !has_sysroot(&t.rust.effective) {
            export.flags.extend(t.tools.sysroot_flag());
        }
        export.flags.extend(t.runtime.clone());
        if let Ok(value) = export.encode_space_separated() {
            exports.push((format!("{}_RUSTFLAGS", t.prefix), value));
        } else {
            encoded = true;
            break;
        }
    }
    if encoded {
        let mut flags = resolved[0].rust.effective.clone();
        if resolved
            .iter()
            .any(|t| t.rust.effective.flags != flags.flags)
        {
            bail!(
                "cannot export different target rustflags with spaces; run env separately for each target"
            );
        }
        if !has_sysroot(&flags) {
            flags.flags.extend(shared_sysroot(tc, &resolved)?);
        }
        flags
            .flags
            .extend(resolved.into_iter().filter_map(|t| t.runtime));
        exports = vec![(env_vars::CARGO_ENCODED_RUSTFLAGS.into(), flags.encode()?)];
    }
    vars.retain(|(k, _)| !(k.starts_with("CARGO_TARGET_") && k.ends_with("_RUSTFLAGS")));
    vars.extend(exports);
    Ok(())
}
