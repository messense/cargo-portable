//! MSI installer table parsing and selective cabinet resolution.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::cab::extract_cab;
use super::catalog::{Package, Payload};

/// Extract the files of an MSI installer that `dest` maps to a path under
/// `out`, downloading only the cabinets that hold them.
pub(super) fn extract_msi(
    pkg: &Package,
    msi_payload: &Payload,
    dest: impl Fn(&[String]) -> Option<PathBuf>,
    out: &Path,
) -> Result<()> {
    let mut msi = msi::Package::open(Cursor::new(msi_payload.fetch()?))?;
    let str_at = |row: &msi::Row, col: &str| row[col].as_str().map(String::from);
    // "short|long" and "target:source" names: the long target one.
    let long = |s: &str| {
        s.split(':')
            .next()
            .unwrap_or(s)
            .rsplit('|')
            .next()
            .unwrap_or(s)
            .to_string()
    };
    let dirs: HashMap<String, (Option<String>, String)> = msi
        .select_rows(msi::Select::table("Directory"))?
        .filter_map(|r| {
            Some((
                str_at(&r, "Directory")?,
                (
                    str_at(&r, "Directory_Parent"),
                    long(&str_at(&r, "DefaultDir")?),
                ),
            ))
        })
        .collect();
    let dir_path = |id: &str| {
        let mut parts = Vec::new();
        let mut id = id.to_string();
        while let Some((parent, name)) = dirs.get(&id) {
            if name != "." {
                parts.push(name.clone());
            }
            match parent {
                Some(p) if *p != id => id = p.clone(),
                _ => break,
            }
        }
        parts.reverse();
        parts
    };
    let components: HashMap<String, Vec<String>> = msi
        .select_rows(msi::Select::table("Component"))?
        .filter_map(|r| {
            Some((
                str_at(&r, "Component")?,
                dir_path(&str_at(&r, "Directory_")?),
            ))
        })
        .collect();
    let mut media: Vec<(i32, String)> = msi
        .select_rows(msi::Select::table("Media"))?
        .filter_map(|r| Some((r["LastSequence"].as_int()?, str_at(&r, "Cabinet")?)))
        .collect();
    media.sort();
    // Cabinet name -> (file id in the cabinet, destination).
    let mut wanted: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
    for r in msi.select_rows(msi::Select::table("File"))? {
        let (Some(id), Some(comp), Some(name), Some(seq)) = (
            str_at(&r, "File"),
            str_at(&r, "Component_"),
            str_at(&r, "FileName"),
            r["Sequence"].as_int(),
        ) else {
            continue;
        };
        let mut path = components.get(&comp).cloned().unwrap_or_default();
        path.push(long(&name));
        let Some(to) = dest(&path) else { continue };
        let cab = media
            .iter()
            .find(|(last, _)| seq <= *last)
            .with_context(|| format!("no cabinet holds {}", path.join("/")))?;
        wanted
            .entry(cab.1.trim_matches('"').to_string())
            .or_default()
            .push((id, to));
    }
    for (cab_name, files) in wanted {
        let payload = pkg
            .payloads
            .iter()
            .find(|p| p.base_name().eq_ignore_ascii_case(&cab_name))
            .with_context(|| format!("the SDK package has no cabinet {cab_name}"))?;
        extract_cab(&payload.fetch()?, &files, out)?;
    }
    Ok(())
}
