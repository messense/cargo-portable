//! Module-only requests. Names are hints; only a verified archive containing
//! the requested .pc file can become a root of the joint solve.
use super::{
    HINT, MAX_PROBES, MAX_ROUNDS, MatchSpec, MissingModules, Package, RepoDataRecord, pin,
};
use anyhow::{Context, Result, bail, ensure};
use rattler_conda_types::PackageName;
use rattler_solve::SolveError;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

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
    mut missing: MissingModules,
    mut selected: Vec<RepoDataRecord>,
    mut solve: impl FnMut(Vec<MatchSpec>, &[RepoDataRecord]) -> Result<Vec<RepoDataRecord>>,
    project: impl Fn(&[RepoDataRecord]) -> Result<Vec<Package>>,
    inspect: impl Fn(&Package) -> Result<BTreeSet<String>>,
) -> Result<Vec<Package>> {
    let direct = MissingModules::requested(&request.modules)?;
    let mut inspected = BTreeMap::new();
    let mut providers = BTreeMap::new();
    for _ in 0..MAX_ROUNDS {
        ensure!(missing.0.len() <= 64, "too many missing modules; {HINT}");
        let mut additions = BTreeMap::new();
        for (module, chain) in &missing.0 {
            // Explicit roots and [] must supply their modules from the solved
            // environment. Only automatic roots and transitive needs can grow it.
            if !request.discover.is_empty()
                && direct.0.contains_key(module)
                && !request.discover.contains(module)
            {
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
                let records = match solve(vec![candidate.into()], &selected) {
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
                let count = inspected.len();
                let files = match inspected.entry(pin(&record)?) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        ensure!(
                            count < MAX_PROBES,
                            "{chain}: discovery exceeds {MAX_PROBES} archives; {HINT}"
                        );
                        let files = inspect(entry.key())?;
                        entry.insert(files)
                    }
                };
                if files.contains(module) {
                    if let Some(other) = found.replace(name.clone()) {
                        bail!("ambiguous providers for {chain}: {other} and {name}; {HINT}");
                    }
                    additions.insert(name, record);
                }
            }
            // Another root may already supply this module (e.g. libssl in
            // openssl). Let projection report what is still missing.
            if let Some(name) = found {
                providers.insert(module.clone(), name);
            }
        }
        ensure!(
            !additions.is_empty(),
            "no verified provider for {missing}; {HINT}"
        );
        // Keep the builds whose manifests we inspected, as well as previous
        // rounds' runtimes. Only new dependencies are free in the joint solve.
        selected.extend(additions.into_values());
        selected = solve(Vec::new(), &selected)
            .with_context(|| format!("incompatible providers for {missing}; {HINT}"))?;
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
