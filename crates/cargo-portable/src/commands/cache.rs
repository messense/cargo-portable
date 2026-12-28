//! `cargo portable cache` subcommand implementation.

use std::process::ExitCode;

use anyhow::{Result, bail};
use cargo_portable::cross_sysroot;

use crate::cli::CacheCommand;

pub(crate) fn run(command: CacheCommand) -> Result<ExitCode> {
    use cross_sysroot::cache;
    if command == CacheCommand::Dir {
        println!("{}", cache::root()?.display());
        return Ok(ExitCode::SUCCESS);
    }
    let entries = cache::entries()?;
    let mut failed = false;
    if let CacheCommand::Prune { dry_run } = command {
        let action = if dry_run { "would remove" } else { "removed" };
        let mut count = 0;
        let mut total = 0;
        for entry in entries {
            let key = entry.key();
            match entry.try_prune(dry_run) {
                Ok(cache::PruneOutcome::Stale(bytes)) => {
                    println!("{action} {key} ({bytes} bytes)");
                    count += 1;
                    total += bytes;
                }
                Ok(cache::PruneOutcome::Skipped) => {
                    println!("skipped {key} (locked, missing lock or already removed)")
                }
                Ok(cache::PruneOutcome::Kept) => (),
                Err(e) => {
                    eprintln!("cannot prune {key}: {e:#}");
                    failed = true;
                }
            }
        }
        let noun = if count == 1 { "entry" } else { "entries" };
        println!("{action} {count} {noun} ({total} bytes of file data)");
        if failed {
            bail!("cache prune could not process all managed entries");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if entries.is_empty() {
        println!("no managed cache entries");
    }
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
            CacheCommand::Clean => match entry.remove() {
                Ok(()) => println!("removed {key}"),
                Err(e) => {
                    eprintln!("cannot remove {key}: {e:#}");
                    failed = true;
                }
            },
        }
    }
    if failed {
        if command == CacheCommand::Clean {
            bail!("cache clean could not remove all managed entries");
        }
        bail!("cache verification failed; run `cargo portable cache clean` and prepare again");
    }
    Ok(ExitCode::SUCCESS)
}
