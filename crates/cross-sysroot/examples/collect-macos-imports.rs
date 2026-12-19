//! Read one thin or universal client from stdin. Never load or execute the input.
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Read};

use anyhow::{Context, Result, ensure};
use object::macho::*;
use object::read::macho::{FatArch, MachHeader, MachOFatFile32, MachOFatFile64, Nlist};
use object::{FileKind, LittleEndian as LE};
use serde::Serialize;

#[derive(Serialize)]
struct Client<'a> {
    arch: &'static str,
    minimum: [u32; 3],
    frameworks: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

fn client(data: &[u8]) -> Result<Option<Client<'_>>> {
    let header = MachHeader64::<LE>::parse(data, 0)?;
    let arch = match (
        header.cputype(LE),
        header.cpusubtype(LE) & !CPU_SUBTYPE_MASK,
    ) {
        (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL) => "arm64",
        (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL) => "x86_64",
        _ => return Ok(None),
    };
    if !matches!(header.filetype(LE), MH_EXECUTE | MH_DYLIB | MH_BUNDLE)
        || header.flags(LE) & (MH_TWOLEVEL | MH_FORCE_FLAT) != MH_TWOLEVEL
    {
        return Ok(None);
    }

    let mut commands = header.load_commands(LE, data, 0)?;
    let mut minimum = None;
    let mut table = None;
    let mut frameworks = BTreeMap::<_, BTreeSet<_>>::new();
    // Every dependency occupies an ordinal, even if it cannot supply evidence.
    let mut libraries = vec![None];
    while let Some(cmd) = commands.next()? {
        if let Some(lib) = cmd.dylib()? {
            let path = str::from_utf8(cmd.string(LE, lib.dylib.name)?)?;
            let flags = cmd.dylib_use_flags(LE, lib)?.unwrap_or(0);
            let strong = !matches!(cmd.cmd(), LC_LOAD_WEAK_DYLIB | LC_LAZY_LOAD_DYLIB)
                && flags & (DYLIB_USE_WEAK_LINK | DYLIB_USE_DELAYED_INIT) == 0
                && path.starts_with("/System/Library/Frameworks/");
            if strong {
                frameworks.entry(path).or_default();
            }
            libraries.push(strong.then_some(path));
        } else if let Some(version) = cmd.build_version()? {
            if version.platform.get(LE) != PLATFORM_MACOS || minimum.is_some() {
                return Ok(None);
            }
            minimum = Some(version.minos.get(LE));
        } else if cmd.cmd() == LC_VERSION_MIN_MACOSX {
            ensure!(minimum.is_none(), "duplicate deployment target");
            minimum = Some(cmd.data::<VersionMinCommand<LE>>()?.version.get(LE));
        } else if let Some(symtab) = cmd.symtab()? {
            table = Some(symtab.symbols::<MachHeader64<LE>, _>(LE, data)?);
        }
    }
    let Some(v) = minimum.filter(|v| *v != 0) else {
        return Ok(None);
    };
    if let Some(table) = table {
        for sym in table.iter() {
            let ordinal = sym.library_ordinal(LE);
            if sym.n_type() != N_EXT | N_UNDF
                || sym.n_desc(LE) & N_WEAK_REF != 0
                || !(1..=MAX_LIBRARY_ORDINAL).contains(&ordinal)
            {
                continue;
            }
            if let Some(path) = libraries
                .get(ordinal as usize)
                .context("invalid library ordinal")?
            {
                let name = str::from_utf8(sym.name(LE, table.strings())?)?;
                frameworks.entry(path).or_default().insert(name);
            }
        }
    }
    Ok(Some(Client {
        arch,
        minimum: [v >> 16, (v >> 8) & 255, v & 255],
        frameworks,
    }))
}

fn fat<'a>(data: &'a [u8], arches: &[impl FatArch]) -> Result<Vec<Client<'a>>> {
    let mut clients = Vec::new();
    for arch in arches {
        if matches!(arch.cputype(), CPU_TYPE_ARM64 | CPU_TYPE_X86_64)
            && let Some(slice) = client(arch.data(data)?)?
        {
            clients.push(slice);
        }
    }
    Ok(clients)
}

fn collect(data: &[u8]) -> Result<Vec<Client<'_>>> {
    match FileKind::parse(data)? {
        FileKind::MachOFat32 => fat(data, MachOFatFile32::parse(data)?.arches()),
        FileKind::MachOFat64 => fat(data, MachOFatFile64::parse(data)?.arches()),
        FileKind::MachO64 => Ok(client(data)?.into_iter().collect()),
        _ => Ok(Vec::new()),
    }
}

fn main() -> Result<()> {
    let mut data = Vec::new();
    io::stdin().read_to_end(&mut data)?;
    serde_json::to_writer(io::stdout().lock(), &collect(&data)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn only_strong_two_level_macos_imports_keep_their_ordinals() -> Result<()> {
        let mut commands = words(&[LC_BUILD_VERSION, 24, PLATFORM_MACOS, 0x0b0201, 0, 0]);
        let path = "/System/Library/Frameworks/Test.framework/Test";
        for (cmd, name) in [
            (LC_LOAD_DYLIB, "/usr/lib/libSystem.B.dylib"),
            (LC_LOAD_WEAK_DYLIB, path),
            (LC_LOAD_DYLIB, path),
        ] {
            let size = (25 + name.len()).next_multiple_of(8);
            commands.extend(words(&[cmd, size as u32, 24, 0, 0, 0]));
            commands.extend(name.as_bytes());
            commands.resize(commands.len() + size - 24 - name.len(), 0);
        }
        let symoff = 32 + commands.len() as u32 + 24;
        let names = b"\0_sys\0_lib\0_ref\0_yes\0_dyn\0";
        commands.extend(words(&[
            LC_SYMTAB,
            24,
            symoff,
            5,
            symoff + 80,
            names.len() as u32,
        ]));
        let mut data = words(&[
            MH_MAGIC_64,
            CPU_TYPE_ARM64,
            CPU_SUBTYPE_ARM64_ALL,
            MH_EXECUTE,
            5,
            commands.len() as u32,
            MH_TWOLEVEL,
            0,
        ]);
        data.extend(commands);
        for (index, desc) in [
            (1, 0x100),
            (6, 0x200),
            (11, 0x340),
            (16, 0x300),
            (21, 0xfe00),
        ] {
            data.extend(words(&[index, desc << 16 | u32::from(N_EXT), 0, 0]));
        }
        data.extend(names);
        let clients = collect(&data)?;
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].minimum, [11, 2, 1]);
        assert_eq!(
            clients[0].frameworks,
            BTreeMap::from([(path, BTreeSet::from(["_yes"]))])
        );
        data[40..44].copy_from_slice(&PLATFORM_IOS.to_le_bytes());
        assert!(collect(&data)?.is_empty());
        Ok(())
    }
}
