//! Optional standalone probe cache. Let rustup select the toolchain on each
//! invocation; neither the proxy's timestamp nor the cwd identifies it.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{Probe, Toolchain, output, which};
use crate::{cache, env_vars};

fn native(exe: &Path) -> Option<()> {
    let mut header = [0; 16];
    fs::File::open(exe).ok()?.read_exact(&mut header).ok()?;
    match object::FileKind::parse(&header[..]).ok()? {
        object::FileKind::Elf32 | object::FileKind::Elf64 | object::FileKind::MachO64 => Some(()),
        _ => None,
    }
}

fn managed_compiler(rustc: &Path) -> Option<PathBuf> {
    if rustc.file_name()? != "rustc" || cache::loader_overridden() {
        return None;
    }
    let mut exe = if rustc.components().count() == 1 {
        which("rustc")?
    } else {
        rustc.to_owned()
    };
    let home = std::env::var_os(env_vars::RUSTUP_HOME)
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".rustup")))?;
    let toolchains = home.join("toolchains").canonicalize().ok()?;
    let proxy = exe.metadata().ok()?;
    let rustup = exe.with_file_name("rustup");
    if rustup
        .metadata()
        .is_ok_and(|m| (m.dev(), m.ino()) == (proxy.dev(), proxy.ino()))
    {
        // Other multicall programs also share an inode across these names.
        let cargo = std::env::var_os(env_vars::CARGO_HOME)
            .map(PathBuf::from)
            .or_else(|| Some(dirs::home_dir()?.join(".cargo")))?;
        if exe.file_name()? != "rustc"
            || rustup.canonicalize().ok()? != cargo.join("bin").canonicalize().ok()?.join("rustup")
        {
            return None;
        }
        native(&rustup)?;
        // Explicit linked toolchains need the proxy's environment. Avoid an
        // extra `which` when we already know we cannot cache the result.
        if let Some(name) = std::env::var_os(env_vars::RUSTUP_TOOLCHAIN)
            && (Path::new(&name).is_absolute() || toolchains.join(name).is_symlink())
        {
            return None;
        }
        exe = output(
            Command::new(std::path::absolute(rustup).ok()?)
                .env("RUSTUP_AUTO_INSTALL", "0")
                .args(["which", "rustc"]),
        )
        .ok()?
        .trim()
        .into();
    }

    // Exclude linked toolchains, arbitrary launchers and non-rustup installs.
    let exe = exe.canonicalize().ok()?;
    let root = exe.ancestors().nth(2)?;
    if root.parent()? != toolchains
        || !exe.ends_with("bin/rustc")
        || !root
            .join("lib/rustlib/multirust-channel-manifest.toml")
            .is_file()
    {
        return None;
    }
    native(&exe)?;
    Some(exe)
}

pub(super) fn cached(rustc: PathBuf) -> Option<Probe<'static>> {
    let exe = managed_compiler(&rustc)?;
    let root = exe.ancestors().nth(2)?;
    // rustc is a small launcher. Most of the compiler lives in shared libraries.
    let mut ids = vec![cache::file_id(&exe)?];
    for entry in fs::read_dir(root.join("lib")).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        if name.starts_with("librustc_driver") || name.starts_with("libLLVM") {
            ids.push(cache::file_id(&entry.path())?);
        }
    }
    ids.sort();
    let key = format!("rustc/probe-v1-{}", cache::hash(ids.concat().as_bytes()));
    if let Some(vv) = cache::read_metadata::<String>(&key)
        && let Ok(probe) = Toolchain::from_version(rustc.clone(), &vv, |_| Ok(root.to_owned()))
        && root
            .file_name()?
            .to_str()?
            .ends_with(&probe.toolchain().host)
    {
        return Some(probe);
    }
    let vv = output(Command::new(&exe).arg("-vV")).ok()?;
    let sysroot = output(Command::new(&exe).arg("--print=sysroot")).ok()?;
    if Path::new(sysroot.trim()) != root {
        return None;
    }
    let probe = Toolchain::from_version(rustc, &vv, |_| Ok(root.to_owned())).ok()?;
    cache::store_metadata(&key, &vv);
    Some(probe)
}
