//! `cargo portable prepare` subcommand implementation.

use std::process::ExitCode;

use anyhow::{Context, Result};
use cargo_portable::{Target, cross_sysroot, env_vars};

use crate::cargo_config::CargoConfig;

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

pub(crate) fn run(
    targets: Vec<Target>,
    rust_only: Vec<String>,
    compiler_rt: bool,
    cxx: bool,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let probe = config.probe_toolchain()?;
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
