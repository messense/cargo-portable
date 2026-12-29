//! Command-line argument parsing for `cargo portable`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use cargo_portable::{Target, UNIVERSAL2, apple};

use super::audit::parse_audit;
use super::cargo::parse_cargo;
use super::options::{
    expand_targets, native_prefix_arg, native_targets, option_value, raw_option_value, sdk_option,
    set_once,
};
use super::target::TargetKind;
use super::usage::*;
use super::{
    CacheCommand, CcTarget, CliAction, EnvExtras, EnvFormat, Shell, os_to_utf8, strip_os_prefix,
};
use crate::discovery;

const MISSING_TARGET_ERR: &str =
    "pass --target, for example --target aarch64-unknown-linux-gnu.2.17";

pub(crate) fn parse_cli(args: Vec<OsString>) -> Result<(CliAction, bool)> {
    let mut offline = false;
    let action = parse_action(args, &mut offline)?;
    match &action {
        CliAction::RuntimeSbom { .. } | CliAction::ArtifactSbom { .. } => offline = true,
        CliAction::Cc { driver, .. } => offline = driver.offline,
        CliAction::CargoPassthrough { args: rest, .. } => {
            // Cargo still needs its own flags. Never inspect program arguments.
            offline = rest
                .iter()
                .take_while(|a| *a != "--")
                .any(|a| a == "--offline" || a == "--frozen");
        }
        _ => {}
    }
    Ok((action, offline))
}

fn parse_action(mut args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    // `cargo portable ...` passes "portable" as the first argument.
    if args.first().is_some_and(|a| a == "portable") {
        args.remove(0);
    }
    if args.is_empty() {
        return Ok(CliAction::UsageError);
    }
    let cmd = args
        .remove(0)
        .into_string()
        .map_err(|a| anyhow::anyhow!("non-UTF-8 command {a:?}"))?;
    match cmd.as_str() {
        "-h" | "--help" => Ok(CliAction::Help(USAGE)),
        "help" => parse_help(args),
        "-V" | "--version" => Ok(CliAction::Version),
        "--licenses" => Ok(CliAction::Licenses),
        "self" => parse_self(args, offline),
        "native" if args.first().is_some_and(|s| s == "lock") => {
            let mut it = args.into_iter().skip(1);
            let mut target = None;
            let mut manifest = None;
            while let Some(arg) = it.next() {
                if let Some(value) = option_value(&arg, "--target", &mut it)? {
                    set_once(
                        &mut target,
                        Target::parse(value.to_str().context("invalid target")?)?,
                        "expected one --target",
                    )?;
                } else if let Some(value) = option_value(&arg, "--manifest-path", &mut it)? {
                    set_once(
                        &mut manifest,
                        PathBuf::from(value),
                        "expected one --manifest-path",
                    )?;
                } else if arg == "--offline" {
                    *offline = true;
                } else {
                    bail!("unexpected native lock argument {arg:?}");
                }
            }
            Ok(CliAction::NativeLock {
                target: target.context(MISSING_TARGET_ERR)?,
                manifest,
            })
        }
        "cache" => match args.as_slice() {
            [op] if op == "-h" || op == "--help" => Ok(CliAction::Help(CACHE_USAGE)),
            [op] if op == "dir" => Ok(CliAction::Cache(CacheCommand::Dir)),
            [op] if op == "list" => Ok(CliAction::Cache(CacheCommand::List)),
            [op] if op == "verify" => Ok(CliAction::Cache(CacheCommand::Verify)),
            [op] if op == "prune" => Ok(CliAction::Cache(CacheCommand::Prune { dry_run: false })),
            [op, flag] if op == "prune" && flag == "--dry-run" => {
                Ok(CliAction::Cache(CacheCommand::Prune { dry_run: true }))
            }
            [op] if op == "clean" => Ok(CliAction::Cache(CacheCommand::Clean)),
            _ => bail!("expected one cache command\n\n{CACHE_USAGE}"),
        },
        #[cfg(feature = "embedded-clang")]
        "clang" => Ok(CliAction::Clang(args)),
        #[cfg(not(feature = "embedded-clang"))]
        "clang" => bail!("this binary was built without the `embedded-clang` feature"),
        "targets" => match args.as_slice() {
            [] => Ok(CliAction::Targets { json: false }),
            [a] if a == "--json" => Ok(CliAction::Targets { json: true }),
            [a] if a == "--help" || a == "-h" => Ok(CliAction::Help(TARGETS_USAGE)),
            _ => bail!("unexpected arguments for `targets`\n\n{TARGETS_USAGE}"),
        },
        "doctor" => parse_doctor(args),
        "prepare" => parse_prepare(args, offline),
        "sysroot" => parse_sysroot(args, offline),
        // Leave installed cargo-sbom commands available outside runtime mode.
        "sbom"
            if args.iter().take_while(|a| *a != "--").any(|a| {
                a == "--runtime"
                    || a == "--artifact"
                    || strip_os_prefix(a, "--artifact=").is_some()
                    || strip_os_prefix(a, "--runtime=").is_some()
                    || a == "--help"
                    || a == "-h"
            }) =>
        {
            parse_sbom(args)
        }
        "audit" => parse_audit(args),
        "ar" | "ranlib" | "lib" | "dlltool" => match args.as_slice() {
            [a] if a == "--help" || a == "-h" => Ok(CliAction::Help(ARCHIVE_USAGE)),
            [a] if matches!(cmd.as_str(), "lib" | "dlltool") && (a == "--version" || a == "-V") => {
                Ok(CliAction::Version)
            }
            _ => Ok(CliAction::Archive(cmd, args)),
        },
        "nm" => Ok(CliAction::Nm(args)),
        "ld" => Ok(CliAction::Ld(args)),
        "objcopy" | "strip" => Ok(CliAction::Objcopy {
            strip: cmd == "strip",
            args,
        }),
        "fetch-macos-sdk" => parse_fetch_macos_sdk(args, offline),
        "fetch-msvc-sdk" => parse_fetch_msvc_sdk(args, offline),
        "env" => parse_env(args, offline),
        "cc" => parse_cc(args, false),
        "c++" => parse_cc(args, true),
        c if c.starts_with('+') => bail!(
            "put the toolchain before `portable`, as in `cargo {c} portable {}`",
            args.first()
                .map(|a| a.to_string_lossy())
                .unwrap_or("build".into())
        ),
        // Cargo's own subcommands and installed ones such as `nextest`.
        c if !c.starts_with('-') => parse_cargo(c, args, offline),
        other => bail!("unknown command `{other}`\n\n{USAGE}"),
    }
}

