//! Command-line argument parsing for `cargo portable`.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use cargo_portable::{Target, UNIVERSAL2, apple};

use super::target::TargetKind;
use super::usage::*;
use super::{
    AuditTarget, BuildOptions, CacheCommand, CargoArgs, CcTarget, CliAction, EnvExtras, EnvFormat,
    Shell, os_to_utf8, strip_os_prefix,
};
use crate::{discovery, runner};

fn native_targets(specs: &[String], command: &str) -> Result<(Vec<Target>, bool)> {
    for spec in specs {
        let kind = TargetKind::of(spec);
        if kind.rust_only()?.is_some() {
            if kind.standalone_only() {
                bail!(
                    "`{spec}` supports Rust only in Cargo and standalone `cc` and `c++`, not `{command}`"
                );
            }
            bail!("`{spec}` supports Rust only; `{command}` requires a native toolchain");
        }
    }
    expand_targets(specs)
}

// A wrapper environment can represent only one deployment pin per triple.
// `prepare` expands each spec separately because it only warms the cache.
fn expand_targets(specs: &[String]) -> Result<(Vec<Target>, bool)> {
    let (targets, universal) = cargo_portable::expand_targets(specs)?;
    if targets.len() < specs.len() || universal {
        for spec in specs {
            let t = Target::parse(spec)?;
            if let Some(other) = targets.iter().find(|o| o.triple == t.triple && **o != t) {
                bail!("conflicting deployment targets `{other}` and `{t}`; run separately");
            }
        }
    }
    Ok((targets, universal))
}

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
        "sysroot" | "doctor" | "prepare" => parse_target_args(&cmd, args, offline),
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
        "self" => Ok(CliAction::Help(SELF_UPDATE_USAGE)),
        "clang" | "ld" | "strip" | "objcopy" => {
            parse_action(vec![topic.into(), "--help".into()], &mut false)
        }
        "env" => Ok(CliAction::Help(ENV_USAGE)),
        "targets" => Ok(CliAction::Help(TARGETS_USAGE)),
        "doctor" => Ok(CliAction::Help(DOCTOR_USAGE)),
        "sysroot" => Ok(CliAction::Help(SYSROOT_USAGE)),
        "prepare" => Ok(CliAction::Help(PREPARE_USAGE)),
        "sbom" => Ok(CliAction::Help(SBOM_USAGE)),
        "cache" => Ok(CliAction::Help(CACHE_USAGE)),
        "audit" => Ok(CliAction::Help(AUDIT_USAGE)),
        "ar" | "ranlib" | "lib" | "dlltool" => Ok(CliAction::Help(ARCHIVE_USAGE)),
        "nm" => Ok(CliAction::Nm(vec!["--help".into()])),
        "fetch-macos-sdk" => Ok(CliAction::Help(FETCH_MACOS_SDK_USAGE)),
        "fetch-msvc-sdk" => Ok(CliAction::Help(FETCH_MSVC_SDK_USAGE)),
        "cc" | "c++" => Ok(CliAction::Help(CC_USAGE)),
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
    while let Some(arg) = args.next() {
        if arg == "-h" || arg == "--help" {
            return Ok(CliAction::Help(SELF_UPDATE_USAGE));
        } else if arg == "--offline" {
            *offline = true;
        } else if arg == "--dry-run" && !dry_run {
            dry_run = true;
        } else if let Some(value) = option_value(&arg, "--version", &mut args)? {
            if version.is_some() {
                bail!("--version may only be specified once");
            }
            version = Some(os_to_utf8(&value, "--version")?);
        } else {
            bail!(
                "unexpected argument `{}`\n\n{SELF_UPDATE_USAGE}",
                arg.to_string_lossy()
            );
        }
    }
    #[cfg(feature = "self-update")]
    return Ok(CliAction::SelfUpdate { version, dry_run });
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
            if artifact.replace(PathBuf::from(value)).is_some() {
                bail!("pass --artifact only once");
            }
        } else if let Some(value) = option_value(&arg, "--target", &mut args)? {
            if spec.replace(os_to_utf8(&value, "--target")?).is_some() {
                bail!("pass exactly one --target to sbom --runtime");
            }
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

fn parse_target_args(cmd: &str, args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let usage = match cmd {
        "doctor" => DOCTOR_USAGE,
        "prepare" => PREPARE_USAGE,
        _ => SYSROOT_USAGE,
    };
    let mut cxx = false;
    let mut compiler_rt = false;
    let mut json = false;
    let mut project = false;
    let mut options = discovery::Project::default();
    let mut specs = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(usage));
        } else if cmd != "doctor" && a == "--offline" {
            *offline = true;
        } else if cmd == "prepare" && a == "--cxx" {
            cxx = true;
        } else if cmd == "prepare" && a == "--compiler-rt" {
            compiler_rt = true;
        } else if cmd == "doctor" && a == "--json" {
            json = true;
        } else if cmd == "doctor" && a == "--project" {
            project = true;
        } else if cmd == "doctor" && native_prefix_arg(&a, &mut it, &mut options.prefix)? {
            continue;
        } else if cmd == "doctor"
            && let Some(path) = option_value(&a, "--manifest-path", &mut it)?
        {
            if path.as_encoded_bytes().starts_with(b"--") {
                bail!("--manifest-path needs a path");
            }
            if options.manifest.replace(path.into()).is_some() {
                bail!("pass --manifest-path only once");
            }
        } else if let Some(v) = raw_option_value(&a, "--target", &mut it)? {
            specs.push(os_to_utf8(&v, "--target")?);
        } else {
            bail!(
                "unexpected argument `{}` for `{cmd}`\n\n{usage}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("pass --target, for example --target aarch64-unknown-linux-gnu.2.17");
    }
    if cmd == "prepare" {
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
        return Ok(CliAction::Prepare {
            targets,
            rust_only,
            compiler_rt,
            cxx,
        });
    }
    if cmd == "doctor" {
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
    } else {
        let (targets, _) = native_targets(&specs, "sysroot")?;
        Ok(CliAction::Sysroot { targets })
    }
}

