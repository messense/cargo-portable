//! Names are hints; only a verified archive containing
//! the requested .pc file can become a root of the joint solve.
use super::{MissingModules, Package, RepoDataRecord, pin};
use anyhow::{Context, Result, bail, ensure};
use rattler_conda_types::{MatchSpec, PackageName, ParseStrictness, VersionSpec};
use rattler_solve::SolveError;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

const HINT: &str = "set the provider in native.modules with { package = \"name\" }";
const MAX_PROBES: usize = 16;
const MAX_ROUNDS: usize = 3;

fn candidates(module: &str) -> BTreeSet<String> {
    let name = module.to_ascii_lowercase();
    let stem = name
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
        .trim_end_matches('-');
    let mut names = BTreeSet::new();
    // Some versioned modules retain the ABI major in the package name.
    if let Some((base, version)) = name.rsplit_once('-')
        && let Some((major, _)) = version.split_once('.')
        && !major.is_empty()
        && major.bytes().all(|b| b.is_ascii_digit())
    {
        names.insert(format!("{base}{major}"));
        names.insert(format!("{base}{major}-devel"));
    }
    for s in [name.as_str(), stem, stem.split('-').next().unwrap()] {
        if s.is_empty() || s.starts_with("__") {
            continue;
        }
        names.insert(s.to_owned());
        names.insert(format!("{s}-lib"));
        names.insert(format!("{s}-devel"));
        if let Some(short) = s.strip_prefix("lib") {
            if !short.is_empty() {
                names.insert(short.to_owned());
            }
        } else {
            names.insert(format!("lib{s}"));
        }
    }
    names
}

pub(super) fn resolve(
    request: &super::super::Request,
    mut solve: impl FnMut(Vec<MatchSpec>, &[RepoDataRecord]) -> Result<Vec<RepoDataRecord>>,
    project: impl Fn(&[RepoDataRecord]) -> Result<Vec<Package>>,
    inspect: impl Fn(&Package) -> Result<BTreeSet<String>>,
) -> Result<Vec<Package>> {
    let mut missing = MissingModules::requested(&request.module_names())?;
    let mut selected: Vec<RepoDataRecord> = Vec::new();
    let mut additions = BTreeMap::new();
    let mut versions = BTreeMap::new();
    for (module, req) in &request.modules {
        let version = req
            .version
            .as_deref()
            .map(|v| VersionSpec::from_str(v, ParseStrictness::Strict))
            .transpose()
            .with_context(|| format!("invalid package version for {module}"))?;
        if let Some(name) = &req.package {
            let mut spec = MatchSpec::from(name.parse::<PackageName>()?);
            spec.version = version;
            additions.insert(module.clone(), spec);
        } else if let Some(version) = version {
            versions.insert(module.clone(), version);
        }
    }
    let mut inspected = BTreeMap::new();
    let mut provides = |record: &RepoDataRecord, module: &str| -> Result<bool> {
        let count = inspected.len();
        let files = match inspected.entry(pin(record)?) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                ensure!(
                    count < MAX_PROBES,
                    "{module}: discovery exceeds {MAX_PROBES} archives; {HINT}"
                );
                let files = inspect(entry.key())?;
                entry.insert(files)
            }
        };
        Ok(files.contains(module))
    };
    let mut providers = BTreeMap::new();
    for _ in 0..MAX_ROUNDS {
        ensure!(missing.0.len() <= 64, "too many missing modules; {HINT}");
        // Probe against explicit constraints, never another candidate's provisional build.
        let roots: Vec<_> = additions.values().cloned().collect();
        for (module, chain) in &missing.0 {
            if additions.contains_key(module) {
                continue;
            }
            let mut found = None;
            for name in candidates(module) {
                if selected
                    .iter()
                    .any(|r| r.package_record.name.as_normalized() == name)
                {
                    continue;
                }
                let Ok(candidate) = name.parse::<PackageName>() else {
                    continue;
                };
                let mut spec = MatchSpec::from(candidate);
                spec.version = versions.get(module).cloned();
                let mut probe = roots.clone();
                probe.push(spec.clone());
                let records = match solve(probe, &selected) {
                    Ok(records) => records,
                    Err(e)
                        if matches!(
                            e.downcast_ref::<SolveError>(),
                            Some(SolveError::Unsolvable(_))
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let Some(record) = records
                    .into_iter()
                    .find(|r| r.package_record.name.as_normalized() == name)
                else {
                    continue;
                };
                if provides(&record, module)?
                    && let Some(other) = found.replace(spec)
                {
                    bail!(
                        "ambiguous providers for {chain}: {} and {name}; {HINT}",
                        other.name
                    );
                }
            }
            // Another root may already supply this module (e.g. libssl in
            // openssl). Let projection report what is still missing.
            if let Some(spec) = found {
                additions.insert(module.clone(), spec);
            } else if let Some(version) = versions.get(module) {
                bail!("no verified provider for {chain} matching {version}; {HINT}");
            }
        }
        ensure!(
            !additions.is_empty(),
            "no verified provider for {missing}; {HINT}"
        );
        // Probes establish provider names, not compatible builds. Only
        // previous rounds are fixed; verify the actual winners as well.
        selected = solve(additions.values().cloned().collect(), &selected)
            .with_context(|| format!("incompatible providers for {missing}; {HINT}"))?;
        for (module, spec) in std::mem::take(&mut additions) {
            let name = spec
                .name
                .as_exact()
                .context("expected an exact provider name")?;
            let record = selected
                .iter()
                .find(|r| &r.package_record.name == name)
                .with_context(|| {
                    format!("missing provider {} for {module}", name.as_normalized())
                })?;
            ensure!(
                provides(record, &module)?,
                "{} does not provide {module}; {HINT}",
                record.identifier
            );
            if !request
                .modules
                .get(&module)
                .is_some_and(|r| r.package.is_some())
            {
                providers.insert(module, name.as_normalized().to_owned());
            }
        }
        match project(&selected) {
            Ok(pins) => {
                for (module, name) in providers {
                    eprintln!("Discovered {module} in {name}");
                }
                return Ok(pins);
            }
            Err(err) => missing = err.downcast::<MissingModules>()?,
        }
    }
    bail!("{missing}; discovery exceeded {MAX_ROUNDS} rounds; {HINT}")
}
