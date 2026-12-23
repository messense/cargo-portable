//! Two-file audit output. A completed comparison succeeds even with regressions.
use std::{path::Path, process::ExitCode};

use anyhow::{Context, Result, bail};
use cargo_portable::audit::diff::{self, Change};
use serde_json::{Value, json};

use super::Binary;

fn compare(previous: &Path, current: &Path) -> Result<(&'static str, Vec<Change>)> {
    let old = Binary::read(previous, None).context("previous binary")?;
    let new = Binary::read(current, None).context("current binary")?;
    match (&old, &new) {
        (Binary::Elf(a), Binary::Elf(b)) => Ok(("elf", diff::elf(a, b))),
        (Binary::MachO(a), Binary::MachO(b)) => Ok(("macho", diff::macho(a, b)?)),
        (Binary::Pe(a), Binary::Pe(b)) => Ok(("pe", diff::pe(a, b))),
        (Binary::Apple(_), _) | (_, Binary::Apple(_)) => {
            bail!("audit --diff does not support Apple static archives")
        }
        _ => bail!("audit --diff requires two binaries of the same format (ELF, Mach-O or PE)"),
    }
}

fn describe(change: &Change) -> String {
    let (from, to) = (&change.from, &change.to);
    if change.field == "min_macos"
        && from.is_null()
        && let Some(version) = to.as_str()
    {
        return format!("unknown -> {version} (cannot compare deployment targets)");
    }
    let value = if to.is_null() { from } else { to };
    if change.field == "runtime"
        && let Some(library) = value["library"].as_str()
    {
        match (from["name"].as_str(), to["name"].as_str()) {
            (Some(old), Some(new)) => return format!("{old} -> {new} from {library}"),
            (None, Some(new)) => return format!("added {new} from {library}"),
            (Some(old), None) => return format!("removed {old} from {library}"),
            _ => {}
        }
    }
    let action = match (from, to) {
        (Value::Null, _) => "added",
        (_, Value::Null) => "removed",
        (Value::String(old), Value::String(new)) => return format!("{old} -> {new}"),
        _ => return format!("{from} -> {to}"),
    };
    if change.field == "android_import"
        && let (Some(symbol), Some(library)) = (value["symbol"].as_str(), value["library"].as_str())
    {
        let weak = if value["weak"] == true { "weak " } else { "" };
        let api = &value["api"];
        return match value["version"].as_str() {
            Some(version) => format!("{action} {weak}{symbol}@{version} ({library}, API {api})"),
            None => format!("{action} {weak}{symbol} (unversioned, possibly {library}, API {api})"),
        };
    }
    format!("{action} {value}")
}

pub fn run(previous: &Path, current: &Path, json: bool) -> Result<ExitCode> {
    let result = compare(previous, current);
    let (previous, current) = (previous.display(), current.display());
    if json {
        let (previous, current) = (previous.to_string(), current.to_string());
        let report = match &result {
            Ok((format, changes)) => json!({
                "previous":previous, "current":current, "ok":true, "errors":[],
                "format":format, "has_regressions":changes.iter().any(|c| c.regression),
                "changes":changes,
            }),
            Err(error) => json!({
                "previous":previous, "current":current, "ok":false, "errors":[format!("{error:#}")],
            }),
        };
        println!("{report}");
        return Ok(if result.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }

    let (format, changes) = result?;
    println!("{previous} -> {current} ({format}):");
    for c in &changes {
        let label = if c.regression { "regression" } else { "info" };
        let arch = c.arch.map(|a| format!("{a}: ")).unwrap_or_default();
        let field = c.field.replace('_', " ");
        println!("  {label}: {arch}{field}: {}", describe(c));
    }
    if changes.is_empty() {
        println!("  No differences detected.");
    } else if !changes.iter().any(|c| c.regression) {
        if changes
            .iter()
            .any(|c| c.field == "min_macos" && c.from.is_null())
        {
            println!("  No regressions detected in comparable requirements.");
        } else {
            println!("  No regressions detected.");
        }
    }
    Ok(ExitCode::SUCCESS)
}