fn parse_audit(args: Vec<OsString>) -> Result<CliAction> {
    let mut diff = false;
    let mut target = None;
    let mut recursive = false;
    let mut sysroot = None;
    let mut json = false;
    let mut deny_absolute_rpath = false;
    let mut files = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            files.extend(it.map(PathBuf::from));
            break;
        }
        let spec = if a == "-h" || a == "--help" {
            return Ok(CliAction::Help(AUDIT_USAGE));
        } else if a == "--diff" {
            if diff {
                bail!("pass --diff only once");
            }
            diff = true;
            continue;
        } else if a == "--recursive" {
            recursive = true;
            continue;
        } else if let Some(v) = option_value(&a, "--sysroot", &mut it)? {
            if sysroot.is_some() {
                bail!("pass --sysroot only once");
            }
            sysroot = Some(PathBuf::from(v));
            continue;
        } else if a == "--json" {
            json = true;
            continue;
        } else if a == "--deny-absolute-rpath" {
            deny_absolute_rpath = true;
            continue;
        } else if let Some(v) = option_value(&a, "--target", &mut it)? {
            if target.is_some() {
                bail!("pass --target only once");
            }
            os_to_utf8(&v, "--target")?
        } else if a.as_encoded_bytes().starts_with(b"-") {
            bail!(
                "unexpected argument `{}` for `audit`\n\n{AUDIT_USAGE}",
                a.to_string_lossy()
            );
        } else {
            files.push(PathBuf::from(a));
            continue;
        };
        target = Some(match TargetKind::of(&spec) {
            TargetKind::Apple(..) => AuditTarget::Apple(apple::Target::parse(&spec)?),
            TargetKind::Sgx => bail!(
                "audit --target cannot validate Fortanix SGX enclaves; omit --target to inspect the ELF before conversion to SGXS"
            ),
            _ => {
                let t = Target::parse(&spec)?;
                check_audit_target(&t)?;
                AuditTarget::Image {
                    explicit_version: spec != t.triple,
                    target: t,
                }
            }
        });
    }
    if diff {
        if recursive || sysroot.is_some() || target.is_some() || deny_absolute_rpath {
            bail!(
                "audit --diff cannot be combined with --recursive, --sysroot, --target or --deny-absolute-rpath"
            );
        }
        let [previous, current] = files.try_into().map_err(|_| {
            anyhow::anyhow!(
                "audit --diff requires exactly two files: <previous-binary> <current-binary>"
            )
        })?;
        return Ok(CliAction::AuditDiff {
            previous,
            current,
            json,
        });
    }
    if recursive && (sysroot.is_none() || target.is_none()) {
        bail!("audit --recursive requires --sysroot and --target");
    }
    if recursive
        && !matches!(&target, Some(AuditTarget::Image { target: t, .. }) if t.glibc().is_some() && !t.is_hurd())
    {
        bail!("audit --recursive requires a Linux GNU target");
    }
    if !recursive && sysroot.is_some() {
        bail!("audit --sysroot requires --recursive");
    }
    if files.is_empty() {
        bail!("pass a file to audit\n\n{AUDIT_USAGE}");
    }
    Ok(CliAction::Audit {
        target,
        sysroot,
        json,
        deny_absolute_rpath,
        files,
    })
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

fn native_prefix_arg(
    a: &OsStr,
    it: &mut impl Iterator<Item = OsString>,
    prefix: &mut Option<PathBuf>,
) -> Result<bool> {
    let value = if a == "--native-prefix" {
        it.next().context("--native-prefix needs a directory")?
    } else if let Some(value) = strip_os_prefix(a, "--native-prefix=") {
        value.to_owned()
    } else {
        return Ok(false);
    };
    if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
        bail!("--native-prefix needs a directory");
    }
    if prefix.replace(value.into()).is_some() {
        bail!("pass --native-prefix only once");
    }
    Ok(true)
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
            if manifest_path.replace(PathBuf::from(path)).is_some() {
                bail!("pass --manifest-path only once");
            }
        } else {
            bail!(
                "unexpected argument `{}` for `env`\n\n{ENV_USAGE}",
                a.to_string_lossy()
            );
        }
    }
    if specs.is_empty() {
        bail!("pass --target, for example --target aarch64-unknown-linux-gnu.2.17");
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

fn check_audit_target(t: &Target) -> Result<()> {
    use cargo_portable::Libc;
    if !cargo_portable::audit::supports_target(t)
        && !matches!(t.libc, Libc::Darwin | Libc::Mingw | Libc::Msvc)
    {
        bail!(
            "audit --target takes a Linux (GNU or musl), Android, BSD, Haiku, illumos, Solaris, macOS or Windows target, not `{t}`"
        );
    }
    Ok(())
}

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

fn parse_cargo(subcommand: &str, mut args: Vec<OsString>, offline: &mut bool) -> Result<CliAction> {
    let mut flags = args.iter().take_while(|a| *a != "--");
    let help = flags.clone().any(|a| a == "-h" || a == "--help");
    let targeted = flags.any(|a| a == "--target" || strip_os_prefix(a, "--target=").is_some());
    if help || !targeted {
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
    let is_build = matches!(subcommand, "build" | "b");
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
            if build.target_dir.replace(v.into()).is_some() {
                bail!("pass --target-dir only once");
            }
        } else if a == "--manifest-path" {
            let v = it.next().context("--manifest-path needs a value")?;
            manifest_path = Some(PathBuf::from(&v));
            rest.push(a);
            rest.push(v);
        } else if let Some(v) = strip_os_prefix(&a, "--manifest-path=") {
            manifest_path = Some(PathBuf::from(v));
            rest.push(a);
        } else if a == "--message-format" {
            let v = it.next().context("--message-format needs a value")?;
            user_message_format = Some(os_to_utf8(&v, "--message-format")?);
            rest.push(a);
            rest.push(v);
        } else if let Some(v) = strip_os_prefix(&a, "--message-format=") {
            user_message_format = Some(os_to_utf8(v, "--message-format")?);
            rest.push(a);
        } else if execution && let Some(v) = option_value(&a, "--runner", &mut it)? {
            if runner.replace(os_to_utf8(&v, "--runner")?).is_some() {
                bail!("pass --runner only once");
            }
        } else if execution && let Some(v) = option_value(&a, "--runtime", &mut it)? {
            if runtime.replace(PathBuf::from(v)).is_some() {
                bail!("pass --runtime only once");
            }
        } else {
            *offline |= a == "--offline" || a == "--frozen";
            rest.push(a);
        }
    }
    let mut wasm_count = 0;
    let mut apple_spec = None;
    if build.sbom {
        use cargo_portable::cross_sysroot::Libc;
        for spec in &specs {
            let t = Target::parse(spec)?;
            if !t.triple.contains("-linux-")
                || !matches!(t.libc, Libc::Glibc(_) | Libc::Musl)
                || t.triple.starts_with("hexagon-")
            {
                bail!("--sbom requires a Linux GNU or musl target using rust-lld");
            }
        }
    }
    for spec in &specs {
        match TargetKind::of(spec) {
            TargetKind::Native => {}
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
            rest,
            user_message_format,
        });
    }
    let (targets, universal) = expand_targets(&specs)?;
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

