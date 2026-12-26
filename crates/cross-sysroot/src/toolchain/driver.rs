//! Optional standalone probe cache. Let rustup select the toolchain on each
//! invocation; neither the proxy's timestamp nor the cwd identifies it.

use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use object::read::macho::{FatArch, MachHeader, MachOFatFile};
use object::{FileKind, LittleEndian, macho};

use super::{Probe, Toolchain, output, which};
use crate::{cache, env_vars};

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
mod tests {
    use super::*;
    #[cfg(target_arch = "aarch64")]
    use macho::{CPU_TYPE_ARM64 as HOST, CPU_TYPE_X86_64 as OTHER};
    #[cfg(target_arch = "x86_64")]
    use macho::{CPU_TYPE_ARM64 as OTHER, CPU_TYPE_X86_64 as HOST};
    use macho::{FAT_MAGIC, FAT_MAGIC_64, MH_EXECUTE, MH_MAGIC_64};

    #[test]
    fn universal_slices_do_not_share_probe_results() {
        let ids = [String::from("universal-rustc")];
        assert_ne!(probe_key("aarch64", &ids), probe_key("x86_64", &ids));
    }

    fn recognized(bytes: &[u8]) -> bool {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), bytes).unwrap();
        native(file.path()).is_some()
    }

    fn fat(magic: u32) -> Vec<u8> {
        let mut words = vec![magic, 2];
        for (cpu, offset) in [(OTHER, 128), (HOST, 160)] {
            if magic == FAT_MAGIC {
                words.extend([cpu, 0, offset, 32, 0]);
            } else {
                words.extend([cpu, 0, 0, offset, 0, 32, 0, 0]);
            }
        }
        let mut bytes: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
        bytes.resize(128, 0);
        for cpu in [OTHER, HOST] {
            let header = [MH_MAGIC_64, cpu, 0, MH_EXECUTE, 0, 0, 0, 0];
            bytes.extend(header.into_iter().flat_map(u32::to_le_bytes));
        }
        bytes
    }

    #[test]
    fn universal_requires_a_matching_64_bit_executable() {
        for magic in [FAT_MAGIC, FAT_MAGIC_64] {
            let bytes = fat(magic);
            assert!(recognized(&bytes));
            assert!(!recognized(&bytes[..191]));
            for (offset, word) in [
                (160, macho::MH_MAGIC),
                (164, OTHER),
                (172, macho::MH_OBJECT),
            ] {
                let mut invalid = bytes.clone();
                invalid[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
                assert!(!recognized(&invalid));
            }
        }
    }

    #[test]
    fn rejects_foreign_only_short_and_overflowing_slices() {
        let mut bytes = fat(FAT_MAGIC);
        bytes[4..8].copy_from_slice(&1u32.to_be_bytes());
        assert!(!recognized(&bytes));
        let mut bytes = fat(FAT_MAGIC);
        bytes[40..44].copy_from_slice(&16u32.to_be_bytes());
        assert!(!recognized(&bytes));
        let mut bytes = fat(FAT_MAGIC_64);
        bytes[48..56].copy_from_slice(&u64::MAX.to_be_bytes());
        assert!(!recognized(&bytes));
    }

    #[test]
    fn java_class_magic_is_not_enough() {
        let mut bytes = vec![0; 2048];
        bytes[..8].copy_from_slice(b"\xca\xfe\xba\xbe\0\0\0\x3d");
        assert!(!recognized(&bytes));
    }
}
