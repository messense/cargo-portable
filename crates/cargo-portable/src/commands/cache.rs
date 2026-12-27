//! `cargo portable cache` subcommand implementation.

use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use cargo_portable::cross_sysroot;

use crate::cli::CacheCommand;

pub(crate) fn run(command: CacheCommand) -> Result<ExitCode> {
    use cross_sysroot::cache;
    if command == CacheCommand::Dir {
        println!("{}", cache::root()?.display());
        return Ok(ExitCode::SUCCESS);
    }
    let entries = cache::entries()?;
    if let CacheCommand::Prune { dry_run } = command {
        let action = if dry_run { "would remove" } else { "removed" };
        let mut count = 0;
        let mut total = 0;
        for entry in entries {
            let key = entry.key();
            match entry
                .try_prune(dry_run)
                .with_context(|| format!("checking {key} for pruning"))?
            {
                cache::PruneOutcome::Stale(bytes) => {
                    println!("{action} {key} ({bytes} bytes)");
                    count += 1;
                    total += bytes;
                }
                cache::PruneOutcome::Skipped => {
                    println!("skipped {key} (locked or already removed)")
                }
                cache::PruneOutcome::Kept => (),
            }
        }
        let noun = if count == 1 { "entry" } else { "entries" };
        println!("{action} {count} {noun} ({total} bytes of file data)");
        return Ok(ExitCode::SUCCESS);
    }
    if entries.is_empty() {
        println!("no managed cache entries");
    }
    let mut failed = false;
    for entry in entries {
        let key = entry.key();
        match command {
            CacheCommand::Dir | CacheCommand::Prune { .. } => unreachable!(),
            CacheCommand::List => println!("{key}"),
            CacheCommand::Verify => match entry.verify() {
                Ok(()) => println!("ok {key}"),
                Err(e) => {
                    eprintln!("invalid {key}: {e:#}");
                    failed = true;
                }
            },
            CacheCommand::Clean => {
                entry.remove()?;
                println!("removed {key}");
            }
        }
    }
    if failed {
        bail!("cache verification failed; run `cargo portable cache clean` and prepare again");
    }
    Ok(ExitCode::SUCCESS)
}
