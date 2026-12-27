//! Sysroot, cache, prepare, and SDK fetching subcommands.

use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use cargo_portable::{Target, Toolchain, cross_sysroot, env_vars};

use crate::cargo_config::CargoConfig;
use crate::cli::CacheCommand;

pub(crate) fn configured_toolchain(config: &CargoConfig) -> Result<Toolchain> {
    Ok(Toolchain::probe_compiler(config.rustc()?)?.into_toolchain())
}

fn prepare_msvc_sdk(targets: &[Target]) -> Result<()> {
    use cross_sysroot::msvc_sdk;
    use env_vars::CARGO_PORTABLE_ACCEPT_MSVC_LICENSE;

    let msvc = targets
        .iter()
        .filter(|t| t.libc == cross_sysroot::Libc::Msvc);
    let Some(err) = msvc.clone().find_map(|t| msvc_sdk::locate(t).err()) else {
        return Ok(());
    };
    if env_vars::is_offline() || std::env::var_os(msvc_sdk::SDK_ENV).is_some_and(|v| !v.is_empty())
    {
        return Err(err);
    }
    if !env_vars::parse_flag(std::env::var_os(CARGO_PORTABLE_ACCEPT_MSVC_LICENSE).as_deref()) {
        return Err(err).with_context(|| format!(
            "before preparing MSVC targets, provide an SDK or set {CARGO_PORTABLE_ACCEPT_MSVC_LICENSE}=true to accept Microsoft's license ({}) and fetch it during prepare",
            msvc_sdk::LICENSE_URL
        ));
    }
    // All architectures share one `current` version pointer. A new catalog
    // may select a different version even for an already cached target.
    let arches: Vec<_> = msvc.map(|t| t.arch().to_owned()).collect();
    let packages = msvc_sdk::Packages::load()
        .with_context(|| format!("fetching MSVC SDK for {}", arches.join(",")))?;
    msvc_sdk::fetch(&packages, &arches, None, None)?;
    Ok(())
}

pub(crate) fn run_prepare(
    targets: Vec<Target>,
    rust_only: Vec<String>,
    compiler_rt: bool,
    cxx: bool,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let probe = Toolchain::probe_compiler(config.rustc()?)?;
    let tc = probe.toolchain();
    prepare_msvc_sdk(&targets)?;
    for triple in rust_only {
        tc.prepare_std(&triple)?;
        println!("prepared {triple}");
    }
    for target in &targets {
        let sr = cross_sysroot::prepare_for_targets(tc, target, &targets)?;
        cross_sysroot::clang::bindgen_args(target, None, sr.dir.as_deref())
            .with_context(|| format!("preparing headers for {target}"))?;
        if compiler_rt {
            cross_sysroot::compiler_rt::warm(tc, target)?;
        }
        let archive = if !cxx
            || target.libc == cross_sysroot::Libc::Msvc
            || (matches!(target.libc, cross_sysroot::Libc::Android(_)) && !sr.portable_android)
        {
            None
        } else if let Some(lib) = cargo_portable::Libstdcxx::from_env(target)? {
            Some(lib.archive)
        } else {
            let clang = cross_sysroot::clang::find_with_probe(target, Some(&probe))?;
            Some(
                cross_sysroot::libcxx::prepare_for_driver(
                    &clang,
                    target,
                    sr.dir.as_deref().filter(|_| sr.portable_android),
                )?
                .join("libc++.a"),
            )
        };
        cargo_portable::wrapper::Config::new(tc, &sr, None).stub_lib_dirs(archive.as_deref())?;
        if let Err(err) = cross_sysroot::inventory::prepare_provenance(tc, target) {
            eprintln!("warning: runtime provenance unavailable for {target}: {err:#}");
        }
        println!("prepared {target}");
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn run_cache(command: CacheCommand) -> Result<ExitCode> {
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

pub(crate) fn run_sysroot(targets: Vec<Target>, config: &CargoConfig) -> Result<ExitCode> {
    let tc = configured_toolchain(config)?;
    for t in &targets {
        let sr = cross_sysroot::prepare_for_targets(&tc, t, &targets)?;
        match sr.dir {
            Some(d) => println!("{}", d.display()),
            None => println!(
                "{}",
                sr.rust_sysroot
                    .join("lib/rustlib")
                    .join(&t.triple)
                    .join("lib/self-contained")
                    .display()
            ),
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn run_fetch_macos_sdk(
    version: Option<String>,
    catalog_url: Option<String>,
    list: bool,
) -> Result<ExitCode> {
    if list {
        let url = catalog_url
            .as_deref()
            .unwrap_or(cross_sysroot::macos_sdk::DEFAULT_CATALOG_URL);
        for pkg in cross_sysroot::macos_sdk::list_catalog(url)? {
            println!("{}\t{}\t{}", pkg.package_name, pkg.hash_id, pkg.url);
        }
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "cargo-portable: downloading Apple Command Line Tools macOS SDK from swcdn.apple.com \
         (subject to Apple's Xcode/SDK license terms)"
    );
    let sdk = cross_sysroot::macos_sdk::fetch(version.as_deref(), catalog_url.as_deref())?;
    println!("{}", sdk.display());
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn run_fetch_msvc_sdk(
    arches: Vec<String>,
    crt_version: Option<String>,
    sdk_version: Option<String>,
    accept_license: bool,
    list: bool,
) -> Result<ExitCode> {
    use cross_sysroot::msvc_sdk;
    use std::io::IsTerminal;
    if list {
        let packages = msvc_sdk::Packages::load()?;
        let default = packages.default_crt_version();
        println!("Visual C++ runtime versions:");
        for v in packages.crt_versions() {
            let mark = if Some(&v) == default.as_ref() {
                " (default)"
            } else {
                ""
            };
            println!("  {v}{mark}");
        }
        println!("Windows SDK versions:");
        for (i, v) in packages.sdk_versions().iter().enumerate() {
            println!("  {v}{}", if i == 0 { " (default)" } else { "" });
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !accept_license {
        let question = format!(
            "The Visual C++ runtime and Windows SDK come under Microsoft's license at\n  {}\n",
            msvc_sdk::LICENSE_URL
        );
        if !std::io::stdin().is_terminal() {
            bail!("{question}Pass --accept-license to accept it.");
        }
        eprint!("{question}Do you accept it (yes/no)? ");
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("the license was not accepted");
        }
    }
    let packages = msvc_sdk::Packages::load()?;
    for root in msvc_sdk::fetch(
        &packages,
        &arches,
        crt_version.as_deref(),
        sdk_version.as_deref(),
    )? {
        println!("{}", root.display());
    }
    Ok(ExitCode::SUCCESS)
}
