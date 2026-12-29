//! `cargo portable`: cross-compile portable Rust binaries without Docker,
//! `gcc`, or preinstalled cross-compiler sysroots. The same executable is the
//! `cc`, `c++`, `ar`, `ranlib`, and `nm` driver, chosen by its invocation name.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cargo_portable::{cross_sysroot, env_vars};

mod atomic_file;
mod build;
mod cargo_config;
mod cli;
mod commands;
mod discovery;
mod runner;
#[cfg(feature = "self-update")]
mod self_update;

use cargo_config::CargoConfig;
use cli::{CliAction, USAGE, parse_cli};

fn main() -> ExitCode {
    match real_main() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cargo-portable: error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<ExitCode> {
    let mut args = Vec::<OsString>::new();
    if let Some(code) = cargo_portable::run_wrapper_or_alias(&mut args)? {
        return Ok(code);
    }

    // Cargo runs wrappers from package directories, not necessarily our cwd.
    if std::env::var_os(env_vars::CARGO_PORTABLE_CACHE_DIR)
        .is_some_and(|p| Path::new(&p).is_relative())
    {
        let root = cross_sysroot::cache::root()?;
        // SAFETY: no threads have been started at this point.
        unsafe { std::env::set_var(env_vars::CARGO_PORTABLE_CACHE_DIR, root) };
    }
    args.extend(std::env::args_os().skip(1));
    let (action, offline_flag) = parse_cli(args)?;
    let mut targets_config_err = None;
    let config = match &action {
        CliAction::Cc { .. } | CliAction::Ld(_) | CliAction::Objcopy { .. } => {
            cross_sysroot::env_vars::DRIVER_CONFIG.get_or_init(|| {
                cross_sysroot::env_vars::DriverConfig {
                    rustc: || CargoConfig::driver()?.rustc(),
                    offline: || Ok(CargoConfig::driver()?.offline()),
                }
            });
            CargoConfig::default()
        }
        CliAction::Cargo(args) => CargoConfig::load(&args.subcommand, &args.rest)?,
        CliAction::FreestandingWasm {
            subcommand, rest, ..
        } => CargoConfig::load(subcommand, rest)?,
        CliAction::AppleBuild { rest, .. } | CliAction::SgxBuild { rest } => {
            CargoConfig::load("build", rest)?
        }
        CliAction::Doctor { spec, json, .. } => match CargoConfig::current() {
            Ok(config) => config,
            Err(e) => return discovery::doctor_error(spec, *json, "config", e),
        },
        CliAction::Targets { .. } => match CargoConfig::current() {
            Ok(config) => config,
            Err(e) => {
                targets_config_err = Some(e);
                CargoConfig::default()
            }
        },
        CliAction::Prepare { .. }
        | CliAction::NativeLock { .. }
        | CliAction::Sysroot { .. }
        | CliAction::Env { .. }
        | CliAction::RuntimeSbom { .. } => CargoConfig::current()?,
        CliAction::FetchMacosSdk { .. } | CliAction::FetchMsvcSdk { .. } if !offline_flag => {
            CargoConfig::current()?
        }
        #[cfg(feature = "self-update")]
        CliAction::SelfUpdate { .. } if !offline_flag => CargoConfig::current()?,
        _ => CargoConfig::default(),
    };
    let offline = if offline_flag {
        Some(true)
    } else {
        config.offline()
    };
    if let Some(offline) = offline {
        // SAFETY: startup is still single-threaded. Cargo metadata, build
        // scripts and wrappers must inherit the same policy as setup.
        unsafe { std::env::set_var(env_vars::CARGO_NET_OFFLINE, offline.to_string()) };
    }
    match action {
        #[cfg(feature = "self-update")]
        CliAction::SelfUpdate {
            version,
            dry_run,
            skip_attestation,
        } => {
            self_update::run(version, dry_run, skip_attestation)?;
            Ok(ExitCode::SUCCESS)
        }
        #[cfg(feature = "embedded-clang")]
        CliAction::Clang(args) => {
            let mut cmd = Command::new(cross_sysroot::clang::embedded()?);
            cargo_portable::run_child(cmd.args(args), true)
        }
        CliAction::Archive(tool, args) => cargo_portable::run_archive_cli(&tool, args),
        CliAction::Nm(args) => cargo_portable::nm::run(args),
        CliAction::Ld(args) => cargo_portable::run_ld_cli(args),
        CliAction::Objcopy { strip, args } => cargo_portable::run_objcopy_cli(strip, args),
        CliAction::UsageError => {
            eprint!("{USAGE}");
            Ok(ExitCode::FAILURE)
        }
        CliAction::Help(text) => {
            print!("{text}");
            Ok(ExitCode::SUCCESS)
        }
        CliAction::Licenses => {
            print!("{}", cross_sysroot::VENDORED_LICENSES);
            #[cfg(feature = "embedded-notices")]
            {
                static DATA: &[u8] = include_bytes!(env!("CARGO_PORTABLE_RUST_NOTICES"));
                let mut notices = lzma_rust2::XzReader::new(DATA, false);
                std::io::copy(&mut notices, &mut std::io::stdout().lock())?;
            }
            Ok(ExitCode::SUCCESS)
        }
        CliAction::Version => {
            println!("cargo-portable {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        CliAction::Targets { json } => {
            discovery::list(json, targets_config_err.map_or(Ok(&config), Err))
        }
        CliAction::Doctor {
            spec,
            json,
            project,
        } => discovery::doctor(&spec, json, project.as_ref(), &config),
        CliAction::Sysroot { targets } => commands::sysroot::run(targets, &config),
        CliAction::RuntimeSbom { target, strict } => commands::sbom::run(&target, strict, &config),
        CliAction::ArtifactSbom { path, strict } => commands::sbom::artifact::export(&path, strict),
        CliAction::Prepare {
            targets,
            rust_only,
            compiler_rt,
            cxx,
        } => commands::prepare::run(targets, rust_only, compiler_rt, cxx, &config),
        CliAction::Cache(command) => commands::cache::run(command),
        CliAction::NativeLock { target, manifest } => {
            #[cfg(feature = "native-lock")]
            {
                commands::native::lock(target.as_ref(), manifest.as_deref())?;
                Ok(ExitCode::SUCCESS)
            }
            #[cfg(not(feature = "native-lock"))]
            {
                let _ = (target, manifest);
                anyhow::bail!("generating Portable.lock requires the `native-lock` feature")
            }
        }
        CliAction::Audit {
            target,
            sysroot,
            json,
            deny_absolute_rpath,
            files,
        } => commands::audit::run(target, sysroot, json, deny_absolute_rpath, files),
        CliAction::AuditDiff {
            previous,
            current,
            json,
        } => commands::audit::diff::run(&previous, &current, json),
        CliAction::FetchMacosSdk {
            version,
            catalog_url,
            list,
        } => commands::sdk::fetch_macos(version, catalog_url, list),
        CliAction::FetchMsvcSdk {
            arches,
            crt_version,
            sdk_version,
            accept_license,
            list,
        } => commands::sdk::fetch_msvc(arches, crt_version, sdk_version, accept_license, list),
        CliAction::Env {
            targets,
            native_prefix,
            format,
            extras,
            manifest_path,
        } => commands::env::run(
            targets,
            native_prefix,
            format,
            extras,
            manifest_path,
            &config,
        ),
        CliAction::Cc {
            target,
            driver,
            cxx,
        } => match target {
            cli::CcTarget::Native(target) => driver.run(&target, cxx),
            cli::CcTarget::FreestandingWasm => driver.run_wasm_driver(cxx),
            cli::CcTarget::Ios(target) => driver.run_ios_driver(&target, cxx),
        },
        CliAction::CargoPassthrough {
            subcommand,
            args,
            help,
        } => {
            if help && matches!(subcommand.as_str(), "build" | "b") {
                println!(
                    "Portable build options:\n  --audit     Check linked outputs against the deployment target\n  --sbom      Record linked Linux runtime inputs beside each image\n  --isolated  Separate Cargo output directories by deployment target\n"
                );
            }
            let status = Command::new(commands::cargo::cargo())
                .arg(subcommand)
                .args(args)
                .status()
                .context("failed to run cargo")?;
            Ok(cargo_portable::child_exit_code(status.code()))
        }
        CliAction::FreestandingWasm {
            subcommand,
            targets,
            build,
            manifest_path,
            rest,
        } => commands::wasm::run(
            &subcommand,
            targets,
            build,
            manifest_path.as_deref(),
            &rest,
            &config,
        ),
        CliAction::SgxBuild { rest } => commands::cargo::build_sgx(&rest, &config),
        CliAction::AppleBuild {
            target,
            build,
            manifest_path,
            rest,
            user_message_format,
        } => commands::apple::build(
            &target,
            build,
            manifest_path.as_deref(),
            &rest,
            user_message_format.as_deref(),
            &config,
        ),
        CliAction::Cargo(args) => commands::cargo::run(args, &config),
    }
}