fn parse_help(args: Vec<OsString>) -> Result<CliAction> {
    let mut it = args.into_iter();
    let Some(topic) = it.next() else {
        return Ok(CliAction::Help(USAGE));
    };
    if topic == "self" && matches!(it.as_slice(), [cmd] if cmd == "update") {
        return Ok(CliAction::Help(SELF_UPDATE_USAGE));
    }
    if let Some(extra) = it.next() {
        bail!(
            "unexpected argument `{}` for `help`",
            extra.to_string_lossy()
        );
    }
    let topic = topic
        .into_string()
        .map_err(|a| anyhow::anyhow!("non-UTF-8 command {a:?}"))?;
    match topic.as_str() {
        // Let each built-in own its help, including forwarded tool help.
        "self" | "clang" | "ld" | "strip" | "objcopy" | "env" | "targets" | "doctor"
        | "sysroot" | "prepare" | "sbom" | "cache" | "audit" | "ar" | "ranlib" | "lib"
        | "dlltool" | "nm" | "fetch-macos-sdk" | "fetch-msvc-sdk" | "cc" | "c++" => {
            parse_action(vec![topic.into(), "--help".into()], &mut false)
        }
        c if !c.starts_with('-') => Ok(CliAction::CargoPassthrough {
            help: true,
            subcommand: c.to_string(),
            args: vec![OsString::from("--help")],
        }),
        other => bail!("unknown command `{other}`\n\n{USAGE}"),
    }
}

fn parse_self(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut args = args.into_iter().peekable();
    while args.next_if(|arg| arg == "--offline").is_some() {
        *offline = true;
    }
    match args.next().as_deref().and_then(OsStr::to_str) {
        Some("-h" | "--help") => return Ok(CliAction::Help(SELF_UPDATE_USAGE)),
        Some("update") => {}
        _ => bail!("expected `self update`\n\n{SELF_UPDATE_USAGE}"),
    }
    let mut version = None;
    let mut dry_run = false;
    let mut skip_attestation = false;
    while let Some(arg) = args.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(CliAction::Help(SELF_UPDATE_USAGE));
        } else if arg == "--offline" {
            *offline = true;
        } else if arg == "--dry-run" && !dry_run {
            dry_run = true;
        } else if arg == "--skip-attestation" && !skip_attestation {
            skip_attestation = true;
        } else if let Some(value) = option_value(&arg, "--version", &mut args)? {
            set_once(
                &mut version,
                os_to_utf8(&value, "--version")?,
                "--version may only be specified once",
            )?;
        } else {
            bail!(
                "unexpected argument `{}`\n\n{SELF_UPDATE_USAGE}",
                arg.to_string_lossy()
            );
        }
    }
    #[cfg(feature = "self-update")]
    return Ok(CliAction::SelfUpdate {
        version,
        dry_run,
        skip_attestation,
    });
    #[cfg(not(feature = "self-update"))]
    bail!(
        "this binary was built without self-update; update cargo-portable with your package manager"
    )
}

