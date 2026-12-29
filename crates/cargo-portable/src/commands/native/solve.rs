use anyhow::{Context, Result, ensure};
use cross_sysroot::{
    data::{hex_encode as hex, hex_sha256},
    native::{Archives, CHANNEL, MissingModules, Package, Platform},
};
use rattler_conda_types::{
    EqualityOperator, MatchSpec, Matches, PackageName, RepoDataRecord, Shard, ShardedRepodata,
    StringMatcher, VersionSpec,
};
use rattler_solve::{SolverImpl, SolverTask};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    io::Read,
};

mod discover;

const HINT: &str = "set the provider explicitly in native.modules or the legacy packages list";
const MAX_PROBES: usize = 16;
const MAX_ROUNDS: usize = 3;

pub(super) fn resolve(platform: Platform, request: &super::Request) -> Result<Vec<Package>> {
    let agent = cross_sysroot::download::http_agent()?;
    let channel = CHANNEL;
    let get = |sub: &str, tag: &str| -> Result<Vec<u8>> {
        let url = format!("{channel}/{sub}/{tag}.msgpack.zst");
        let mut body = agent
            .get(&url)
            .call()
            .with_context(|| url.clone())?
            .into_body();
        let mut b = vec![];
        body.as_reader().take(16 << 20).read_to_end(&mut b)?;
        ensure!(b.len() < 16 << 20, "metadata too large: {url}");
        if tag != "repodata_shards" {
            ensure!(hex_sha256(&b) == tag, "shard digest mismatch: {url}")
        }
        let mut out = vec![];
        ruzstd::decoding::StreamingDecoder::new_with_max_window_size(&b[..], 32 << 20)?
            .take(96 << 20)
            .read_to_end(&mut out)?;
        ensure!(out.len() < 96 << 20, "metadata too large: {url}");
        Ok(out)
    };
    let mut indexes = vec![];
    for sub in [platform.subdir, "noarch"] {
        let index: ShardedRepodata = rmp_serde::from_slice(&get(sub, "repodata_shards")?)?;
        ensure!(
            index.info.subdir == sub
                && index.info.shards_base_url.is_empty()
                && index.info.base_url.is_empty()
        );
        indexes.push((sub, index));
    }
    let mut loaded = 0;
    let load = |name: &str| -> Result<Vec<RepoDataRecord>> {
        let mut records = vec![];
        if indexes
            .iter()
            .any(|(_, index)| index.shards.contains_key(name))
        {
            loaded += 1;
            ensure!(loaded <= 100, "native solve exceeds 100 package names");
        }
        for (sub, index) in &indexes {
            let Some(h) = index.shards.get(name) else {
                continue;
            };
            let shard: Shard =
                rmp_serde::from_slice(&get(sub, &hex(h))?).with_context(|| name.to_owned())?;
            for (id, p) in shard.conda_packages {
                if shard.removed.contains(&id) || p.sha256.is_none() {
                    continue;
                }
                ensure!(
                    p.name.as_normalized() == name && p.subdir == *sub,
                    "invalid shard for {name}"
                );
                records.push(RepoDataRecord {
                    url: format!("{channel}/{sub}/{id}").parse()?,
                    identifier: id,
                    package_record: p,
                    channel: Some(channel.into()),
                });
            }
        }
        Ok(records)
    };
    let archives = Archives::for_lock(platform, agent.clone())?;
    complete(
        platform,
        request,
        load,
        |pins| archives.prepare(pins, &request.modules).map(|_| ()),
        |pin| archives.modules(pin),
    )
}

fn pin(x: &RepoDataRecord) -> Result<Package> {
    let p = &x.package_record;
    Ok(Package {
        subdir: p.subdir.to_string(),
        filename: x.identifier.to_string(),
        size: p.size.context("missing package size")?,
        sha256: hex(&p.sha256.context("missing package digest")?),
    })
}

fn solve(
    platform: Platform,
    pool: Vec<&RepoDataRecord>,
    specs: Vec<MatchSpec>,
    fixed: &[RepoDataRecord],
) -> Result<Vec<RepoDataRecord>> {
    let mut task = SolverTask::from_iter([pool.into_iter()]);
    task.specs = specs;
    // Pins restrict the build but don't require the package to be present.
    task.pinned_packages = fixed.iter().collect();
    task.specs.extend(
        fixed
            .iter()
            .map(|r| MatchSpec::from(r.package_record.name.clone())),
    );
    task.virtual_packages = serde_json::from_value(serde_json::json!(platform.virtual_packages()))?;
    Ok(rattler_solve::resolvo::Solver.solve(task)?.records)
}