// Extract either spelling without imposing a command's validation rules.
fn raw_option_value(
    arg: &OsStr,
    flag: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Result<Option<OsString>> {
    if arg == flag {
        return args
            .next()
            .map(Some)
            .with_context(|| format!("{flag} needs a value"));
    }
    Ok(strip_os_prefix(arg, flag)
        .and_then(|v| strip_os_prefix(v, "="))
        .map(OsStr::to_owned))
}

fn option_value(
    arg: &OsStr,
    flag: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Result<Option<OsString>> {
    let value = raw_option_value(arg, flag, args)?;
    if let Some(v) = &value
        && (v.is_empty() || (arg == flag && v == "--"))
    {
        bail!("{flag} needs a value");
    }
    Ok(value)
}

fn sdk_option(
    arg: &OsStr,
    flag: &str,
    args: &mut impl Iterator<Item = OsString>,
) -> Result<Option<String>> {
    let Some(value) = raw_option_value(arg, flag, args)? else {
        return Ok(None);
    };
    if value.is_empty() || (arg == flag && value.as_encoded_bytes().starts_with(b"--")) {
        bail!("{flag} needs a value");
    }
    Ok(Some(os_to_utf8(&value, flag)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::cargo_flag_value;
    use crate::commands::cargo::external_words;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn parse_cli(args: Vec<OsString>) -> Result<CliAction> {
        super::parse_cli(args).map(|(action, _)| action)
    }

    #[test]
    fn offline_flags_respect_operands_and_command_boundaries() {
        let target = "--target=x86_64-unknown-linux-gnu";
        for (command, flag) in [
            ("fetch-macos-sdk", "--version"),
            ("fetch-macos-sdk", "--catalog-url"),
            ("fetch-msvc-sdk", "--crt-version"),
            ("fetch-msvc-sdk", "--sdk-version"),
        ] {
            let err = parse_cli(os(&[command, flag, "--offline"])).unwrap_err();
            assert_eq!(err.to_string(), format!("{flag} needs a value"));
        }
        let (action, offline) =
            super::parse_cli(os(&["env", target, "--manifest-path", "--offline"])).unwrap();
        assert!(!offline);
        assert!(
            matches!(action, CliAction::Env { manifest_path: Some(p), .. } if p.as_os_str() == "--offline")
        );
        for command in ["env", "sysroot", "prepare"] {
            assert!(
                super::parse_cli(os(&[command, "--offline", target]))
                    .unwrap()
                    .1
            );
        }
        assert!(
            !super::parse_cli(os(&["run", target, "--", "--offline"]))
                .unwrap()
                .1
        );
        let (action, offline) = super::parse_cli(os(&["build", target, "--frozen"])).unwrap();
        assert!(
            offline && matches!(action, CliAction::Cargo(args) if args.rest == os(&["--frozen"]))
        );
    }

    #[test]
    fn audit_rejects_duplicate_and_empty_options() {
        for (option, value) in [
            ("--target", "aarch64-unknown-linux-gnu"),
            ("--sysroot", "dir"),
        ] {
            for (args, reason) in [
                (
                    os(&["audit", option, value, &format!("{option}=other"), "app"]),
                    "only once",
                ),
                (
                    os(&["audit", &format!("{option}="), "app"]),
                    "needs a value",
                ),
                (os(&["audit", option, "--", "app"]), "needs a value"),
            ] {
                let err = parse_cli(args).unwrap_err().to_string();
                assert!(err.contains(option) && err.contains(reason), "{err}");
            }
        }
    }

    #[test]
    fn audit_separator_makes_all_remaining_arguments_paths() {
        assert!(
            matches!(parse_audit(os(&["--", "-app", "--json"])).unwrap(),
            CliAction::Audit { files, json: false, .. } if files == [PathBuf::from("-app"), PathBuf::from("--json")])
        );
        assert_eq!(
            parse_audit(os(&["--diff", "--", "-old", "--help"])).unwrap(),
            CliAction::AuditDiff {
                previous: "-old".into(),
                current: "--help".into(),
                json: false
            }
        );
    }

    #[test]
    fn target_support_depends_on_the_command() {
        for (spec, commands) in [
            (
                "x86_64-unknown-linux-gnu",
                "build check cc c++ env sysroot prepare audit",
            ),
            (
                "universal2-apple-darwin.12.0",
                "build check env sysroot prepare audit",
            ),
            ("aarch64-apple-ios.15.0", "build cc c++ prepare audit"),
            ("aarch64-apple-tvos.15.0", "build prepare audit"),
            ("wasm32-unknown-unknown", "build check cc c++ prepare"),
            ("wasm32v1-none", "build check prepare"),
            ("x86_64-fortanix-unknown-sgx", "build prepare"),
        ] {
            for cmd in [
                "build", "check", "cc", "c++", "env", "sysroot", "prepare", "audit",
            ] {
                let mut args = os(&[cmd, "--target", spec]);
                if cmd == "audit" {
                    args.push("app".into());
                }
                let result = parse_cli(args);
                assert_eq!(
                    result.is_ok(),
                    commands.split_whitespace().any(|c| c == cmd),
                    "{cmd} {spec}: {result:?}"
                );
            }
        }
    }

    #[test]
    fn prepare_rust_only_targets_use_the_underlying_triple() {
        let wasm = "--target=wasm32-unknown-unknown";
        assert!(
            matches!(parse_cli(os(&["prepare", wasm, wasm, "--target=aarch64-apple-ios.15.0", "--target=x86_64-unknown-linux-gnu"])).unwrap(),
            CliAction::Prepare { rust_only, targets, .. } if rust_only == ["wasm32-unknown-unknown", "aarch64-apple-ios"] && targets.len() == 1)
        );
        for option in ["--cxx", "--compiler-rt"] {
            assert!(parse_cli(os(&["prepare", wasm, option])).is_err());
        }
    }

    #[test]
    fn recursive_audit_requires_an_explicit_target_and_root() {
        let target = "--target=aarch64-unknown-linux-gnu.2.17";
        assert!(parse_audit(os(&["--recursive", target, "app"])).is_err());
        assert!(parse_audit(os(&["--recursive", "--sysroot=root", "app"])).is_err());
        assert!(parse_audit(os(&[target, "--sysroot=root", "app"])).is_err());
        assert!(parse_audit(os(&["--recursive", target, "--sysroot=root", "app"])).is_ok());
        assert!(
            parse_audit(os(&[
                "--recursive",
                "--target=x86_64-pc-windows-msvc",
                "--sysroot=root",
                "app.exe"
            ]))
            .is_err()
        );
    }

    #[test]
    fn sgx_audit_distinguishes_inspection_from_target_validation() {
        let err = parse_audit(os(&["--target", super::super::FORTANIX_SGX, "app"])).unwrap_err();
        assert!(err.to_string().contains("omit --target"));
    }

    #[test]
    fn audit_targets_include_musl_and_bsd() {
        for (target, ok) in [
            ("x86_64-unknown-linux-gnu.2.17", true),
            ("x86_64-unknown-linux-musl", true),
            ("i686-unknown-freebsd.14", true),
            ("x86_64-unknown-netbsd", true),
            ("aarch64-apple-darwin", true),
            ("x86_64-pc-windows-msvc", true),
            ("aarch64-linux-android.24", true),
            ("wasm32-wasip1", false),
        ] {
            let target = format!("--target={target}");
            assert_eq!(parse_audit(os(&[&target, "app"])).is_ok(), ok, "{target}");
            assert_eq!(
                parse_cargo("build", os(&["--audit", &target]), &mut false).is_ok(),
                ok,
                "{target}"
            );
        }
    }

    #[test]
    fn finds_cargo_flag_values_before_double_dash() {
        let args = os(&["--locked", "--target-dir", "/t", "--", "--target-dir=x"]);
        assert_eq!(
            cargo_flag_value(&args, "--target-dir"),
            Some(OsStr::new("/t"))
        );
        let args = os(&["--target-dir=/t", "--root", "r"]);
        assert_eq!(
            cargo_flag_value(&args, "--target-dir"),
            Some(OsStr::new("/t"))
        );
        let args = os(&["--", "--target-dir", "/t"]);
        assert_eq!(cargo_flag_value(&args, "--target-dir"), None);
        assert_eq!(
            cargo_flag_value(&os(&["--target-dir"]), "--target-dir"),
            None
        );
    }

    #[test]
    fn parse_cli_handles_prefix_and_missing_subcommand() {
        assert_eq!(parse_cli(os(&[])).unwrap(), CliAction::UsageError);
        assert_eq!(parse_cli(os(&["portable"])).unwrap(), CliAction::UsageError);
        assert_eq!(
            parse_cli(os(&["portable", "--version"])).unwrap(),
            CliAction::Version
        );
        assert!(parse_cli(os(&["portable", "--unknown"])).is_err());
        let err = parse_cli(os(&["portable", "+nightly", "build"])).unwrap_err();
        assert!(
            err.to_string().contains("`cargo +nightly portable build`"),
            "{err}"
        );
    }

    #[test]
    fn runtime_sbom_requires_one_explicit_target() {
        let target = "--target=x86_64-unknown-linux-gnu";
        for args in [
            &["sbom", "--runtime"][..],
            &["sbom", "--runtime", target, target],
            &["sbom", "--runtime", target, "--rust-std-provenance=a"],
            &["sbom", "--runtime", target, "--rust-src-provenance=b"],
            &["sbom", "--runtime", target, "--unknown"],
            &["sbom", "--runtime=true", target],
            &["sbom", "--target", "--runtime"],
        ] {
            assert!(parse_cli(os(args)).is_err(), "{args:?}");
        }
        assert!(matches!(
            parse_cli(os(&["sbom", target])).unwrap(),
            CliAction::Cargo(_)
        ));
        assert!(matches!(
            parse_cli(os(&["sbom", "--", "--runtime"])).unwrap(),
            CliAction::CargoPassthrough { .. }
        ));
        assert_eq!(
            parse_cli(os(&["sbom", "--help"])).unwrap(),
            parse_cli(os(&["help", "sbom"])).unwrap()
        );
    }

    #[test]
    fn parse_cli_passes_installed_subcommands_to_cargo() {
        assert_eq!(
            parse_cli(os(&["portable", "update", "-p", "serde"])).unwrap(),
            CliAction::CargoPassthrough {
                help: false,
                subcommand: "update".into(),
                args: os(&["-p", "serde"]),
            }
        );
        let action = parse_cli(os(&[
            "portable",
            "nextest",
            "run",
            "--target",
            "x86_64-unknown-linux-gnu.2.17",
            "--release",
        ]))
        .unwrap();
        assert_eq!(
            action,
            CliAction::Cargo(CargoArgs {
                build: BuildOptions::default(),
                subcommand: "nextest".into(),
                targets: vec![Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap()],
                rest: os(&["run", "--release"]),
                universal: false,
                native_prefix: None,
                manifest_path: None,
                user_message_format: None,
                runner: None,
            })
        );
        assert_eq!(
            parse_cli(os(&["portable", "nextest", "run"])).unwrap(),
            CliAction::CargoPassthrough {
                help: false,
                subcommand: "nextest".into(),
                args: os(&["run"])
            }
        );
        assert_eq!(
            parse_cli(os(&["portable", "help", "nextest"])).unwrap(),
            CliAction::CargoPassthrough {
                help: true,
                subcommand: "nextest".into(),
                args: os(&["--help"]),
            }
        );
        assert_eq!(external_words(&os(&["run", "--release", "x"])), 1);
        assert_eq!(external_words(&os(&["llvm-cov", "nextest"])), 2);
        assert_eq!(external_words(&os(&["--open"])), 0);
    }

    #[test]
    fn parse_cli_limits_runners_to_run_and_test() {
        for cmd in ["run", "r", "test", "t"] {
            let CliAction::Cargo(CargoArgs { runner, rest, .. }) = parse_cli(os(&[
                cmd,
                "--target=aarch64-unknown-linux-gnu",
                "--runtime=real root",
                "--runner=qemu",
                "--",
                "--runtime",
                "--runner=wine",
            ]))
            .unwrap() else {
                panic!()
            };
            assert!(runner.is_some());
            assert_eq!(rest, os(&["--", "--runtime", "--runner=wine"]));
        }
        let CliAction::Cargo(CargoArgs { runner, rest, .. }) = parse_cli(os(&[
            "nextest",
            "run",
            "--target=wasm32-wasip1",
            "--runner",
            "custom",
        ]))
        .unwrap() else {
            panic!()
        };
        assert!(runner.is_none());
        assert_eq!(rest, os(&["run", "--runner", "custom"]));

        for extra in [
            &["--runner"][..],
            &["--runner=wine"],
            &["--runner=unknown"],
            &["--runtime=root"],
            &["--runner=wasmtime", "--runtime=root"],
            &["--runner=wasmtime", "--target=wasm32-wasip2"],
            &["--runner=wasmtime", "--runner=wasmtime"],
        ] {
            let mut args = os(&["run", "--target=wasm32-wasip1"]);
            args.extend(os(extra));
            assert!(parse_cli(args).is_err(), "{extra:?}");
        }
    }

    #[test]
    fn parse_cli_preserves_double_dash_and_trailing_args() {
        let action = parse_cli(os(&[
            "portable",
            "test",
            "--release",
            "--target",
            "aarch64-unknown-linux-gnu.2.28",
            "--native-prefix=deps",
            "--",
            "--target",
            "x",
            "--native-prefix",
            "--help",
        ]))
        .unwrap();
        assert_eq!(
            action,
            CliAction::Cargo(CargoArgs {
                build: BuildOptions::default(),
                subcommand: "test".into(),
                targets: vec![Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap()],
                rest: os(&[
                    "--release",
                    "--",
                    "--target",
                    "x",
                    "--native-prefix",
                    "--help"
                ]),
                universal: false,
                native_prefix: Some("deps".into()),
                manifest_path: None,
                user_message_format: None,
                runner: None,
            })
        );
    }

    #[test]
    fn parse_cli_extracts_message_format_both_forms() {
        let spaced = parse_cli(os(&[
            "build",
            "--target=universal2-apple-darwin",
            "--message-format",
            "json",
        ]))
        .unwrap();
        assert_eq!(
            spaced,
            CliAction::Cargo(CargoArgs {
                build: BuildOptions::default(),
                subcommand: "build".into(),
                targets: vec![
                    Target::parse("aarch64-apple-darwin").unwrap(),
                    Target::parse("x86_64-apple-darwin").unwrap(),
                ],
                rest: os(&["--message-format", "json"]),
                universal: true,
                native_prefix: None,
                manifest_path: None,
                user_message_format: Some("json".into()),
                runner: None,
            })
        );

        let eq_short = parse_cli(os(&[
            "build",
            "--target=universal2-apple-darwin",
            "--message-format=short",
        ]))
        .unwrap();
        match eq_short {
            CliAction::Cargo(CargoArgs {
                rest,
                user_message_format,
                ..
            }) => {
                assert_eq!(rest, os(&["--message-format=short"]));
                assert_eq!(user_message_format.as_deref(), Some("short"));
            }
            other => panic!("expected Cargo, got {other:?}"),
        }

        let eq_json = parse_cli(os(&[
            "build",
            "--target=universal2-apple-darwin",
            "--message-format=json-diagnostic-rendered-ansi",
        ]))
        .unwrap();
        match eq_json {
            CliAction::Cargo(CargoArgs {
                rest,
                user_message_format,
                ..
            }) => {
                assert_eq!(
                    rest,
                    os(&["--message-format=json-diagnostic-rendered-ansi"])
                );
                assert_eq!(
                    user_message_format.as_deref(),
                    Some("json-diagnostic-rendered-ansi")
                );
            }
            other => panic!("expected Cargo, got {other:?}"),
        }
    }

    #[test]
    fn only_prepare_can_use_two_pins_for_one_triple() {
        for (old, new) in [
            (
                "--target=aarch64-unknown-linux-gnu.2.17",
                "--target=aarch64-unknown-linux-gnu.2.28",
            ),
            (
                "--target=x86_64-unknown-freebsd.14",
                "--target=x86_64-unknown-freebsd.15",
            ),
        ] {
            for cmd in ["build", "check", "test", "cc", "c++", "env"] {
                let err = parse_cli(os(&[cmd, new, old])).unwrap_err();
                assert!(err.to_string().contains("conflicting deployment targets"));
                assert!(parse_cli(os(&[cmd, old, old])).is_ok());
            }
            assert!(matches!(parse_cli(os(&["prepare", old, new])).unwrap(),
                CliAction::Prepare { targets, .. } if targets.len() == 2));
        }
    }

    #[test]
    fn prepare_expands_universal_and_cache_rejects_extra_args() {
        let args = os(&[
            "portable",
            "prepare",
            "--cxx",
            "--compiler-rt",
            "--target",
            UNIVERSAL2,
            "--target=x86_64-apple-darwin",
        ]);
        assert_eq!(
            parse_cli(args).unwrap(),
            CliAction::Prepare {
                rust_only: vec![],
                targets: vec![
                    Target::parse("aarch64-apple-darwin").unwrap(),
                    Target::parse("x86_64-apple-darwin").unwrap()
                ],
                compiler_rt: true,
                cxx: true
            }
        );
        assert!(parse_cli(os(&["prepare", "--cxx"])).is_err());
        assert!(parse_cli(os(&["prepare", "--accept-license"])).is_err());
        assert!(parse_cli(os(&["cache", "clean", "/"])).is_err());
        assert!(parse_cli(os(&["cache", "prune", "/"])).is_err());
        assert!(parse_cli(os(&["cache", "unknown"])).is_err());
    }

    #[test]
    fn parse_cli_sysroot_rejects_unknown_args() {
        assert!(
            parse_cli(os(&[
                "sysroot",
                "--target",
                "x86_64-unknown-linux-musl",
                "--release",
            ]))
            .is_err()
        );
        assert!(parse_cli(os(&["sysroot", "extra"])).is_err());
        let ok = parse_cli(os(&["sysroot", "--target=x86_64-unknown-linux-musl"])).unwrap();
        assert_eq!(
            ok,
            CliAction::Sysroot {
                targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
            }
        );
    }

    #[test]
    fn env_and_doctor_require_one_nonempty_manifest_when_given() {
        for command in [&["env"][..], &["doctor", "--project"]] {
            let parse = |flags: &[&str]| {
                let mut args = os(command);
                args.push("--target=wasm32-wasip1".into());
                args.extend(os(flags));
                parse_cli(args).unwrap_err().to_string()
            };
            assert_eq!(
                parse(&["--manifest-path=A", "--manifest-path", "B"]),
                "pass --manifest-path only once"
            );
            for flags in [
                &["--manifest-path="][..],
                &["--manifest-path", ""],
                &["--manifest-path", "--"],
            ] {
                assert_eq!(parse(flags), "--manifest-path needs a value");
            }
        }
    }

    #[test]
    fn parse_cli_env_validates_shell_and_unknown_args() {
        for flags in [["--json", "--shell=sh"], ["--shell=fish", "--json"]] {
            let err =
                parse_cli(os(&["env", "--target=wasm32-wasip1", flags[0], flags[1]])).unwrap_err();
            assert!(
                err.to_string()
                    .contains("--json cannot be used with --shell")
            );
        }
        for (name, expected) in [
            ("sh", Shell::Sh),
            ("fish", Shell::Fish),
            ("powershell", Shell::Powershell),
            ("pwsh", Shell::Powershell),
        ] {
            let action = parse_cli(os(&[
                "env",
                "--target",
                "x86_64-unknown-linux-musl",
                "--shell",
                name,
                "--cmake",
                "--manifest-path=/tmp/Cargo.toml",
            ]))
            .unwrap();
            assert_eq!(
                action,
                CliAction::Env {
                    targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
                    format: EnvFormat::Shell(expected),
                    extras: EnvExtras {
                        cmake: true,
                        ..Default::default()
                    },
                    native_prefix: None,
                    manifest_path: Some(PathBuf::from("/tmp/Cargo.toml")),
                }
            );
        }

        let bindgen_only = parse_cli(os(&[
            "env",
            "--target",
            "aarch64-unknown-linux-gnu.2.17",
            "--bindgen",
        ]))
        .unwrap();
        assert_eq!(
            bindgen_only,
            CliAction::Env {
                targets: vec![Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap()],
                format: EnvFormat::Shell(Shell::Sh),
                extras: EnvExtras {
                    bindgen: true,
                    ..Default::default()
                },
                native_prefix: None,
                manifest_path: None,
            }
        );

        let both = parse_cli(os(&[
            "env",
            "--target=aarch64-apple-darwin",
            "--cmake",
            "--meson",
            "--bindgen",
        ]))
        .unwrap();
        assert_eq!(
            both,
            CliAction::Env {
                targets: vec![Target::parse("aarch64-apple-darwin").unwrap()],
                format: EnvFormat::Shell(Shell::Sh),
                extras: EnvExtras {
                    cmake: true,
                    meson: true,
                    bindgen: true
                },
                native_prefix: None,
                manifest_path: None,
            }
        );

        assert!(
            parse_cli(os(&[
                "env",
                "--target",
                "x86_64-unknown-linux-musl",
                "--shell",
                "zsh",
            ]))
            .is_err()
        );
        assert!(
            parse_cli(os(&[
                "env",
                "--target",
                "x86_64-unknown-linux-musl",
                "--unknown",
            ]))
            .is_err()
        );
    }

    #[test]
    fn parse_cli_help_forms_and_cargo_passthrough() {
        assert_eq!(parse_cli(os(&["-h"])).unwrap(), CliAction::Help(USAGE));
        assert_eq!(parse_cli(os(&["--help"])).unwrap(), CliAction::Help(USAGE));
        assert_eq!(parse_cli(os(&["help"])).unwrap(), CliAction::Help(USAGE));
        assert_eq!(
            parse_cli(os(&["env", "--help"])).unwrap(),
            CliAction::Help(ENV_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["env", "-h"])).unwrap(),
            CliAction::Help(ENV_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["sysroot", "--help"])).unwrap(),
            CliAction::Help(SYSROOT_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["help", "env"])).unwrap(),
            CliAction::Help(ENV_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["help", "sysroot"])).unwrap(),
            CliAction::Help(SYSROOT_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["build", "--help"])).unwrap(),
            CliAction::CargoPassthrough {
                help: true,
                subcommand: "build".into(),
                args: os(&["--help"]),
            }
        );
        assert_eq!(
            parse_cli(os(&["build", "--release", "-h"])).unwrap(),
            CliAction::CargoPassthrough {
                help: true,
                subcommand: "build".into(),
                args: os(&["--release", "-h"]),
            }
        );
    }

    #[test]
    fn targetless_cargo_preserves_arguments_except_metadata_versions() {
        for (cmd, args, expected) in [
            (
                "build",
                vec!["--message-format=json"],
                vec!["--message-format=json"],
            ),
            ("b", vec!["--", "--help"], vec!["--", "--help"]),
            (
                "run",
                vec!["--", "--target=custom"],
                vec!["--", "--target=custom"],
            ),
            (
                "metadata",
                vec![
                    "--filter-platform",
                    "aarch64-unknown-linux-gnu.2.28",
                    "--filter-platform=x86_64-unknown-freebsd.14",
                    "--filter-platform=thumbv8m.main-none-eabi",
                    "--filter-platform=custom.json",
                    "--",
                    "--filter-platform=x86_64-unknown-linux-gnu.2.17",
                ],
                vec![
                    "--filter-platform",
                    "aarch64-unknown-linux-gnu",
                    "--filter-platform=x86_64-unknown-freebsd",
                    "--filter-platform=thumbv8m.main-none-eabi",
                    "--filter-platform=custom.json",
                    "--",
                    "--filter-platform=x86_64-unknown-linux-gnu.2.17",
                ],
            ),
        ] {
            assert_eq!(
                parse_cargo(cmd, os(&args), &mut false).unwrap(),
                CliAction::CargoPassthrough {
                    help: false,
                    subcommand: cmd.into(),
                    args: os(&expected)
                }
            );
        }
        assert!(parse_cargo("build", os(&["--target"]), &mut false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn parse_cli_preserves_non_utf8_manifest_path_and_cargo_args() {
        use std::os::unix::ffi::OsStringExt;

        let raw_path = OsString::from_vec(b"/tmp/bad\xff/Cargo.toml".to_vec());
        let raw_eq = OsString::from_vec(b"--manifest-path=/tmp/bad\xff/Cargo.toml".to_vec());
        let raw_extra = OsString::from_vec(b"arg\xff".to_vec());

        let env_action = parse_cli(vec![
            OsString::from("env"),
            OsString::from("--target=x86_64-unknown-linux-musl"),
            raw_eq.clone(),
        ])
        .unwrap();
        assert_eq!(
            env_action,
            CliAction::Env {
                targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
                format: EnvFormat::Shell(Shell::Sh),
                extras: EnvExtras::default(),
                native_prefix: None,
                manifest_path: Some(PathBuf::from(&raw_path)),
            }
        );

        let cargo_action = parse_cli(vec![
            OsString::from("build"),
            OsString::from("--target"),
            OsString::from("x86_64-unknown-linux-musl"),
            OsString::from("--manifest-path"),
            raw_path.clone(),
            raw_extra.clone(),
        ])
        .unwrap();
        assert_eq!(
            cargo_action,
            CliAction::Cargo(CargoArgs {
                build: BuildOptions::default(),
                subcommand: "build".into(),
                targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
                rest: vec![
                    OsString::from("--manifest-path"),
                    raw_path.clone(),
                    raw_extra
                ],
                universal: false,
                native_prefix: None,
                manifest_path: Some(PathBuf::from(raw_path)),
                user_message_format: None,
                runner: None,
            })
        );
    }

    #[test]
    fn parse_cli_cc_takes_target_anywhere_and_keeps_driver_args() {
        assert_eq!(
            parse_cli(os(&[
                "portable",
                "c++",
                "hello.cpp",
                "-o",
                "hello.exe",
                "--target=x86_64-pc-windows-gnullvm",
                "-O2",
            ]))
            .unwrap(),
            CliAction::Cc {
                target: CcTarget::Native(Target::parse("x86_64-pc-windows-gnullvm").unwrap()),
                driver: cargo_portable::DriverArgs {
                    args: ["hello.cpp", "-o", "hello.exe", "-O2"]
                        .map(String::from)
                        .into(),
                    ..Default::default()
                },
                cxx: true,
            }
        );
        assert_eq!(
            parse_cli(os(&[
                "cc",
                "--target",
                "aarch64-unknown-linux-gnu.2.17",
                "-c",
                "x.c"
            ]))
            .unwrap(),
            CliAction::Cc {
                target: CcTarget::Native(Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap()),
                driver: cargo_portable::DriverArgs {
                    args: vec!["-c".into(), "x.c".into()],
                    ..Default::default()
                },
                cxx: false,
            }
        );
        assert_eq!(
            parse_cli(os(&["cc", "--help"])).unwrap(),
            CliAction::Help(CC_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["help", "c++"])).unwrap(),
            CliAction::Help(CC_USAGE)
        );
        // With a target, --help goes to clang.
        assert!(matches!(
            parse_cli(os(&["cc", "--target=x86_64-unknown-linux-musl", "--help"])).unwrap(),
            CliAction::Cc { driver, .. } if driver.args == ["--help"]
        ));
        assert_eq!(
            parse_cli(os(&["cc", "x.c"])).unwrap(),
            parse_cli(os(&["cc", "-target", "native", "x.c"])).unwrap()
        );
        assert!(parse_cli(os(&["cc", "--target"])).is_err());
        assert!(parse_cli(os(&["cc", "--target=universal2-apple-darwin", "x.c"])).is_err());
        assert!(
            parse_cli(os(&[
                "cc",
                "--target=x86_64-unknown-linux-musl",
                "--target=aarch64-unknown-linux-musl",
                "x.c",
            ]))
            .is_err()
        );
    }

    #[test]
    fn standalone_freestanding_wasm_drivers() {
        for command in ["cc", "c++"] {
            for target in ["wasm32-freestanding", "wasm32-unknown-unknown"] {
                assert!(matches!(
                    parse_cli(os(&[command, "--target", target, "diff.cpp"])).unwrap(),
                    CliAction::Cc { target: CcTarget::FreestandingWasm, cxx, .. }
                        if cxx == (command == "c++")
                ));
            }
        }
    }

    #[test]
    fn standalone_targets_normalize_before_pin_selection() {
        for (alias, rust) in [
            ("aarch64-linux-gnu.2.17", "aarch64-unknown-linux-gnu.2.17"),
            ("x86_64-linux-musl", "x86_64-unknown-linux-musl"),
            ("aarch64-macos.13.0", "aarch64-apple-darwin.13.0"),
            ("arm64-apple-macos13.0", "aarch64-apple-darwin.13.0"),
            ("aarch64-macos-none", "aarch64-apple-darwin"),
            ("aarch64-ios", "aarch64-apple-ios"),
            ("arm64-apple-ios17.0", "aarch64-apple-ios.17.0"),
            (
                "arm64-apple-ios17.0-simulator",
                "aarch64-apple-ios-sim.17.0",
            ),
            ("x86_64-ios-simulator", "x86_64-apple-ios"),
            ("x86_64-w64-mingw32", "x86_64-pc-windows-gnu"),
            ("wasm32-wasi-musl", "wasm32-wasip1"),
            ("x86_64-freebsd.13", "x86_64-unknown-freebsd.13"),
            ("aarch64-linux-ohos", "aarch64-unknown-linux-ohos"),
            ("x86_64-windows-gnu", "x86_64-pc-windows-gnullvm"),
            ("x86-windows-gnu", "i686-pc-windows-gnullvm"),
            ("x86_64-w64-windows-gnu", "x86_64-pc-windows-gnu"),
            ("aarch64-windows-gnu", "aarch64-pc-windows-gnullvm"),
            ("aarch64-linux-android24", "aarch64-linux-android.24"),
            ("armv7a-linux-androideabi24", "armv7-linux-androideabi.24"),
            ("wasm32-wasi", "wasm32-wasip1"),
            ("wasm32-freestanding", "wasm32-unknown-unknown"),
        ] {
            let equivalent = parse_cli(os(&["cc", "--target", rust])).unwrap();
            assert_eq!(
                parse_cli(os(&["cc", "-target", alias])).unwrap(),
                equivalent
            );
            let base = rust.split('.').next().unwrap();
            for (first, second) in [(base, alias), (alias, base)] {
                assert_eq!(
                    parse_cli(os(&["cc", "-target", first, "--target", second])).unwrap(),
                    equivalent
                );
            }
        }
        for (pin, injected) in [
            (
                "armv7-linux-gnueabihf.2.28",
                "--target=arm-unknown-linux-gnueabihf",
            ),
            (
                "armv7-linux-musleabihf",
                "--target=arm-unknown-linux-musleabihf",
            ),
        ] {
            assert_eq!(
                parse_cli(os(&["cc", "-target", pin, injected])).unwrap(),
                parse_cli(os(&["cc", "-target", pin])).unwrap()
            );
        }
        for conflict in [
            "arm-linux-gnueabi",
            "arm-linux-gnueabihf.2.17",
            "arm-linux-musleabihf",
        ] {
            assert!(
                parse_cli(os(&[
                    "cc",
                    "-target",
                    "armv7-linux-gnueabihf.2.28",
                    "-target",
                    conflict
                ]))
                .is_err()
            );
        }
        let base = "armv7a-linux-androideabi";
        let pinned = "armv7a-linux-androideabi24";
        assert!(parse_cli(os(&["cc", "-target", base])).is_err());
        for (a, b) in [(base, pinned), (pinned, base)] {
            assert_eq!(
                parse_cli(os(&["cc", "-target", a, "--target", b])).unwrap(),
                parse_cli(os(&["cc", "-target", pinned])).unwrap()
            );
        }
        assert!(
            parse_cli(os(&[
                "cc",
                "-target",
                "aarch64-macos.13.0",
                "--target=aarch64-apple-darwin.13.0.1"
            ]))
            .is_err()
        );
        assert!(
            parse_cli(os(&[
                "cc",
                "-target",
                "aarch64-linux-gnu.2.17",
                "--target=aarch64-unknown-linux-gnu.2.28"
            ]))
            .is_err()
        );
    }

    #[test]
    fn driver_options_are_not_extracted_from_operands_or_literal_paths() {
        let args = [
            "-MT",
            "--target=wasm32-wasi",
            "-o",
            "--offline",
            "-sectcreate",
            "SEG",
            "SEC",
            "--native-prefix=dir",
            "--",
            "-target",
            "--offline",
        ];
        let mut line = os(&["cc", "-target", "x86_64-linux-musl"]);
        line.extend(os(&args));
        let CliAction::Cc {
            driver,
            target: CcTarget::Native(target),
            ..
        } = parse_cli(line).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(target.triple, "x86_64-unknown-linux-musl");
        assert_eq!(driver.args, args);
        assert!(!driver.offline);
        assert!(driver.native_prefix.is_none());
    }

    #[test]
    fn parse_cli_fetch_macos_sdk_flags_and_help() {
        assert_eq!(
            parse_cli(os(&["fetch-macos-sdk"])).unwrap(),
            CliAction::FetchMacosSdk {
                version: None,
                catalog_url: None,
                list: false,
            }
        );
        assert_eq!(
            parse_cli(os(&[
                "portable",
                "fetch-macos-sdk",
                "--version",
                "15.4",
                "--catalog-url",
                "https://example.test/catalog.sucatalog",
                "--list",
            ]))
            .unwrap(),
            CliAction::FetchMacosSdk {
                version: Some("15.4".into()),
                catalog_url: Some("https://example.test/catalog.sucatalog".into()),
                list: true,
            }
        );
        assert_eq!(
            parse_cli(os(&[
                "fetch-macos-sdk",
                "--version=MacOSX15.4.sdk",
                "--catalog-url=https://example.test/c.sucatalog",
            ]))
            .unwrap(),
            CliAction::FetchMacosSdk {
                version: Some("MacOSX15.4.sdk".into()),
                catalog_url: Some("https://example.test/c.sucatalog".into()),
                list: false,
            }
        );
        assert_eq!(
            parse_cli(os(&["fetch-macos-sdk", "--help"])).unwrap(),
            CliAction::Help(FETCH_MACOS_SDK_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["fetch-macos-sdk", "-h"])).unwrap(),
            CliAction::Help(FETCH_MACOS_SDK_USAGE)
        );
        assert_eq!(
            parse_cli(os(&["help", "fetch-macos-sdk"])).unwrap(),
            CliAction::Help(FETCH_MACOS_SDK_USAGE)
        );
        assert!(parse_cli(os(&["fetch-macos-sdk", "--unknown"])).is_err());
        assert!(parse_cli(os(&["fetch-macos-sdk", "--version"])).is_err());
        assert!(parse_cli(os(&["fetch-macos-sdk", "--version="])).is_err());
        assert!(parse_cli(os(&["fetch-macos-sdk", "--catalog-url"])).is_err());
        assert!(parse_cli(os(&["fetch-macos-sdk", "--catalog-url="])).is_err());
    }
}
