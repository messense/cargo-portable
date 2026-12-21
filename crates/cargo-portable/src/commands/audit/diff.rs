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

pub fn run(previous: &Path, current: &Path, json: bool) -> Result<ExitCode> {
    let result = compare(previous, current);
    let (previous, current) = (previous.display(), current.display());
    if json {
        let mut report = json!({"previous":previous.to_string(), "current":current.to_string(), "ok":result.is_ok(), "errors":[]});
        let status = match result {
            Ok((format, changes)) => {
                report["format"] = json!(format);
                report["has_regressions"] = json!(changes.iter().any(|c| c.regression));
                report["changes"] = Value::Array(
                    changes
                        .iter()
                        .map(|c| {
                            json!({
                                "field": c.field, "arch": c.arch, "from": c.from, "to": c.to,
                                "regression": c.regression
                            })
                        })
                        .collect(),
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                report["errors"] = json!([format!("{error:#}")]);
                ExitCode::FAILURE
            }
        };
        println!("{report}");
        return Ok(status);
    }

    let (format, changes) = result?;
    println!("{previous} -> {current} ({format}):");
    for c in &changes {
        let label = if c.regression { "regression" } else { "info" };
        let arch = c.arch.map(|a| format!("{a}: ")).unwrap_or_default();
        let field = c.field.replace('_', " ");
        print!("  {label}: {arch}{field}: ");
        match (&c.from, &c.to) {
            (Value::Null, to) => println!("added {to}"),
            (from, Value::Null) => println!("removed {from}"),
            (Value::String(from), Value::String(to)) => println!("{from} -> {to}"),
            (from, to) => println!("{from} -> {to}"),
        }
    }
    if changes.is_empty() {
        println!("  No differences detected.");
    } else if !changes.iter().any(|c| c.regression) {
        println!("  No regressions detected.");
    }
    Ok(ExitCode::SUCCESS)
}
