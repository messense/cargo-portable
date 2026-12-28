//! Only prune keys with an explicit generation. Opaque hashes and timestamps
//! cannot distinguish obsolete entries from other usable configurations.

use std::fs::{self, TryLockError};
use std::path::Path;

use anyhow::Result;
use semver::Version;

use super::{Entry, Namespace, PrunePolicy};
use crate::data;

fn old_pack(name: &str) -> bool {
    let Some((date, rest)) = name.split_once('-') else {
        return false;
    };
    date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && date < data::PACK_VERSION
        && data::PARTS.iter().any(|(part, _)| {
            rest.strip_prefix(part)
                .and_then(|s| s.strip_prefix('-'))
                .is_some_and(|id| {
                    data::is_hex_len(id, 16)
                        || id
                            .strip_prefix("unverified-")
                            .is_some_and(|hash| data::is_hex_len(hash, 12))
                })
        })
}

fn stale(key: &str) -> bool {
    let Some((namespace, name)) = key.split_once('/') else {
        return false;
    };
    let Some(ns) = Namespace::parse(namespace) else {
        return false;
    };
    match ns.prune_policy() {
        PrunePolicy::PackDate => return old_pack(name),
        PrunePolicy::Keep => return false,
        PrunePolicy::GeneratorVersion if ns == Namespace::Mingw && name.starts_with("implib/") => {
            return false;
        }
        PrunePolicy::GeneratorVersion => (),
    }

    // VERSION is a release followed by a 16-digit source hash. Rust releases,
    // target versions and input hashes may also occur in the same key.
    let fields = name.split('-').skip(1);
    let mut generations = fields
        .clone()
        .zip(fields.skip(1))
        .filter_map(|(field, hash)| {
            if !data::is_hex_len(hash, 16) {
                return None;
            }
            Some((Version::parse(field).ok()?, hash))
        });
    let Some((version, hash)) = generations.next() else {
        return false;
    };
    let (current, source) = crate::VERSION.rsplit_once('-').unwrap();
    let current = Version::parse(current).unwrap();
    generations.next().is_none() && (version < current || (version == current && hash != source))
}

/// Result of examining one published entry for pruning.
pub enum PruneOutcome {
    Kept,
    Skipped,
    /// Logical file bytes removed, or that would be removed in a dry run.
    Stale(u64),
}

impl Entry {
    /// Return logical file bytes, removing the stale entry unless previewing.
    /// Skip busy or current entries. Publication locks do not protect readers.
    pub fn try_prune(&self, dry_run: bool) -> Result<PruneOutcome> {
        if !data::is_hex_len(&self.digest, 64) || !stale(&self.key) {
            return Ok(PruneOutcome::Kept);
        }
        let Some(lock) = self.open_lock()? else {
            return Ok(PruneOutcome::Skipped);
        };
        match lock.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Ok(PruneOutcome::Skipped),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        if !self.dir.try_exists()? {
            return Ok(PruneOutcome::Skipped);
        }
        self.check_receipt()?;
        let bytes = size(&self.dir)?;
        if !dry_run {
            fs::remove_dir_all(&self.dir)?;
        }
        Ok(PruneOutcome::Stale(bytes))
    }
}

fn size(dir: &Path) -> Result<u64> {
    let mut bytes = 0;
    for item in fs::read_dir(dir)? {
        let item = item?;
        let meta = item.metadata()?;
        if meta.is_dir() {
            bytes += size(&item.path())?;
        } else if meta.is_file() {
            bytes += meta.len();
        }
    }
    Ok(bytes)
}
