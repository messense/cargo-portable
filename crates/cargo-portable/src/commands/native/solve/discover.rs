//! Names are hints; only a verified archive containing
//! the requested .pc file can become a root of the joint solve.
use super::{ArchiveInputs, MissingModules, Package, RepoDataRecord, Resolver, pin};
use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::native::MissingDevelopment;
use rattler_conda_types::{
    EqualityOperator, MatchSpec, Matches, PackageName, ParseStrictness, StringMatcher, VersionSpec,
};
use rattler_solve::SolveError;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

const HINT: &str = "choose a provider in Cargo.toml under [workspace.metadata.portable.native] and rerun `cargo portable native lock`";
const MAX_PROBES: usize = 16;
const MAX_ROUNDS: usize = 3;

impl Resolver<'_> {
    fn probe(
        &mut self,
        roots: &[MatchSpec],
        selected: &[RepoDataRecord],
        spec: &MatchSpec,
    ) -> Result<Option<RepoDataRecord>> {
        let name = spec
            .name
            .as_exact()
            .context("expected exact candidate name")?;
        if selected.iter().any(|r| &r.package_record.name == name) {
            return Ok(None);
        }
        let mut specs = roots.to_vec();
        specs.push(spec.clone());
        match self.solve(specs, selected) {
            Ok(records) => Ok(records.into_iter().find(|r| &r.package_record.name == name)),
            Err(e)
                if matches!(
                    e.downcast_ref::<SolveError>(),
                    Some(SolveError::Unsolvable(_))
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

fn with_devel(name: &str) -> [String; 2] {
    [name.to_owned(), format!("{name}-devel")]
}

fn library_stem(name: &str) -> &str {
    name.strip_prefix("lib").unwrap_or(name)
}

fn module_candidates(module: &str) -> BTreeSet<String> {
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
        names.extend(with_devel(&format!("{base}{major}")));
    }
    for s in [name.as_str(), stem, stem.split('-').next().unwrap()] {
        if s.is_empty() || s.starts_with("__") {
            continue;
        }
        names.extend(with_devel(s));
        names.insert(format!("{s}-lib"));
        let short = library_stem(s);
        if short == s {
            names.insert(format!("lib{s}"));
        } else if !short.is_empty() {
            names.insert(short.to_owned());
        }
    }
    names
}

fn development_candidates(name: &str) -> BTreeSet<String> {
    let stem = library_stem(name);
    let mut names = BTreeSet::from(with_devel(stem));
    names.insert(format!("{name}-devel"));
    names.insert(format!("{stem}-tools"));
    names
}

impl Resolver<'_> {
    // A shared input needs one verified supplier, not a separate one per requester.
    fn development(
        &mut self,
        needed: MissingDevelopment,
        selected: &[RepoDataRecord],
    ) -> Result<Vec<RepoDataRecord>> {
        let mut suppliers: BTreeMap<_, Option<RepoDataRecord>> = needed
            .0
            .values()
            .flatten()
            .map(|input| (input, None))
            .collect();
        ensure!(
            suppliers.len() <= 64,
            "too many missing development inputs: {needed}"
        );
        for (file, inputs) in &needed.0 {
            let owner = selected
                .iter()
                .find(|r| r.identifier.to_string() == *file)
                .context("unknown module owner")?;
            for hint in development_candidates(owner.package_record.name.as_normalized()) {
                let Ok(candidate) = hint.parse::<PackageName>() else {
                    continue;
                };
                let Some(record) = self.probe(&[], selected, &MatchSpec::from(candidate))? else {
                    continue;
                };
                // Name similarity alone is insufficient. Require an exact runtime build.
                if !record.package_record.depends.iter().any(|dep| {
                    dep.parse::<MatchSpec>().is_ok_and(|s| {
                        s.matches(owner)
                            && matches!(
                                s.version,
                                Some(VersionSpec::Exact(EqualityOperator::Equals, _))
                            )
                            && matches!(s.build, Some(StringMatcher::Exact(_)))
                    })
                }) {
                    continue;
                }
                let archive = self.inputs(&record, true)?;
                for input in inputs.iter().filter(|input| archive.provides(input)) {
                    let supplier = suppliers
                        .get_mut(input)
                        .unwrap()
                        .get_or_insert_with(|| record.clone());
                    ensure!(
                        supplier.identifier == record.identifier,
                        "ambiguous development providers for {} required by {file}",
                        input.path()
                    );
                }
            }
        }
        let mut extra = BTreeMap::new();
        for (input, supplier) in suppliers {
            let Some(record) = supplier else {
                bail!(
                    "no matching development package for {}; choose a different provider version or use --native-prefix without a lock",
                    input.path()
                );
            };
            extra.insert(record.package_record.name.clone(), record);
        }
        Ok(extra.into_values().collect())
    }

    fn inputs(&mut self, record: &RepoDataRecord, speculative: bool) -> Result<&ArchiveInputs> {
        match self.inspected.entry(pin(record)?) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                if speculative {
                    self.probes += 1;
                    ensure!(
                        self.probes <= MAX_PROBES,
                        "{}: discovery exceeds {MAX_PROBES} archives; {HINT}",
                        record.identifier
                    );
                }
                let files = (self.inspect)(entry.key())?;
                Ok(entry.insert(files))
            }
        }
    }

    pub(super) fn resolve(
        mut self,
        request: &super::super::Request,
        validate: impl Fn(&[Package]) -> Result<()>,
    ) -> Result<Vec<Package>> {
        let project = |selected: &[RepoDataRecord]| -> Result<Vec<Package>> {
            let mut pins = selected.iter().map(pin).collect::<Result<Vec<_>>>()?;
            pins.sort();
            validate(&pins)?;
            Ok(pins)
        };
        let mut missing = MissingModules(
            request
                .modules
                .keys()
                .map(|m| (m.clone(), m.clone()))
                .collect(),
        );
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
                for name in module_candidates(module) {
                    let Ok(candidate) = name.parse::<PackageName>() else {
                        continue;
                    };
                    let mut spec = MatchSpec::from(candidate);
                    spec.version = versions.get(module).cloned();
                    let Some(record) = self.probe(&roots, &selected, &spec)? else {
                        continue;
                    };
                    if self.inputs(&record, true)?.has_module(module)
                        && let Some(other) = found.replace(spec)
                    {
                        bail!(
                            "ambiguous providers for {chain}: {} and {name}; choose one in Cargo.toml, e.g. modules.\"{module}\" = {{ package = \"{name}\" }}",
                            other.name,
                        );
                    }
                }
                if let Some(spec) = found {
                    additions.insert(module.clone(), spec);
                    versions.remove(module);
                }
            }
            if additions.is_empty()
                && let Some(module) = missing.0.keys().next()
            {
                bail!(
                    "no verified provider for {missing}; {HINT}. Set modules.\"{module}\" = {{ package = \"<package containing {module}.pc>\" }}"
                );
            }
            // An unrelated name (libcrypto in openssl) may belong to another
            // root. Learn its owner before fixing any builds, then solve again
            // with all bounds. Unbounded aliases need only pass projection.
            if !versions.is_empty() {
                let roots = self.solve(additions.values().cloned().collect(), &selected)?;
                for (module, version) in std::mem::take(&mut versions) {
                    let mut owner = None;
                    for record in &roots {
                        let name = &record.package_record.name;
                        if additions
                            .values()
                            .any(|spec| spec.name.as_exact() == Some(name))
                            && self.inputs(record, false)?.has_module(&module)
                        {
                            ensure!(
                                owner.replace(name.clone()).is_none(),
                                "ambiguous providers for {module}; {HINT}"
                            );
                        }
                    }
                    let mut spec = MatchSpec::from(owner.with_context(|| {
                        format!("no verified provider for {module} matching {version}; {HINT}")
                    })?);
                    spec.version = Some(version);
                    additions.insert(module, spec);
                }
            }
            // Probes establish provider names, not compatible builds. Only
            // previous rounds are fixed; verify the actual winners as well.
            selected = self
                .solve(additions.values().cloned().collect(), &selected)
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
                    self.inputs(record, false)?.has_module(&module),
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
            let pins = match project(&selected) {
                Ok(pins) => pins,
                Err(err) if err.is::<MissingDevelopment>() => {
                    let needed = err.downcast::<MissingDevelopment>()?;
                    // Only project the split build inputs. Their tools (e.g. Python
                    // for GLib) must be jointly solvable but are never executed.
                    selected.extend(self.development(needed, &selected)?);
                    self.solve(vec![], &selected)
                        .context("incompatible development packages")?;
                    project(&selected)?
                }
                Err(err) => {
                    missing = err.downcast::<MissingModules>()?;
                    continue;
                }
            };
            for (module, name) in providers {
                eprintln!("Discovered {module} in {name}");
            }
            return Ok(pins);
        }
        bail!("{missing}; discovery exceeded {MAX_ROUNDS} rounds; {HINT}")
    }
}
