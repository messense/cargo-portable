//! Shared CLI option-value extraction and target-spec expansion helpers.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use cargo_portable::Target;

use super::target::TargetKind;
use super::{os_to_utf8, strip_os_prefix};

pub(super) fn set_once<T>(slot: &mut Option<T>, value: T, message: &'static str) -> Result<()> {
    if slot.replace(value).is_some() {
        bail!("{message}");
    }
    Ok(())
}

pub(super) fn native_targets(specs: &[String], command: &str) -> Result<(Vec<Target>, bool)> {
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
pub(super) fn expand_targets(specs: &[String]) -> Result<(Vec<Target>, bool)> {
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

pub(super) fn native_prefix_arg(
    a: &OsStr,
    it: &mut impl Iterator<Item = OsString>,
    prefix: &mut Option<PathBuf>,
) -> Result<bool> {
    let Some(value) = raw_option_value(a, "--native-prefix", it)
        .map_err(|_| anyhow::anyhow!("--native-prefix needs a directory"))?
    else {
        return Ok(false);
    };
    if value.is_empty() || value.as_encoded_bytes().starts_with(b"--") {
        bail!("--native-prefix needs a directory");
    }
    set_once(prefix, value.into(), "pass --native-prefix only once")?;
    Ok(true)
}

// Extract either spelling without imposing a command's validation rules.
pub(super) fn raw_option_value(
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

pub(super) fn option_value(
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

pub(super) fn sdk_option(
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

/// Extract a Cargo flag value while forwarding the original argument(s) into `rest`.
pub(super) fn passthrough_option(
    arg: &OsStr,
    flag: &str,
    args: &mut impl Iterator<Item = OsString>,
    rest: &mut Vec<OsString>,
) -> Result<Option<OsString>> {
    if arg == flag {
        let v = args
            .next()
            .with_context(|| format!("{flag} needs a value"))?;
        rest.push(arg.to_owned());
        rest.push(v.clone());
        return Ok(Some(v));
    }
    if let Some(v) = strip_os_prefix(arg, flag).and_then(|v| strip_os_prefix(v, "=")) {
        let v = v.to_owned();
        rest.push(arg.to_owned());
        return Ok(Some(v));
    }
    Ok(None)
}