fn complete(
    platform: Platform,
    request: &super::Request,
    mut load: impl FnMut(&str) -> Result<Vec<RepoDataRecord>>,
    validate: impl Fn(&[Package]) -> Result<()>,
    inspect: impl Fn(&Package) -> Result<BTreeSet<String>>,
) -> Result<Vec<Package>> {
    let mut pool = BTreeMap::new();
    let exact_name = |spec: &MatchSpec| -> Result<String> {
        Ok(spec
            .name
            .as_exact()
            .context("expected an exact package name")?
            .as_normalized()
            .to_owned())
    };
    let roots = request
        .packages
        .iter()
        .map(|x| x.parse::<MatchSpec>())
        .collect::<Result<Vec<_>, _>>()?;
    let mut expand = |names: BTreeSet<PackageName>, fixed: &[RepoDataRecord]| {
        let mut specs = roots.clone();
        specs.extend(names.iter().cloned().map(MatchSpec::from));
        let mut todo = specs
            .iter()
            .map(exact_name)
            .collect::<Result<BTreeSet<_>>>()?;
        while let Some(name) = todo.pop_first() {
            if name.starts_with("__") || pool.contains_key(&name) {
                continue;
            }
            let records = load(&name)?;
            for dep in records.iter().flat_map(|r| &r.package_record.depends) {
                todo.insert(exact_name(&dep.parse()?)?);
            }
            pool.insert(name, records);
        }
        // Most generated names aren't in the shard index. Avoid running a
        // solver over the entire pool for each absent name.
        if names
            .iter()
            .any(|name| pool.get(name.as_normalized()).is_none_or(Vec::is_empty))
        {
            return Ok(Vec::new());
        }
        solve(platform, pool.values().flatten().collect(), specs, fixed)
    };
    let project = |selected: &[RepoDataRecord]| -> Result<Vec<Package>> {
        let mut pins = selected.iter().map(pin).collect::<Result<Vec<_>>>()?;
        pins.sort();
        validate(&pins)?;
        Ok(pins)
    };
    if request.packages.is_empty() {
        return discover::resolve(
            request,
            MissingModules::requested(&request.modules)?,
            Vec::new(),
            expand,
            project,
            inspect,
        );
    }
    let mut selected = expand(BTreeSet::new(), &[])?;
    let mut missing = match project(&selected) {
        Ok(pins) => return Ok(pins),
        Err(err) => err.downcast::<MissingModules>()?,
    };
    if !request.discover.is_empty() {
        // An explicit-only projection can already supply automatic modules.
        // If any are missing, keep the specs, not these provisional builds or
        // their transitive .pc requirements, for the joint root solve.
        if request.discover.iter().any(|m| missing.0.contains_key(m)) {
            selected.clear();
            missing.0.retain(|m, _| request.discover.contains(m));
        }
        return discover::resolve(request, missing, selected, expand, project, inspect);
    }
    // The runtime set is fixed. Inspect its companions just once, even
    // when their .pc files reveal further requirements in later rounds.
    let mut inspected = BTreeMap::new();
    for runtime in &selected {
        let name = runtime.package_record.name.as_normalized();
        let exact_dependency = |dep: &String| {
            let Ok(spec) = dep.parse::<MatchSpec>() else {
                return false;
            };
            matches!(
                spec.version,
                Some(VersionSpec::Exact(EqualityOperator::Equals, _))
            ) && spec.name.as_exact().is_some()
                && matches!(spec.build, Some(StringMatcher::Exact(_)))
                && spec.matches(runtime)
        };
        let devel = format!("{name}-devel");
        for candidate in [name.strip_prefix("lib"), Some(devel.as_str())]
            .into_iter()
            .flatten()
        {
            if candidate.is_empty()
                || selected
                    .iter()
                    .any(|r| r.package_record.name.as_normalized() == candidate)
            {
                continue;
            }
            if !pool.contains_key(candidate) {
                pool.insert(candidate.to_owned(), load(candidate)?);
            }
            for record in &pool[candidate] {
                if !record.package_record.depends.iter().any(exact_dependency) {
                    continue;
                }
                let count = inspected.len();
                if let Entry::Vacant(entry) = inspected.entry(pin(record)?) {
                    ensure!(
                        count < MAX_PROBES,
                        "{missing}; companion discovery exceeds {MAX_PROBES} archives; {HINT}"
                    );
                    let modules = inspect(entry.key())?;
                    entry.insert((record.clone(), modules));
                }
            }
        }
    }
    drop(pool);
    for _ in 0..MAX_ROUNDS {
        for (module, chain) in &missing.0 {
            let mut matches = inspected
                .values()
                .filter(|(_, modules)| modules.contains(module));
            let (provider, _) = matches
                .next()
                .with_context(|| format!("no exact companion for {chain}; {HINT}"))?;
            if let Some((other, _)) = matches.next() {
                anyhow::bail!(
                    "ambiguous providers for {chain}: {} and {}; {HINT}",
                    provider.identifier,
                    other.identifier
                );
            }
            if !selected.contains(provider) {
                ensure!(
                    !selected
                        .iter()
                        .any(|r| r.package_record.name == provider.package_record.name),
                    "conflicting companion builds for {chain}; {HINT}"
                );
                selected.push(provider.clone());
            }
        }
        // An empty pool lets Rattler check the pins without adding runtimes.
        solve(platform, vec![], vec![], &selected).with_context(|| {
            format!("{missing}; companions conflict with the fixed runtime set; {HINT}")
        })?;
        match project(&selected) {
            Ok(pins) => return Ok(pins),
            Err(err) => missing = err.downcast::<MissingModules>()?,
        }
    }
    anyhow::bail!("{missing}; companion discovery exceeded {MAX_ROUNDS} rounds; {HINT}")
}

#[cfg(test)]
mod tests;
