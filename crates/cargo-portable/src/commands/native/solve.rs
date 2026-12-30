use anyhow::{Context, Result, ensure};
use cross_sysroot::{
    data::{hex_encode as hex, hex_sha256},
    native::{ArchiveInputs, Archives, CHANNEL, MissingModules, Package, Platform},
};
use rattler_conda_types::{MatchSpec, RepoDataRecord, Shard, ShardedRepodata};
use rattler_solve::{SolverImpl, SolverTask};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

mod discover;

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
    let modules = request.module_names();
    complete(
        platform,
        request,
        load,
        |pins| archives.prepare(pins, &modules).map(|_| ()),
        |pin| archives.inputs(pin),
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

fn solve_once(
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
    inspect: impl Fn(&Package) -> Result<ArchiveInputs>,
) -> Result<Vec<Package>> {
    Resolver {
        platform,
        load: &mut load,
        inspect: &inspect,
        pool: BTreeMap::new(),
        pending: BTreeMap::new(),
        inspected: BTreeMap::new(),
        probes: 0,
    }
    .resolve(request, validate)
}

struct DeferredDependency {
    owner: String,
    // A loaded shard stays in its original order until resolution finishes.
    record: usize,
    spec: String,
}

struct Resolver<'a> {
    platform: Platform,
    load: &'a mut dyn FnMut(&str) -> Result<Vec<RepoDataRecord>>,
    inspect: &'a dyn Fn(&Package) -> Result<ArchiveInputs>,
    pool: BTreeMap<String, Vec<RepoDataRecord>>,
    pending: BTreeMap<String, Vec<DeferredDependency>>,
    inspected: BTreeMap<Package, ArchiveInputs>,
    probes: usize,
}

fn exact_name(spec: &MatchSpec) -> Result<String> {
    Ok(spec
        .name
        .as_exact()
        .context("expected an exact package name")?
        .as_normalized()
        .to_owned())
}

impl Resolver<'_> {
    // Delay edges to unloaded shards, not entire versions. If the solver
    // picks a build with a delayed edge, restore it for every build and
    // solve again. Only a solution with all its dependencies can escape.
    fn solve(
        &mut self,
        specs: Vec<MatchSpec>,
        fixed: &[RepoDataRecord],
    ) -> Result<Vec<RepoDataRecord>> {
        let pool = &mut self.pool;
        let pending = &mut self.pending;
        let mut todo = specs
            .iter()
            .map(exact_name)
            .collect::<Result<BTreeSet<_>>>()?;
        loop {
            while let Some(name) = todo.pop_first() {
                if pool.contains_key(&name) {
                    continue;
                }
                let mut records = (self.load)(&name)?;
                for (i, record) in records.iter_mut().enumerate() {
                    let deps = &mut record.package_record.depends;
                    for dep in std::mem::take(deps) {
                        let key = exact_name(&dep.parse()?)?;
                        if key.starts_with("__") || key == name || pool.contains_key(&key) {
                            deps.push(dep);
                        } else {
                            pending.entry(key).or_default().push(DeferredDependency {
                                owner: name.clone(),
                                record: i,
                                spec: dep,
                            });
                        }
                    }
                }
                for edge in pending.remove(&name).unwrap_or_default() {
                    pool.get_mut(&edge.owner).unwrap()[edge.record]
                        .package_record
                        .depends
                        .push(edge.spec);
                }
                pool.insert(name, records);
            }
            if specs
                .iter()
                .filter_map(|s| s.name.as_exact())
                .any(|name| pool[name.as_normalized()].is_empty())
            {
                return Ok(Vec::new());
            }
            let selected = solve_once(
                self.platform,
                pool.values().flatten().collect(),
                specs.clone(),
                fixed,
            )?;
            let urls: BTreeSet<_> = selected.iter().map(|r| &r.url).collect();
            for (name, edges) in pending.iter() {
                if edges
                    .iter()
                    .any(|edge| urls.contains(&pool[&edge.owner][edge.record].url))
                {
                    todo.insert(name.clone());
                }
            }
            if todo.is_empty() {
                return Ok(selected);
            }
        }
    }
}

#[cfg(test)]
mod tests;
