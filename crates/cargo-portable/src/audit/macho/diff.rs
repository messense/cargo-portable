use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::{DeploymentAudit, Imports, Slice};
use crate::audit::diff::{Change, ChangeDetail, Changes};

fn slices(audit: &DeploymentAudit) -> Result<BTreeMap<&'static str, (&Slice, &Imports)>> {
    let mut by_arch = BTreeMap::new();
    for (slice, imports) in audit.headers.slices.iter().zip(&audit.imports) {
        ensure!(
            by_arch.insert(slice.arch, (slice, imports)).is_none(),
            "cannot compare duplicate Mach-O slices for {}",
            slice.arch
        );
    }
    Ok(by_arch)
}

pub fn macho(old: &DeploymentAudit, new: &DeploymentAudit) -> Result<Vec<Change>> {
    let old = slices(old)?;
    let mut new = slices(new)?;
    let mut changes = Changes::default();
    for (arch, (a, before)) in old {
        changes.arch = Some(arch);
        let Some((b, after)) = new.remove(arch) else {
            changes.record("slice", json!(arch), Value::Null, true);
            continue;
        };
        match (a.min_macos, b.min_macos) {
            (None, Some(v)) => {
                let to = v.to_string();
                changes.record_detail(
                    "min_macos",
                    Value::Null,
                    json!(to),
                    false,
                    ChangeDetail::UnknownMinMacos { to },
                );
            }
            _ => changes.record(
                "min_macos",
                json!(a.min_macos.map(|v| v.to_string())),
                json!(b.min_macos.map(|v| v.to_string())),
                a.min_macos
                    .is_some_and(|x| b.min_macos.is_none_or(|y| y > x)),
            ),
        }
        changes.libraries("dylibs", &a.dylibs, &b.dylibs);
        changes.record("rpaths", json!(a.rpaths), json!(b.rpaths), false);

        let old_symbols = before.examined.is_some();
        let new_symbols = after.examined.is_some();
        changes.record(
            "symbol_imports_examined",
            json!(old_symbols),
            json!(new_symbols),
            false,
        );
        // Framework loads need a macOS baseline but no symbol table.
        if a.min_macos.is_none() || b.min_macos.is_none() {
            continue;
        }
        // Compare known imports before filtering by the declared minimum: a
        // raised deployment target can hide a new import in the ordinary audit.
        let imports = |s: &Slice, info: &Imports| {
            info.imports
                .iter()
                .filter(|i| i.symbol.is_none() || (old_symbols && new_symbols))
                .map(|i| (s.dylibs[i.library].clone(), i.symbol, i.since, i.weak))
                .collect::<BTreeSet<_>>()
        };
        let left = imports(a, before);
        let right = imports(b, after);
        let floor = a
            .min_macos
            .into_iter()
            .chain(before.imports.iter().filter(|i| !i.weak).map(|i| i.since))
            .max();
        for item @ (provider, symbol, since, weak) in left.symmetric_difference(&right) {
            let added = right.contains(item);
            let value =
                json!({"provider":provider,"symbol":symbol,"since":since.to_string(),"weak":weak});
            if added {
                changes.record(
                    "system_import",
                    Value::Null,
                    value,
                    !weak && floor.is_some_and(|v| *since > v),
                );
            } else {
                changes.record("system_import", value, Value::Null, false);
            }
        }
    }
    for arch in new.into_keys() {
        changes.arch = Some(arch);
        changes.record("slice", Value::Null, json!(arch), false);
    }
    Ok(changes.items)
}
