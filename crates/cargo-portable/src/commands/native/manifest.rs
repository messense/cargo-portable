//! Expand shared Cargo metadata into independent, canonical requests.
use anyhow::{Context, Result, ensure};
use cargo_portable::{Libc, Target};
use cross_sysroot::native::Platform;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    #[serde(deserialize_with = "super::lockfile::unique_map")]
    pub modules: BTreeMap<String, Requirement>,
}

impl Request {
    pub fn module_names(&self) -> Vec<String> {
        self.modules.keys().cloned().collect()
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Requirement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    targets: Vec<String>,
    #[serde(default)]
    modules: BTreeMap<String, Declaration>,
    #[serde(default)]
    target: BTreeMap<String, Scope>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    modules: BTreeMap<String, Declaration>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Declaration {
    Version(String),
    Explicit {
        package: String,
        version: Option<String>,
    },
}

fn normalize(modules: BTreeMap<String, Declaration>) -> Result<BTreeMap<String, Requirement>> {
    let mut result = BTreeMap::new();
    for (module, declaration) in modules {
        ensure!(
            !module.is_empty()
                && !module.starts_with('-')
                && module
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)),
            "invalid pkg-config module `{module}`"
        );
        let (package, version) = match declaration {
            Declaration::Version(v) => (None, Some(v)),
            Declaration::Explicit { package, version } => {
                let name = package.trim().to_ascii_lowercase();
                ensure!(
                    !name.is_empty()
                        && !name.starts_with("__")
                        && !name.starts_with('-')
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
                    "expected a package name for `{module}`; put constraints in `version`"
                );
                (Some(name), version)
            }
        };
        let version = match version.as_deref().map(str::trim) {
            None | Some("*") => None,
            Some(v) => {
                let bounds: Vec<_> = v.split(',').map(str::trim).collect();
                ensure!(
                    bounds
                        .iter()
                        .all(|s| s.starts_with(['<', '>', '=', '!', '~'])
                            && !s.trim_start_matches(['<', '>', '=', '!', '~']).is_empty()
                            && !s.contains(['|', ' ', '\t'])),
                    "invalid version `{v}` for `{module}`; use `*`, a comparison such as `>=3,<4`, or {{ package = \"name\" }}"
                );
                Some(bounds.join(","))
            }
        };
        result.insert(module, Requirement { package, version });
    }
    Ok(result)
}

pub(super) fn requests(metadata: &Value) -> Result<BTreeMap<String, Request>> {
    let mut requests = BTreeMap::new();
    if metadata.is_null() {
        return Ok(requests);
    }
    let shared: Shared = serde_json::from_value(metadata.clone())
        .context("expected workspace.metadata.portable.native with `targets` and `modules` (versions or { package, version })")?;
    ensure!(
        !shared.targets.is_empty(),
        "expected at least one native target"
    );
    let common = normalize(shared.modules)?;
    let mut scopes = BTreeMap::new();
    for (selector, scope) in shared.target {
        let key = match selector.as_str() {
            "linux" | "macos" | "windows" => selector.clone(),
            _ => Platform::declared_spec(&Target::parse(&selector)?)?,
        };
        ensure!(
            scopes.insert(key, normalize(scope.modules)?).is_none(),
            "duplicate native selector {selector}"
        );
    }
    let mut matched = BTreeSet::new();
    for name in shared.targets {
        let target = Target::parse(&name)?;
        let spec = Platform::declared_spec(&target)?;
        let os = match target.libc {
            Libc::Glibc(_) => "linux",
            Libc::Darwin => "macos",
            Libc::Msvc => "windows",
            _ => anyhow::bail!("unsupported native lock target {spec}"),
        };
        let mut modules = common.clone();
        for selector in [os, spec.as_str()] {
            if let Some(overrides) = scopes.get(selector) {
                modules.extend(overrides.clone());
                matched.insert(selector.to_owned());
            }
        }
        ensure!(!modules.is_empty(), "expected native modules for {spec}");
        ensure!(
            requests.insert(spec, Request { modules }).is_none(),
            "duplicate native target {name}"
        );
    }
    for selector in scopes.keys() {
        ensure!(
            matched.contains(selector),
            "native selector {selector} matches no declared target"
        );
    }
    Ok(requests)
}

pub(super) fn select<'a>(
    requests: &'a BTreeMap<String, Request>,
    target: &Target,
) -> Result<Option<(&'a String, &'a Request)>> {
    if requests.is_empty() {
        return Ok(None);
    }
    let spec = if target.libc == Libc::Darwin {
        format!("{}.{}", target.triple, target.macos_deployment_version()?)
    } else {
        target.spec()
    };
    let req = requests.get_key_value(&spec);
    if req.is_none() {
        let prefix = format!("{}.", target.triple);
        let available: Vec<_> = requests.keys().filter(|s| s.starts_with(&prefix)).collect();
        ensure!(
            available.is_empty(),
            "no native request for {spec}; declared: {available:?}"
        );
    }
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_overrides_os_overrides_shared_for_the_whole_module() -> Result<()> {
        let mut metadata = json!({
            "targets": ["aarch64-apple-darwin", "aarch64-apple-darwin.12.0", "aarch64-unknown-linux-gnu"],
            "modules": {"openssl": " >=3, <4 "},
            "target": {
                "linux": {"modules": {"alsa": " * "}},
                "macos": {"modules": {"openssl": {"package":"openssl", "version":">=3.5"}}},
                "aarch64-apple-darwin.11.0": {"modules": {"openssl": "*"}}
            }
        });
        let reqs = requests(&metadata)?;
        assert_eq!(
            serde_json::to_value(&reqs["aarch64-apple-darwin.11.0"])?,
            json!({"modules":{"openssl":{}}})
        );
        assert_eq!(
            serde_json::to_value(&reqs["aarch64-apple-darwin.12.0"])?,
            metadata["target"]["macos"]
        );
        assert_eq!(
            serde_json::to_value(&reqs["aarch64-unknown-linux-gnu.2.17"])?,
            json!({"modules":{"alsa":{},"openssl":{"version":">=3,<4"}}})
        );
        assert!(select(&reqs, &Target::parse("aarch64-apple-darwin.13.0")?).is_err());
        metadata["targets"][1] = json!("aarch64-apple-darwin.11.0");
        assert!(requests(&metadata).is_err());
        Ok(())
    }

    #[test]
    fn rejects_legacy_or_ambiguous_declarations() {
        for bad in [
            json!("3"),
            json!("openssl >=3"),
            json!([]),
            json!(["openssl"]),
            json!({"package":"openssl >=3"}),
            json!({"version":"*"}),
        ] {
            assert!(
                requests(
                    &json!({"targets":["aarch64-unknown-linux-gnu"],"modules":{"openssl":bad}})
                )
                .is_err(),
                "{bad}"
            );
        }
        assert!(
            requests(&json!({"aarch64-unknown-linux-gnu":{"pkg-config":["openssl"]}})).is_err()
        );
    }
}
