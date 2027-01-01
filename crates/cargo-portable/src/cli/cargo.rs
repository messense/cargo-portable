//! CLI parser for Cargo subcommands (`build`, `test`, `run`, `check`, passthroughs, etc.).

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Result, bail};
use cargo_portable::{Target, apple};

use super::audit::check_audit_target;
use super::options::{
    expand_targets, native_prefix_arg, option_value, passthrough_option, set_once,
};
use super::target::TargetKind;
use super::{BuildOptions, CargoArgs, CliAction, NativePrefix, os_to_utf8, strip_os_prefix};
use crate::runner;

/// Cargo queries rustc for cfg values using the unversioned triple. Leave
/// custom targets and invalid specifications to Cargo.
fn normalize_metadata_filters(args: &mut [OsString]) {
    let mut flags = args.iter_mut().take_while(|a| *a != "--");
    while let Some(arg) = flags.next() {
        let (value, prefix) = if arg == "--filter-platform" {
            let Some(value) = flags.next() else { break };
            (value, "")
        } else {
            (arg, "--filter-platform=")
        };
        if let Some(spec) = value.to_str().and_then(|s| s.strip_prefix(prefix))
            && spec.contains('.')
            && let Ok(target) = Target::parse(spec)
        {
            *value = format!("{prefix}{}", target.triple).into();
        }
    }
}

pub(super) fn parse_cargo(
    subcommand: &str,
    mut args: Vec<OsString>,
    offline: &mut bool,
) -> Result<CliAction> {
    let mut flags = args.iter().take_while(|a| *a != "--");
    let is_build = matches!(subcommand, "build" | "b");
    let help = flags.clone().any(|a| a == "-h" || a == "--help");
    let targeted = flags
        .clone()
        .any(|a| a == "--target" || strip_os_prefix(a, "--target=").is_some());
    if help || !targeted {
        if !help && is_build && flags.any(|a| a == "--sbom") {
            bail!("pass --target to build --sbom");
        }
        if !help && subcommand == "metadata" {
            normalize_metadata_filters(&mut args);
        }
        return Ok(CliAction::CargoPassthrough {
            help,
            subcommand: subcommand.to_string(),
            args,
        });
    }

    let mut specs = Vec::new();
    let mut rest = Vec::new();
    let mut manifest_path = None;
    let mut user_message_format = None;
    let mut native_prefix = None;
    let mut pixi = None;
    // --target-dir may precede --isolated. Otherwise leave it to Cargo.
    let mut build = BuildOptions {
        isolated: is_build
            && args
                .iter()
                .take_while(|a| *a != "--")
                .any(|a| a == "--isolated"),
        ..Default::default()
    };
    let execution = matches!(subcommand, "run" | "r" | "test" | "t");
    let mut runner = None;
    let mut runtime = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            rest.push(a);
            rest.extend(it);
            break;
        } else if native_prefix_arg(&a, &mut it, &mut native_prefix)? {
            continue;
        } else if execution && (a == "--pixi" || strip_os_prefix(&a, "--pixi=").is_some()) {
            let name = strip_os_prefix(&a, "--pixi=")
                .map(|v| os_to_utf8(v, "--pixi"))
                .transpose()?;
            if name.as_deref() == Some("") {
                bail!("use --pixi or --pixi=<environment>");
            }
            set_once(&mut pixi, name, "pass --pixi only once")?;
        } else if let Some(v) = option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else if is_build && a == "--audit" {
            build.audit = true;
        } else if is_build && a == "--sbom" {
            build.sbom = true;
        } else if build.isolated && a == "--isolated" {
            continue;
        } else if build.isolated
            && let Some(v) = option_value(&a, "--target-dir", &mut it)?
        {
            set_once(
                &mut build.target_dir,
                v.into(),
                "pass --target-dir only once",
            )?;
        } else if let Some(v) = passthrough_option(&a, "--manifest-path", &mut it, &mut rest)? {
            manifest_path = Some(PathBuf::from(v));
        } else if let Some(v) = passthrough_option(&a, "--message-format", &mut it, &mut rest)? {
            user_message_format = Some(os_to_utf8(&v, "--message-format")?);
        } else if execution && let Some(v) = option_value(&a, "--runner", &mut it)? {
            set_once(
                &mut runner,
                os_to_utf8(&v, "--runner")?,
                "pass --runner only once",
            )?;
        } else if execution && let Some(v) = option_value(&a, "--runtime", &mut it)? {
            set_once(&mut runtime, PathBuf::from(v), "pass --runtime only once")?;
        } else {
            *offline |= a == "--offline" || a == "--frozen";
            rest.push(a);
        }
    }
    let mut wasm_count = 0;
    let mut apple_spec = None;
    if build.sbom {
        for spec in &specs {
            let t = Target::parse(spec)?;
            if !t.supports_artifact_sbom() {
                bail!("--sbom requires a Linux GNU or musl target using rust-lld");
            }
        }
    }
    for spec in &specs {
        match TargetKind::of(spec) {
            TargetKind::Native => {}
            _ if pixi.is_some() => bail!("--pixi requires one supported Linux glibc target"),
            TargetKind::Apple(spec, _) => apple_spec = Some(spec),
            TargetKind::Wasm(_) => wasm_count += 1,
            TargetKind::Sgx => {
                if !is_build
                    || specs.len() != 1
                    || native_prefix.is_some()
                    || build.audit
                    || build.isolated
                {
                    bail!(
                        "Fortanix SGX supports only single-target Rust `build` without --native-prefix, --audit or --isolated"
                    );
                }
                return Ok(CliAction::SgxBuild { rest });
            }
        }
    }
    if wasm_count > 0 {
        if wasm_count != specs.len() {
            bail!("build freestanding WebAssembly targets separately from other targets");
        }
        if build.audit || native_prefix.is_some() || runner.is_some() || runtime.is_some() {
            bail!(
                "freestanding WebAssembly supports Rust builds without --audit, --native-prefix, --runner or --runtime"
            );
        }
        return Ok(CliAction::FreestandingWasm {
            subcommand: subcommand.to_owned(),
            targets: specs,
            build,
            manifest_path,
            rest,
        });
    }
    if let Some(spec) = apple_spec {
        if specs.len() != 1 {
            bail!("build each Apple static library target separately");
        }
        if !is_build || native_prefix.is_some() {
            bail!(
                "{spec} supports only `build` for Rust staticlib crates without --native-prefix; {}",
                crate::commands::apple::SDK_HINT
            );
        }
        return Ok(CliAction::AppleBuild {
            target: apple::Target::parse(spec)?,
            build,
            manifest_path,
            rest,
            user_message_format,
        });
    }
    let (targets, universal) = expand_targets(&specs)?;
    let native_prefix = match (native_prefix, pixi) {
        (Some(_), Some(_)) => bail!("pass either --pixi or --native-prefix, not both"),
        (None, Some(name)) => Some(NativePrefix::Pixi {
            subdir: crate::pixi::subdir(&targets)?,
            name,
        }),
        (path, None) => path.map(NativePrefix::Directory),
    };
    if build.audit {
        for target in &targets {
            check_audit_target(target)?;
        }
    }
    let runner = match runner {
        Some(name) => Some(runner::Runner::new(&name, &targets, runtime)?),
        None if runtime.is_some() => bail!("--runtime requires --runner qemu"),
        None => None,
    };
    Ok(CliAction::Cargo(CargoArgs {
        build,
        subcommand: subcommand.to_string(),
        targets,
        native_prefix,
        rest,
        universal,
        manifest_path,
        user_message_format,
        runner,
    }))
}
