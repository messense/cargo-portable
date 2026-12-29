//! Portable.lock is replaced as a unit, but freshness is per target ABI.
use super::Request;
use anyhow::{Context, Result};
use cargo_portable::Target;
use cross_sysroot::native::{Package, Platform};
use serde::{Deserialize, Serialize, de};
use std::{collections::BTreeMap, fmt, fs, path::Path};

const VERSION: u32 = 3;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    virtual_packages: Vec<String>,
    request: Request,
    packages: Vec<Package>,
}

impl Entry {
    fn matches(&self, platform: Platform, request: &Request) -> bool {
        self.virtual_packages == platform.virtual_packages() && self.request == *request
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Lock {
    version: u32,
    #[serde(deserialize_with = "unique_map")]
    targets: BTreeMap<String, Entry>,
}

// A normal map deserializer silently keeps the last duplicate key.
pub(super) fn unique_map<'de, D: de::Deserializer<'de>, V: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<String, V>, D::Error> {
    struct Unique<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> de::Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("unique Portable.lock keys")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((key, entry)) = map.next_entry::<String, V>()? {
                if entries.insert(key.clone(), entry).is_some() {
                    return Err(de::Error::custom(format!(
                        "duplicate Portable.lock key {key}"
                    )));
                }
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}

fn read(path: &Path) -> Result<Lock> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Lock {
                version: VERSION,
                targets: BTreeMap::new(),
            });
        }
        Err(e) => return Err(e.into()),
    };
    #[derive(Deserialize)]
    struct Header {
        version: u32,
    }
    match serde_json::from_slice::<Header>(&bytes)?.version {
        VERSION => {
            let lock: Lock = serde_json::from_slice(&bytes)?;
            for key in lock.targets.keys() {
                anyhow::ensure!(
                    *key == Platform::declared_spec(&Target::parse(key)?)?,
                    "noncanonical target {key}"
                );
            }
            Ok(lock)
        }
        v @ (1 | 2) => anyhow::bail!(
            "Portable.lock version {v} is obsolete; update `native.modules`, move the old Portable.lock aside and run `cargo portable native lock` to generate version {VERSION}"
        ),
        v => anyhow::bail!("unsupported Portable.lock version {v}"),
    }
}

pub(super) fn read_entry(
    workspace: &Path,
    spec: &str,
    req: &Request,
) -> Result<(Platform, Vec<Package>)> {
    let platform = Platform::for_target(&Target::parse(spec)?)?;
    let mut lock = read(&workspace.join("Portable.lock")).context("invalid Portable.lock")?;
    let entry = lock.targets.remove(spec).filter(|e| e.matches(platform, req))
        .with_context(|| format!("missing or stale Portable.lock for {spec}; run `cargo portable native lock --target {spec}`"))?;
    platform.check_packages(&entry.packages)?;
    Ok((platform, entry.packages))
}

#[cfg(feature = "native-lock")]
pub(super) fn update(
    workspace: &Path,
    requests: BTreeMap<String, Request>,
    target: Option<&Target>,
) -> Result<()> {
    use anyhow::ensure;

    ensure!(
        !requests.is_empty(),
        "no native targets declared in workspace.metadata.portable.native"
    );
    let only = target.map(Platform::declared_spec).transpose()?;
    if let Some(spec) = &only {
        ensure!(requests.contains_key(spec), "no native request for {spec}");
    }
    // Lock a stable sibling, not the inode replaced by atomic publication.
    let dir = workspace.join("target");
    fs::create_dir_all(&dir)?;
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(".cargo-portable-native.lock"))?;
    guard.lock()?;
    let path = workspace.join("Portable.lock");
    let mut lock = read(&path).context("invalid Portable.lock")?;
    if only.is_none() {
        lock.targets.retain(|spec, _| requests.contains_key(spec));
    }
    for (spec, request) in requests {
        let platform = Platform::for_target(&Target::parse(&spec)?)?;
        let current = lock.targets.get(&spec).is_some_and(|e| {
            e.matches(platform, &request) && platform.check_packages(&e.packages).is_ok()
        });
        if let Some(chosen) = &only {
            if chosen != &spec {
                if !current {
                    eprintln!(
                        "Native lock for {spec} is missing or stale; run `cargo portable native lock`"
                    );
                }
                continue;
            }
        } else if current {
            continue;
        }
        let packages =
            super::solve::resolve(platform, &request).with_context(|| format!("solving {spec}"))?;
        eprintln!("Resolved {} native packages for {spec}", packages.len());
        lock.targets.insert(
            spec,
            Entry {
                virtual_packages: platform.virtual_packages(),
                request,
                packages,
            },
        );
    }
    let mut bytes = serde_json::to_vec_pretty(&lock)?;
    bytes.push(b'\n');
    crate::atomic_file::write_if_changed(&path, &bytes, false)?;
    eprintln!(
        "Locked {} native targets in {}",
        lock.targets.len(),
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::native::{check_lock, manifest};
    use serde_json::json;

    #[test]
    fn shared_requests_reuse_pins_only_for_the_matching_abi() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Portable.lock");
        for version in [1, 2] {
            fs::write(&path, json!({"version":version}).to_string())?;
            assert!(
                read(&path)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("cargo portable native lock")
            );
        }
        let fixture = include_bytes!("../../../../../tests/fixtures/native-lock/Portable.lock");
        fs::write(&path, fixture)?;
        let arm = Target::parse("aarch64-unknown-linux-gnu")?;
        let x86 = Target::parse("x86_64-unknown-linux-gnu")?;
        let metadata = json!({
            "targets": [arm.triple, x86.triple],
            "modules": {"openssl": ">=3,<4"},
            "target": {
                "linux": {"modules": {"alsa": "*"}},
                (x86.triple.clone()): {"modules": {"libuv": "*"}}
            }
        });
        assert!(check_lock(&metadata, &arm, dir.path())?);
        assert!(check_lock(&metadata, &x86, dir.path()).is_err());
        assert!(
            check_lock(
                &metadata,
                &Target::parse("aarch64-unknown-linux-gnu.2.28")?,
                dir.path()
            )
            .is_err()
        );
        assert_eq!(fs::read(&path)?, fixture);

        let mut lock = read(&path)?;
        let mut requests = manifest::requests(&metadata)?;
        let request = requests.remove(&x86.spec()).unwrap();
        assert_eq!(request.module_names(), ["alsa", "libuv", "openssl"]);
        lock.targets.insert(
            x86.spec(),
            Entry {
                virtual_packages: Platform::for_target(&x86)?.virtual_packages(),
                request,
                packages: read(&path)?.targets.remove(&arm.spec()).unwrap().packages,
            },
        );
        fs::write(&path, serde_json::to_vec(&lock)?)?;
        assert!(check_lock(&metadata, &arm, dir.path())?);
        assert!(
            check_lock(&metadata, &x86, dir.path())
                .unwrap_err()
                .to_string()
                .contains("linux-aarch64")
        );
        #[cfg(feature = "native-lock")]
        {
            update(dir.path(), requests, None)?;
            let pruned = read(&path)?;
            assert_eq!(pruned.targets.len(), 1);
            assert!(pruned.targets[&arm.spec()].packages == lock.targets[&arm.spec()].packages);
        }
        Ok(())
    }
}