fn parse_sbom(args: Vec<OsString>) -> Result<CliAction> {
    let mut runtime = false;
    let mut artifact = None;
    let mut strict = false;
    let mut spec = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(CliAction::Help(SBOM_USAGE));
        } else if arg == "--runtime" && !runtime {
            runtime = true;
        } else if arg == "--strict" && !strict {
            strict = true;
        } else if arg == "--offline" {
            // Inventory collection is always offline.
        } else if let Some(value) = option_value(&arg, "--artifact", &mut args)? {
            set_once(
                &mut artifact,
                PathBuf::from(value),
                "pass --artifact only once",
            )?;
        } else if let Some(value) = option_value(&arg, "--target", &mut args)? {
            set_once(
                &mut spec,
                os_to_utf8(&value, "--target")?,
                "pass exactly one --target to sbom --runtime",
            )?;
        } else {
            bail!(
                "unexpected argument `{}` for `sbom`\n\n{SBOM_USAGE}",
                arg.to_string_lossy()
            );
        }
    }
    if let Some(path) = artifact {
        if runtime || spec.is_some() {
            bail!("--artifact cannot be combined with --runtime or --target");
        }
        return Ok(CliAction::ArtifactSbom { path, strict });
    }
    if !runtime {
        bail!("expected --runtime\n\n{SBOM_USAGE}");
    }
    let spec = spec.context("pass --target to sbom --runtime")?;
    Ok(CliAction::RuntimeSbom {
        target: Target::parse(&spec)?,
        strict,
    })
}

fn parse_doctor(args: Vec<OsString>) -> Result<CliAction> {
    let mut json = false;
    let mut project = false;
    let mut options = discovery::Project::default();
    let mut specs = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(DOCTOR_USAGE));
        } else if a == "--json" {
            json = true;
        } else if a == "--project" {
            project = true;
        } else if native_prefix_arg(&a, &mut it, &mut options.prefix)? {
            continue;
        } else if let Some(path) = option_value(&a, "--manifest-path", &mut it)? {
            if path.as_encoded_bytes().starts_with(b"--") {
                bail!("--manifest-path needs a path");
            }
            set_once(
                &mut options.manifest,
                path.into(),
                "pass --manifest-path only once",
            )?;
        } else if let Some(v) = raw_option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else {
            bail!(
                "unexpected argument `{}` for `doctor`\n\n{DOCTOR_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("{MISSING_TARGET_ERR}");
    }
    if specs.len() != 1 {
        bail!("pass exactly one --target to doctor");
    }
    if !project && (options.manifest.is_some() || options.prefix.is_some()) {
        bail!("--manifest-path and --native-prefix require --project");
    }
    Ok(CliAction::Doctor {
        spec: specs.remove(0),
        json,
        project: project.then_some(options),
    })
}

fn parse_prepare(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut cxx = false;
    let mut compiler_rt = false;
    let mut specs = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(PREPARE_USAGE));
        } else if a == "--offline" {
            *offline = true;
        } else if a == "--cxx" {
            cxx = true;
        } else if a == "--compiler-rt" {
            compiler_rt = true;
        } else if let Some(v) = raw_option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else {
            bail!(
                "unexpected argument `{}` for `prepare`\n\n{PREPARE_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("{MISSING_TARGET_ERR}");
    }
    // Cargo can only build a triple once, but a cache can hold
    // multiple libc versions of the same triple.
    let mut targets = Vec::new();
    let mut rust_only = Vec::new();
    for spec in specs {
        if let Some(triple) = TargetKind::of(&spec).rust_only()? {
            if cxx || compiler_rt {
                bail!(
                    "`prepare` only installs Rust components for `{spec}`; omit --cxx and --compiler-rt"
                );
            }
            if !rust_only.iter().any(|t| t == triple) {
                rust_only.push(triple.to_owned());
            }
            continue;
        }
        for target in expand_targets(&[spec])?.0 {
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
    }
    Ok(CliAction::Prepare {
        targets,
        rust_only,
        compiler_rt,
        cxx,
    })
}

fn parse_sysroot(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut specs = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(SYSROOT_USAGE));
        } else if a == "--offline" {
            *offline = true;
        } else if let Some(v) = raw_option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else {
            bail!(
                "unexpected argument `{}` for `sysroot`\n\n{SYSROOT_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("{MISSING_TARGET_ERR}");
    }
    let (targets, _) = native_targets(&specs, "sysroot")?;
    Ok(CliAction::Sysroot { targets })
}

