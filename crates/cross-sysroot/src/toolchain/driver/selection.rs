//! Remember only that rustup confirmed an exact installation, never a path
//! to execute or a mapping from shorthand channels to installed toolchains.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{cache, env_vars, output};

pub(super) fn resolve(rustup: &Path, home: &Path, toolchains: &Path) -> Option<PathBuf> {
    let candidate = candidate(rustup, home, toolchains);
    if let Some((exe, key)) = &candidate
        && cache::read_metadata::<bool>(key) == Some(true)
    {
        return Some(exe.clone());
    }
    let selected = output(
        Command::new(std::path::absolute(rustup).ok()?)
            .env(env_vars::RUSTUP_AUTO_INSTALL, "0")
            .args(["which", "rustc"]),
    )
    .ok()?;
    let exe = PathBuf::from(selected.trim());
    if let Some((expected, key)) = candidate
        && expected == exe
    {
        cache::store_metadata(&key, &true);
    }
    Some(exe)
}

fn candidate(rustup: &Path, home: &Path, toolchains: &Path) -> Option<(PathBuf, String)> {
    // Leave alternate host selection, fallback settings and unfamiliar rustup
    // modes to rustup. Never infer a toolchain from the installed set.
    if std::env::vars_os().any(|(k, _)| {
        k.as_encoded_bytes().starts_with(b"RUSTUP_")
            && k != env_vars::RUSTUP_HOME
            && k != env_vars::RUSTUP_TOOLCHAIN
            && k != "RUSTUP_AUTO_INSTALL"
    }) || Path::new("/etc/rustup/settings.toml").try_exists().ok()?
    {
        return None;
    }
    let explicit = std::env::var_os(env_vars::RUSTUP_TOOLCHAIN);
    let settings = fs::read_to_string(home.join("settings.toml")).ok()?;
    installation(
        rustup,
        toolchains,
        &settings,
        explicit.as_deref(),
        &std::env::current_dir().ok()?,
    )
}

fn installation(
    rustup: &Path,
    toolchains: &Path,
    settings: &str,
    explicit: Option<&std::ffi::OsStr>,
    cwd: &Path,
) -> Option<(PathBuf, String)> {
    let name = match explicit {
        Some(name) => name.to_str()?.to_owned(),
        None => unambiguous_default(settings, cwd)?,
    };
    if Path::new(&name).file_name()? != name.as_str() {
        return None;
    }
    let exe = toolchains.join(name).join("bin/rustc");
    if exe.canonicalize().ok()? != exe {
        return None;
    }
    let inputs = (
        std::env::consts::ARCH,
        cache::file_id(rustup)?,
        cache::hash(settings.as_bytes()),
        explicit.is_some(),
        cache::file_id(&exe)?,
    );
    let key = cache::hash(format!("{inputs:?}").as_bytes());
    Some((exe, format!("rustc/selection-v1-{key}")))
}

fn unambiguous_default(settings: &str, cwd: &Path) -> Option<String> {
    let settings: toml::Table = toml::from_str(settings).ok()?;
    if settings.get("version")?.as_str()? != "12"
        || !settings.get("overrides")?.as_table()?.is_empty()
    {
        return None;
    }
    for dir in cwd.ancestors() {
        for file in ["rust-toolchain", "rust-toolchain.toml"] {
            if dir.join(file).try_exists().ok()? {
                return None;
            }
        }
    }
    Some(settings.get("default_toolchain")?.as_str()?.to_owned())
}

#[cfg(test)]
mod tests;
