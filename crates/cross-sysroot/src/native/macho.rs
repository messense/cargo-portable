//! Check actual deployment requirements even when older packages omit __osx.
use crate::target::MacosVersion;
use anyhow::{Context, Result, ensure};
use object::{
    Architecture, LittleEndian as LE, Object, macho,
    read::macho::{LoadCommandVariant, MachOFile64},
};

pub(super) fn check(bytes: &[u8], machine: Architecture, floor: MacosVersion) -> Result<()> {
    let file = MachOFile64::<LE>::parse(bytes)?;
    let subtype = match machine {
        Architecture::Aarch64 => macho::CPU_SUBTYPE_ARM64_ALL,
        Architecture::X86_64 => macho::CPU_SUBTYPE_X86_64_ALL,
        _ => anyhow::bail!("unsupported Mach-O architecture {machine:?}"),
    };
    ensure!(
        file.architecture() == machine
            && file.macho_header().cpusubtype.get(LE) & !macho::CPU_SUBTYPE_MASK == subtype
            && file.macho_header().filetype.get(LE) == macho::MH_DYLIB,
        "expected a thin {machine:?} Mach-O dylib"
    );
    let mut commands = file.macho_load_commands()?;
    let mut minimum = None;
    let mut has_id = false;
    while let Some(cmd) = commands.next()? {
        let version = match cmd.variant()? {
            LoadCommandVariant::BuildVersion(v) => {
                ensure!(
                    v.platform.get(LE) == macho::PLATFORM_MACOS,
                    "expected macOS platform"
                );
                v.minos.get(LE)
            }
            LoadCommandVariant::VersionMin(v) => {
                ensure!(
                    v.cmd.get(LE) == macho::LC_VERSION_MIN_MACOSX,
                    "expected macOS platform"
                );
                v.version.get(LE)
            }
            LoadCommandVariant::IdDylib(id) => {
                let name = std::str::from_utf8(cmd.string(LE, id.dylib.name)?)?;
                ensure!(
                    !has_id
                        && name.strip_prefix("@rpath/").is_some_and(|file| {
                            file.ends_with(".dylib")
                                && !file.contains('/')
                                && super::archive::safe(file)
                        }),
                    "expected a relocatable @rpath dylib install name, got {name}"
                );
                has_id = true;
                continue;
            }
            _ => continue,
        };
        ensure!(
            version != 0 && minimum.is_none(),
            "invalid or duplicate deployment version"
        );
        minimum = Some(MacosVersion(
            (version >> 16) as u16,
            (version >> 8) as u8,
            version as u8,
        ));
    }
    ensure!(has_id, "missing dylib install name");
    let minimum = minimum.context("missing macOS deployment version")?;
    ensure!(
        minimum <= floor,
        "library requires macOS {minimum}, target is {floor}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_relocatable_macos_dylib_at_or_below_floor() -> Result<()> {
        let mut words = [
            macho::MH_MAGIC_64,
            macho::CPU_TYPE_ARM64,
            macho::CPU_SUBTYPE_ARM64_ALL,
            macho::MH_DYLIB,
            2,
            72,
            0,
            0,
            macho::LC_BUILD_VERSION,
            24,
            macho::PLATFORM_MACOS,
            11 << 16,
            0,
            0,
            macho::LC_ID_DYLIB,
            48,
            24,
            0,
            0,
            0,
        ];
        let validate = |words: &[u32], id: &[u8]| {
            let mut bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
            bytes.extend_from_slice(id);
            bytes.resize(104, 0);
            check(&bytes, Architecture::Aarch64, MacosVersion(11, 0, 0))
        };
        let id = b"@rpath/libssl.3.dylib";
        validate(&words, id)?;
        assert!(validate(&words, b"/opt/libssl.3.dylib").is_err());
        for (index, value) in [
            (1, macho::CPU_TYPE_X86_64),
            (2, macho::CPU_SUBTYPE_ARM64E),
            (3, macho::MH_EXECUTE),
            (10, macho::PLATFORM_IOS),
            (11, (11 << 16) + 1),
            (14, macho::LC_LOAD_DYLIB),
        ] {
            let mut bad = words;
            bad[index] = value;
            assert!(validate(&bad, id).is_err(), "word {index}");
        }
        words[8] = macho::LC_VERSION_MIN_MACOSX;
        words[10] = 11 << 16;
        validate(&words, id)
    }
}
