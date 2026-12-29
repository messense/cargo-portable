//! Expand shared Cargo metadata into independent, canonical requests.
use anyhow::{Context, Result, ensure};
use cargo_portable::{Libc, Target};
use cross_sysroot::native::{MissingModules, Platform};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(rename = "pkg-config")]
    pub modules: Vec<String>,
    // Mixed requests may discover additional roots after solving explicit ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discover: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    targets: Vec<String>,
    #[serde(default)]
    modules: BTreeMap<String, Provider>,
    #[serde(default)]
    target: BTreeMap<String, Scope>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    modules: BTreeMap<String, Provider>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Provider {
    Spec(String),
    Packages(Vec<String>),
    Explicit { package: String },
}

impl Request {
    pub(super) fn normalize(&mut self) -> Result<()> {
        for list in [&mut self.packages, &mut self.modules, &mut self.discover] {
            for value in list.iter_mut() {
                *value = value.trim().to_owned();
                ensure!(
                    !value.is_empty() && !value.starts_with('-'),
                    "invalid native requirement `{value}`"
                );
            }
            list.sort();
            list.dedup();
        }
        let direct = MissingModules::requested(&self.modules)?;
        ensure!(
            self.discover.iter().all(|m| direct.0.contains_key(m)),
            "unknown discovery module"
        );
        // The legacy module-only form already means discover every root.
        if self.packages.is_empty() && self.discover.len() == direct.0.len() {
            self.discover.clear();
        }
        Ok(())
    }

    fn add(&mut self, modules: &BTreeMap<String, Provider>) -> Result<()> {
        for (module, provider) in modules {
            ensure!(
                !module.is_empty()
                    && module
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b)),
                "invalid pkg-config module `{module}`"
            );
            match provider {
                Provider::Spec(s) if s.trim() == "*" => self.discover.push(module.clone()),
                Provider::Spec(s) if s.trim_start().starts_with(['<', '>', '=']) => {
                    self.discover.push(module.clone());
                    for bound in s.split(',').map(str::trim) {
                        ensure!(
                            bound.starts_with(['<', '>', '=']),
                            "invalid module constraint `{s}`"
                        );
                        self.modules.push(format!("{module} {bound}"));
                    }
                    continue;
                }
                Provider::Spec(s) | Provider::Explicit { package: s } => {
                    self.packages.push(s.clone())
                }
                Provider::Packages(specs) => self.packages.extend_from_slice(specs),
            }
            self.modules.push(module.clone());
        }
        Ok(())
    }
}

pub(super) fn requests(metadata: &Value) -> Result<BTreeMap<String, Request>> {
    let mut requests = BTreeMap::new();
    if metadata.is_null() {
        return Ok(requests);
    }
    if metadata.get("targets").is_some() {
        let shared: Shared = serde_json::from_value(metadata.clone())
            .context("invalid workspace.metadata.portable.native")?;
        ensure!(
            !shared.targets.is_empty(),
            "expected at least one native target"
        );
        for name in shared.targets {
            let target = Target::parse(&name)?;
            let mut req = Request::default();
            req.add(&shared.modules)?;
            ensure!(
                requests
                    .insert(Platform::declared_spec(&target)?, req)
                    .is_none(),
                "duplicate native target {name}"
            );
        }
        for (selector, scope) in shared.target {
            if matches!(selector.as_str(), "linux" | "macos" | "windows") {
                let mut matched = false;
                for (spec, req) in &mut requests {
                    if matches!(
                        (selector.as_str(), Target::parse(spec)?.libc),
                        ("macos", Libc::Darwin)
                            | ("linux", Libc::Glibc(_))
                            | ("windows", Libc::Msvc)
                    ) {
                        req.add(&scope.modules)?;
                        matched = true;
                    }
                }
                ensure!(
                    matched,
                    "native selector {selector} matches no declared target"
                );
            } else {
                let spec = Platform::declared_spec(&Target::parse(&selector)?)?;
                requests
                    .get_mut(&spec)
                    .with_context(|| {
                        format!("native selector {selector} matches no declared target")
                    })?
                    .add(&scope.modules)?;
            }
        }
        for req in requests.values_mut() {
            ensure!(
                !req.packages.is_empty() || !req.discover.is_empty(),
                "native modules need at least one provider or '*' for discovery"
            );
        }
    } else {
        for (key, value) in metadata
            .as_object()
            .context("expected workspace.metadata.portable.native table")?
        {
            let target = Target::parse(key)?;
            let req = serde_json::from_value(value.clone())
                .with_context(|| format!("invalid native request for {key}"))?;
            ensure!(
                requests
                    .insert(Platform::declared_spec(&target)?, req)
                    .is_none(),
                "duplicate native target {key}"
            );
        }
    }
    for (spec, req) in &mut requests {
        req.normalize()
            .with_context(|| format!("invalid native request for {spec}"))?;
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
    fn os_scopes_and_deployment_floors_are_independent() -> Result<()> {
        let mut metadata = json!({
            "targets": ["aarch64-apple-darwin", "x86_64-apple-darwin", "aarch64-unknown-linux-gnu"],
            "modules": {"openssl": " * "},
            "target": {
                "linux": {"modules": {"alsa": " >=1, <2 "}},
                "macos": {"modules": {"libuv": "*"}},
                "x86_64-apple-darwin.10.12": {"modules": {"libpng": "*"}}
            }
        });
        let reqs = requests(&metadata)?;
        assert_eq!(
            reqs["aarch64-apple-darwin.11.0"].modules,
            ["libuv", "openssl"]
        );
        assert_eq!(
            reqs["x86_64-apple-darwin.10.12"].modules,
            ["libpng", "libuv", "openssl"]
        );
        let linux = &reqs["aarch64-unknown-linux-gnu.2.17"];
        assert!(linux.packages.is_empty());
        assert_eq!(linux.modules, ["alsa <2", "alsa >=1", "openssl"]);
        assert!(select(&reqs, &Target::parse("aarch64-apple-darwin.12.0")?).is_err());
        metadata["targets"][2] = json!("aarch64-apple-darwin.11.0");
        assert!(requests(&metadata).is_err());
        Ok(())
    }
}