fn parse_fetch_macos_sdk(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut version = None;
    let mut catalog_url = None;
    let mut list = false;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(FETCH_MACOS_SDK_USAGE));
        } else if a == "--offline" {
            *offline = true;
        } else if let Some(v) = sdk_option(&a, "--version", &mut it)? {
            version = Some(v);
        } else if let Some(v) = sdk_option(&a, "--catalog-url", &mut it)? {
            catalog_url = Some(v);
        } else if a == "--list" {
            list = true;
        } else {
            bail!(
                "unexpected argument `{}` for `fetch-macos-sdk`\n\n{FETCH_MACOS_SDK_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    Ok(CliAction::FetchMacosSdk {
        version,
        catalog_url,
        list,
    })
}

fn parse_fetch_msvc_sdk(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let (mut arches, mut crt_version, mut sdk_version) = (Vec::new(), None, None);
    let (mut accept_license, mut list) = (false, false);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(FETCH_MSVC_SDK_USAGE));
        } else if a == "--offline" {
            *offline = true;
        } else if a == "--accept-license" {
            accept_license = true;
        } else if a == "--list" {
            list = true;
        } else if let Some(v) = sdk_option(&a, "--arch", &mut it)? {
            arches.extend(v.split(',').filter(|a| !a.is_empty()).map(String::from));
        } else if let Some(v) = sdk_option(&a, "--crt-version", &mut it)? {
            crt_version = Some(v);
        } else if let Some(v) = sdk_option(&a, "--sdk-version", &mut it)? {
            sdk_version = Some(v);
        } else {
            bail!(
                "unexpected argument `{}` for `fetch-msvc-sdk`\n\n{FETCH_MSVC_SDK_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    for a in &arches {
        if !matches!(a.as_str(), "x86_64" | "aarch64" | "arm64ec" | "i686") {
            bail!("--arch `{a}` is not one of x86_64, aarch64, arm64ec, or i686");
        }
    }
    if arches.is_empty() {
        arches.push("x86_64".into());
    }
    Ok(CliAction::FetchMsvcSdk {
        arches,
        crt_version,
        sdk_version,
        accept_license,
        list,
    })
}

fn parse_env(args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut specs = Vec::new();
    let mut native_prefix = None;
    let mut shell = None;
    let mut json = false;
    let mut extras = EnvExtras::default();
    let mut manifest_path = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(ENV_USAGE));
        } else if a == "--offline" {
            *offline = true;
        } else if native_prefix_arg(&a, &mut it, &mut native_prefix)? {
            continue;
        } else if let Some(v) = raw_option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else if a == "--json" {
            json = true;
        } else if let Some(v) = raw_option_value(&a, "--shell", &mut it)? {
            shell = Some(Shell::parse(&os_to_utf8(&v, "--shell")?)?);
        } else if a == "--cmake" {
            extras.cmake = true;
        } else if a == "--meson" {
            extras.meson = true;
        } else if a == "--bindgen" {
            extras.bindgen = true;
        } else if let Some(path) = option_value(&a, "--manifest-path", &mut it)? {
            set_once(
                &mut manifest_path,
                PathBuf::from(path),
                "pass --manifest-path only once",
            )?;
        } else {
            bail!(
                "unexpected argument `{}` for `env`\n\n{ENV_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("{MISSING_TARGET_ERR}");
    }
    let format = match (json, shell) {
        (true, Some(_)) => bail!("--json cannot be used with --shell"),
        (true, None) => EnvFormat::Json,
        (false, shell) => EnvFormat::Shell(shell.unwrap_or(Shell::Sh)),
    };
    let (targets, _) = native_targets(&specs, "env")?;
    Ok(CliAction::Env {
        targets,
        native_prefix,
        format,
        extras,
        manifest_path,
    })
}

/// `cargo portable cc|c++`: take our options out and pass every other
/// argument to the driver unchanged. A lone `-h`/`--help` prints our usage;
/// with other arguments it reaches clang as usual.
fn parse_cc(args: Vec<OsString>, cxx: bool) -> Result<CliAction> {
    if matches!(args.as_slice(), [a] if a == "-h" || a == "--help") {
        return Ok(CliAction::Help(CC_USAGE));
    }
    let (spec, driver) = cargo_portable::DriverArgs::parse(args)?;
    let kind = TargetKind::of(&spec);
    let target = match kind {
        TargetKind::Wasm(_) if kind.standalone_only() => CcTarget::FreestandingWasm,
        TargetKind::Apple(..) if kind.standalone_only() => {
            CcTarget::Ios(apple::Target::parse(&spec)?)
        }
        _ => {
            let (mut targets, universal) = native_targets(&[spec], if cxx { "c++" } else { "cc" })?;
            if universal {
                bail!("{UNIVERSAL2} is not supported here; run once per macOS target");
            }
            CcTarget::Native(targets.pop().context("missing compiler target")?)
        }
    };
    Ok(CliAction::Cc {
        target,
        driver,
        cxx,
    })
}

#[cfg(test)]
mod tests;
