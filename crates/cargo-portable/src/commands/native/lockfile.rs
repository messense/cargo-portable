//! Portable.lock is replaced as a unit, but freshness is per target ABI.
use super::Request;
use anyhow::{Context, Result};
use cargo_portable::Target;
use cross_sysroot::native::{Package, Platform};
use serde::{Deserialize, Serialize, de};
use std::{collections::BTreeMap, fmt, fs, path::Path};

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
    #[serde(deserialize_with = "read_targets")]
    targets: BTreeMap<String, Entry>,
}

// A normal map deserializer silently keeps the last duplicate key.
fn read_targets<'de, D: de::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, Entry>, D::Error> {
    struct Targets;
    impl<'de> de::Visitor<'de> for Targets {
        type Value = BTreeMap<String, Entry>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("native targets")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((key, entry)) = map.next_entry::<String, Entry>()? {
                let target = Target::parse(&key).map_err(de::Error::custom)?;
                if key != Platform::declared_spec(&target).map_err(de::Error::custom)?
                    || entries.insert(key.clone(), entry).is_some()
                {
                    return Err(de::Error::custom(format!(
                        "duplicate or noncanonical target {key}"
                    )));
                }
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Targets)
}

fn read(path: &Path) -> Result<Lock> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Lock {
                version: 2,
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
        1 => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Legacy {
                #[serde(rename = "version")]
                _version: u32,
                target: String,
                virtual_packages: Vec<String>,
                request: Request,
                packages: Vec<Package>,
            }
            let old: Legacy = serde_json::from_slice(&bytes)?;
            let target = Target::parse(&old.target)?;
            let mut entry = Entry {
                virtual_packages: old.virtual_packages,
                request: old.request,
                packages: old.packages,
            };
            entry.request.normalize()?;
            Ok(Lock {
                version: 2,
                targets: BTreeMap::from([(target.spec(), entry)]),
            })
        }
        2 => Ok(serde_json::from_slice(&bytes)?),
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
    fn shared_requests_reuse_legacy_pins_only_for_the_matching_abi() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Portable.lock");
        let legacy = include_bytes!("../../../../../tests/fixtures/native-lock/Portable.lock");
        fs::write(&path, legacy)?;
        let arm = Target::parse("aarch64-unknown-linux-gnu")?;
        let x86 = Target::parse("x86_64-unknown-linux-gnu")?;
        let metadata = json!({
            "targets": [arm.triple, x86.triple],
            "modules": {"openssl": "openssl >=3,<4"},
            "target": {
                "linux": {"modules": {"alsa": "alsa-lib"}},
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
        assert_eq!(fs::read(&path)?, legacy);

        let mut lock = read(&path)?;
        let mut requests = manifest::requests(&metadata)?;
        let request = requests.remove(&x86.spec()).unwrap();
        assert_eq!(request.modules, ["alsa", "libuv", "openssl"]);
        assert_eq!(request.discover, ["libuv"]);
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
