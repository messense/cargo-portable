//! Optional standalone probe cache. Only reuse a proxy selection confirmed by rustup.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use object::read::macho::{FatArch, MachHeader, MachOFatFile};
use object::{FileKind, LittleEndian, macho};

use super::{Probe, Toolchain, output, which};
use crate::{cache, env_vars};

mod selection;

fn native(exe: &Path) -> Option<()> {
    let mut file = fs::File::open(exe).ok()?;
    let mut header = [0; 16];
    file.read_exact(&mut header).ok()?;
    match FileKind::parse(&header[..]).ok()? {
        FileKind::Elf32 | FileKind::Elf64 | FileKind::MachO64 => Some(()),
        FileKind::MachOFat32 => universal::<macho::FatArch32>(file),
        FileKind::MachOFat64 => universal::<macho::FatArch64>(file),
        _ => None,
    }
}

fn universal<F: FatArch>(file: fs::File) -> Option<()> {
    let cpu = match std::env::consts::ARCH {
        "aarch64" => macho::CPU_TYPE_ARM64,
        "x86_64" => macho::CPU_TYPE_X86_64,
        _ => return None,
    };
    let len = file.metadata().ok()?.len();
    let data = object::read::ReadCache::new(file);
    // Bound the table read: Java classes share FAT_MAGIC and their version
    // would be interpreted as an architecture count (at least 45).
    let limit = size_of::<macho::FatHeader>() + 32 * size_of::<F>();
    let fat = MachOFatFile::<F>::parse(data.range(0, limit as u64)).ok()?;
    let arch = fat.arches().iter().find(|a| a.cputype() == cpu)?;
    let (offset, size) = arch.file_range();
    let table_end = size_of::<macho::FatHeader>() + size_of_val(fat.arches());
    if offset < table_end as u64 || offset.checked_add(size)? > len {
        return None;
    }
    let header = macho::MachHeader64::<LittleEndian>::parse(data.range(offset, size), 0).ok()?;
    let endian = header.endian().ok()?;
    (header.cputype(endian) == cpu && header.filetype(endian) == macho::MH_EXECUTE).then_some(())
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
        exe = selection::resolve(&rustup, &home, &toolchains)?;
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

fn probe_key(arch: &str, ids: &[String]) -> String {
    // Native and Rosetta processes can execute different slices of the same files.
    format!(
        "rustc/probe-v1-{arch}-{}",
        cache::hash(ids.concat().as_bytes())
    )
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
    let key = probe_key(std::env::consts::ARCH, &ids);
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

#[cfg(all(test, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod tests;
