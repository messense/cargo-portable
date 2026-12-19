//! Render link-only macOS frameworks from observations or older client imports.
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::{ABI_LICENSES, cache, target::MacosVersion};

static FACTS: &[u8] = include_bytes!("../data/objc2-facts.json.xz");
static PROFILES: &[u8] = include_bytes!("../data/objc2-profiles.json");
static IMPORTS: &[u8] = include_bytes!("../data/macos-consumers.json.xz");
static CONSUMERS: &[u8] = include_bytes!("../data/macos-consumers.json");
static APACHE: &[u8] = include_bytes!("../data/objc2-APACHE.txt");
const BOTH: &str = "x86_64-macos, arm64-macos";

pub(super) struct Snapshot {
    pub version: MacosVersion,
    facts: &'static [u8],
    index: &'static [u8],
    filename: &'static str,
}

impl Snapshot {
    pub fn hash(&self) -> String {
        cache::hash_parts([self.facts, self.index, ABI_LICENSES, APACHE])
    }
}

// A live observation always takes precedence over inferred availability.
pub(super) fn snapshot(minimum: MacosVersion) -> Result<Option<Snapshot>> {
    for (facts, index, filename) in [
        (FACTS, PROFILES, "objc2-profiles.json"),
        (IMPORTS, CONSUMERS, "macos-consumers.json"),
    ] {
        let profiles: BTreeMap<&str, serde::de::IgnoredAny> = serde_json::from_slice(index)?;
        let mut selected = None;
        for key in profiles.keys() {
            let version = key.parse::<MacosVersion>()?;
            if version <= minimum {
                selected = selected.max(Some(version));
            }
        }
        if let Some(version) = selected {
            return Ok(Some(Snapshot {
                version,
                facts,
                index,
                filename,
            }));
        }
    }
    Ok(None)
}

#[derive(Deserialize)]
struct Framework {
    path: String,
    common: Vec<String>,
    arm64: Vec<String>,
    x86_64: Vec<String>,
}

fn render(framework: &Framework, reexport: Option<&Framework>) -> String {
    let mut text = format!(
        "--- !tapi-tbd\ntbd-version: 4\ntargets: [ {BOTH} ]\ninstall-name: '{}'\n",
        framework.path
    );
    if let Some(dep) = reexport {
        writeln!(
            text,
            "reexported-libraries:\n  - targets: [ {BOTH} ]\n    libraries: [ '{}' ]",
            dep.path
        )
        .unwrap();
    }
    if !framework.common.is_empty() || !framework.arm64.is_empty() || !framework.x86_64.is_empty() {
        text.push_str("exports:\n");
    }
    for (targets, entries) in [
        (BOTH, &framework.common),
        ("arm64-macos", &framework.arm64),
        ("x86_64-macos", &framework.x86_64),
    ] {
        if entries.is_empty() {
            continue;
        }
        writeln!(text, "  - targets: [ {targets} ]").unwrap();
        for (kind, prefix) in [("symbols", '_'), ("objc-classes", '@')] {
            let names: Vec<_> = entries
                .iter()
                .filter(|s| s.starts_with(prefix))
                .map(|s| s.strip_prefix('@').unwrap_or(s))
                .collect();
            if !names.is_empty() {
                writeln!(text, "    {kind}: [ {} ]", names.join(", ")).unwrap();
            }
        }
    }
    text.push_str("...\n");
    text
}

pub(super) fn generate(snapshot: Snapshot, out: &Path) -> Result<()> {
    let mut data = Vec::new();
    lzma_rust2::XzReader::new(snapshot.facts, false).read_to_end(&mut data)?;
    let releases: BTreeMap<String, BTreeMap<String, Framework>> = serde_json::from_slice(&data)?;
    let frameworks = releases
        .get(&snapshot.version.to_string())
        .context("missing macOS framework facts")?;
    // winit and tao link the umbrella frameworks. Keep the provider's own
    // install name for display UUIDs and keyboard layout translation.
    let umbrellas = [
        ("ApplicationServices", "ColorSync"),
        ("Carbon", "CoreServices"),
    ];
    for (name, framework) in frameworks {
        let reexport = umbrellas
            .iter()
            .find(|(parent, _)| name == parent)
            .and_then(|(_, provider)| frameworks.get(*provider));
        let text = render(framework, reexport);
        let dir = out.join(format!("System/Library/Frameworks/{name}.framework"));
        fs::create_dir_all(&dir)?;
        fs::write(dir.join(format!("{name}.tbd")), &text)?;
        // lld looks up a re-export by install name instead of the flat -framework path.
        if umbrellas.iter().any(|(_, provider)| name == provider) {
            let path = out.join(format!("{}.tbd", framework.path.trim_start_matches('/')));
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, text)?;
        }
    }
    let licenses = out.join("licenses");
    fs::create_dir_all(&licenses)?;
    fs::write(licenses.join(snapshot.filename), snapshot.index)?;
    fs::write(licenses.join("ABI.txt"), ABI_LICENSES)?;
    fs::write(licenses.join("objc2-APACHE.txt"), APACHE)?;
    Ok(())
}
