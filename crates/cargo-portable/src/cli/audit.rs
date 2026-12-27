//! CLI parser for `cargo portable audit` and `audit --diff`.

use std::ffi::OsString;
use std::path::PathBuf;

use anyhow::{Result, bail};
use cargo_portable::{Libc, Target, apple};

use super::options::{option_value, set_once};
use super::target::TargetKind;
use super::usage::AUDIT_USAGE;
use super::{AuditTarget, CliAction, os_to_utf8};

pub(super) fn check_audit_target(t: &Target) -> Result<()> {
    if !cargo_portable::audit::supports_target(t)
        && !matches!(t.libc, Libc::Darwin | Libc::Mingw | Libc::Msvc)
    {
        bail!(
            "audit --target takes a Linux (GNU or musl), Android, BSD, Haiku, illumos, Solaris, macOS or Windows target, not `{t}`"
        );
    }
    Ok(())
}

pub(super) fn parse_audit(args: Vec<OsString>) -> Result<CliAction> {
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
            set_once(&mut sysroot, PathBuf::from(v), "pass --sysroot only once")?;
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
