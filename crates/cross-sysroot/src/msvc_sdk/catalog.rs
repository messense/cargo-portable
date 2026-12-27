//! Visual Studio channel and package manifest loading, verification, and version selection.

use std::collections::HashMap;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{CHANNEL_URL, DEFAULT_CRT_VERSION, signature};
use crate::download;

#[derive(Deserialize)]
pub(super) struct Channel {
    #[serde(rename = "channelItems")]
    pub(super) items: Vec<ChannelItem>,
}

#[derive(Deserialize)]
pub(super) struct ChannelItem {
    #[serde(rename = "type")]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) id: String,
    #[serde(default)]
    pub(super) version: String,
    #[serde(default)]
    pub(super) payloads: Vec<Payload>,
}

#[derive(Deserialize)]
struct Manifest {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
pub(super) struct Package {
    pub(super) id: String,
    #[serde(default)]
    pub(super) payloads: Vec<Payload>,
    #[serde(default)]
    pub(super) dependencies: HashMap<String, serde::de::IgnoredAny>,
}

#[derive(Clone, Deserialize)]
pub(super) struct Payload {
    #[serde(rename = "fileName")]
    pub(super) file_name: String,
    pub(super) sha256: String,
    pub(super) url: String,
}

impl Payload {
    /// The file name without the `Installers\` directory SDK payloads have.
    pub(super) fn base_name(&self) -> &str {
        self.file_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
    }

    pub(super) fn fetch(&self) -> Result<Vec<u8>> {
        let data = download::fetch(&self.url)?;
        self.verify(&data)?;
        Ok(data)
    }

    pub(super) fn verify(&self, data: &[u8]) -> Result<()> {
        download::verify_asset(&self.url, data, &self.sha256)
    }
}

/// Microsoft's package manifest, indexed by lowercase package id.
pub struct Packages(HashMap<String, Package>);

impl Packages {
    /// Download the package manifest from Visual Studio's release channel.
    pub fn load() -> Result<Self> {
        Self::load_with(download::fetch).context(
            "cannot load a verified Visual Studio catalog; for builds with an existing SDK, set CARGO_PORTABLE_MSVC_SDK to its xwin splat directory",
        )
    }

    pub(super) fn load_with(get: impl Fn(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let channel_bytes = get(CHANNEL_URL)?;
        let channel: Channel = serde_json::from_slice(&channel_bytes)
            .context("failed to parse Visual Studio's channel manifest")?;
        let item = channel
            .items
            .iter()
            .find(|i| i.kind == "Manifest")
            .context("Visual Studio's channel lists no package manifest")?;
        let payload = item
            .payloads
            .first()
            .context("missing package manifest URL")?;
        let catalog = get(&payload.url)?;
        if let Err(mismatch) = payload.verify(&catalog) {
            signature::verify_catalog(&channel_bytes, &catalog, item).context(mismatch)?;
            crate::reporter::status(format_args!(
                "catalog SHA-256 differs from channel metadata; verified Microsoft's signatures for Visual Studio {}",
                item.version
            ));
        }
        let manifest: Manifest = serde_json::from_slice(&catalog)
            .context("failed to parse Visual Studio's package manifest")?;
        let mut map = HashMap::new();
        for p in manifest.packages {
            map.entry(p.id.to_ascii_lowercase()).or_insert(p);
        }
        Ok(Self(map))
    }

    pub(super) fn get(&self, id: &str) -> Result<&Package> {
        self.0
            .get(&id.to_ascii_lowercase())
            .with_context(|| format!("Visual Studio's manifest has no package {id}"))
    }

    /// Every Visual C++ runtime version, newest first.
    pub fn crt_versions(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .0
            .values()
            .filter_map(|p| {
                p.id.strip_prefix("Microsoft.VC.")?
                    .strip_suffix(".CRT.Headers.base")
                    .map(String::from)
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
        v
    }

    /// The runtime version fetched by default: [`DEFAULT_CRT_VERSION`], or
    /// the one Build Tools installs once Microsoft no longer lists it.
    pub fn default_crt_version(&self) -> Option<String> {
        if let Ok(v) = pick(&self.crt_versions(), DEFAULT_CRT_VERSION, "") {
            return Some(v);
        }
        self.get("Microsoft.VisualCpp.CRT.Headers")
            .ok()?
            .dependencies
            .keys()
            .find_map(|k| {
                k.strip_prefix("Microsoft.VC.")?
                    .strip_suffix(".CRT.Headers.base")
                    .map(String::from)
            })
    }

    /// Every Windows SDK version, newest first.
    pub fn sdk_versions(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .0
            .values()
            .filter_map(|p| {
                let (_, ver) = p.id.split_once("SDK_")?;
                (p.id.starts_with("Win") && ver.starts_with(|c: char| c.is_ascii_digit()))
                    .then(|| ver.to_string())
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
        v.dedup();
        v
    }

    pub(super) fn sdk(&self, version: &str) -> Result<&Package> {
        self.0
            .values()
            .find(|p| p.id.starts_with("Win") && p.id.ends_with(&format!("SDK_{version}")))
            .with_context(|| format!("Visual Studio's manifest has no Windows SDK {version}"))
    }
}

pub(super) fn version_key(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The newest of `versions` that is `want` or starts with `want.`.
pub(super) fn pick(versions: &[String], want: &str, what: &str) -> Result<String> {
    versions
        .iter()
        .find(|v| *v == want || v.starts_with(&format!("{want}.")))
        .cloned()
        .with_context(|| {
            format!(
                "no {what} {want} in Visual Studio's manifest (available: {})",
                versions.join(", ")
            )
        })
}
