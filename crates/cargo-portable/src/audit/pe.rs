//! Read PE image headers and direct DLL dependencies without loading the image.

use std::ffi::CStr;
use std::fmt;
use std::mem::offset_of;

use anyhow::{Context, Result, bail, ensure};
use object::read::pe::{ImageNtHeaders, ImageOptionalHeader, PeFile, optional_header_magic};
use object::{LittleEndian as LE, pe};
use serde_json::{Value, json};

use cross_sysroot::{Libc, Target};

// ARM64EC images present as AMD64 to the loader. The 64-bit load config's
// CHPEMetadataPointer is a VA, unlike the RVA of the load config itself.
fn is_arm64ec<Pe: ImageNtHeaders>(file: &PeFile<'_, Pe>, bytes: &[u8]) -> Result<bool> {
    let Some(dir) = file
        .data_directories()
        .get(pe::IMAGE_DIRECTORY_ENTRY_LOAD_CONFIG)
    else {
        return Ok(false);
    };
    let sections = file.section_table();
    // Older linkers leave the directory size at 0x40 even for extended
    // load configs. Use the structure's own size within the mapped section.
    let config = sections
        .pe_data_at(bytes, dir.virtual_address.get(LE))
        .context("invalid PE load configuration RVA")?;
    let size = u32::from_le_bytes(
        config
            .first_chunk()
            .copied()
            .context("truncated PE load configuration")?,
    ) as usize;
    const OFFSET: usize = offset_of!(pe::ImageLoadConfigDirectory64, chpe_metadata_pointer);
    if size < OFFSET + 8 {
        return Ok(false);
    }
    let field = config
        .get(OFFSET..OFFSET + 8)
        .context("truncated PE load configuration")?;
    let va = u64::from_le_bytes(field.try_into()?);
    if va == 0 {
        return Ok(false);
    }
    let base = file.nt_headers().optional_header().image_base();
    let metadata = va
        .checked_sub(base)
        .and_then(|rva| u32::try_from(rva).ok())
        .and_then(|rva| sections.pe_data_at(bytes, rva))
        .context("invalid ARM64EC metadata pointer")?;
    ensure!(
        metadata.len() >= 12 && metadata[..4] != [0; 4],
        "invalid ARM64EC metadata header"
    );
    Ok(true)
}

#[derive(Debug)]
pub struct Audit {
    pub machine: u16,
    pub arch: &'static str,
    pub bits: u8,
    pub kind: &'static str,
    pub subsystem: String,
    pub subsystem_version: String,
    pub imports: Vec<String>,
    pub delay_imports: Vec<String>,
}

impl Audit {
    pub fn recognizes(bytes: &[u8]) -> bool {
        bytes.starts_with(b"MZ")
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        match optional_header_magic(bytes)? {
            pe::IMAGE_NT_OPTIONAL_HDR32_MAGIC => Self::image::<pe::ImageNtHeaders32>(bytes),
            pe::IMAGE_NT_OPTIONAL_HDR64_MAGIC => Self::image::<pe::ImageNtHeaders64>(bytes),
            magic => bail!("unknown PE optional header magic {magic:#x}"),
        }
    }

    fn image<Pe: ImageNtHeaders>(bytes: &[u8]) -> Result<Self> {
        let file = PeFile::<Pe>::parse(bytes)?;
        let coff = file.nt_headers().file_header();
        let flags = coff.characteristics.get(LE);
        ensure!(
            flags & pe::IMAGE_FILE_EXECUTABLE_IMAGE != 0,
            "not a PE executable image"
        );
        let machine = coff.machine.get(LE);
        let arch = match machine {
            pe::IMAGE_FILE_MACHINE_I386 => "x86",
            pe::IMAGE_FILE_MACHINE_AMD64
                if file.nt_headers().is_type_64() && is_arm64ec(&file, bytes)? =>
            {
                "arm64ec"
            }
            pe::IMAGE_FILE_MACHINE_AMD64 => "x86_64",
            pe::IMAGE_FILE_MACHINE_ARM64 => "aarch64",
            pe::IMAGE_FILE_MACHINE_ARM64EC => "arm64ec",
            pe::IMAGE_FILE_MACHINE_ARM64X => "arm64x",
            pe::IMAGE_FILE_MACHINE_ARM | pe::IMAGE_FILE_MACHINE_ARMNT => "arm",
            _ => "unknown",
        };
        let header = file.nt_headers().optional_header();
        let subsystem = match header.subsystem() {
            pe::IMAGE_SUBSYSTEM_WINDOWS_CUI => "console".into(),
            pe::IMAGE_SUBSYSTEM_WINDOWS_GUI => "Windows GUI".into(),
            pe::IMAGE_SUBSYSTEM_NATIVE => "native".into(),
            pe::IMAGE_SUBSYSTEM_EFI_APPLICATION => "EFI application".into(),
            other => format!("unknown ({other})"),
        };
        // DLL names can live in a different section than their descriptors.
        let sections = file.section_table();
        let name = |rva| -> Result<String> {
            let data = sections
                .pe_data_at(bytes, rva)
                .context("invalid PE DLL name RVA")?;
            let name = CStr::from_bytes_until_nul(data).context("unterminated PE DLL name")?;
            ensure!(!name.is_empty(), "empty PE DLL name");
            Ok(name.to_str()?.to_owned())
        };
        let mut imports = Vec::new();
        if let Some(table) = file.import_table()? {
            for desc in table.descriptors()? {
                imports.push(name(desc?.name.get(LE))?);
            }
        }
        let mut delay_imports = Vec::new();
        if let Some(table) = file
            .data_directories()
            .delay_load_import_table(bytes, &sections)?
        {
            for desc in table.descriptors()? {
                let desc = desc?;
                let mut rva = desc.dll_name_rva.get(LE);
                // Legacy delay descriptors store virtual addresses, not RVAs.
                if desc.attributes.get(LE) & 1 == 0 {
                    rva = rva
                        .checked_sub(header.image_base().try_into()?)
                        .context("invalid PE delay-load DLL address")?;
                }
                delay_imports.push(name(rva)?);
            }
        }
        Ok(Self {
            machine,
            arch,
            bits: if file.nt_headers().is_type_64() {
                64
            } else {
                32
            },
            kind: if flags & pe::IMAGE_FILE_DLL != 0 {
                "dll"
            } else {
                "exe"
            },
            subsystem,
            subsystem_version: format!(
                "{}.{}",
                header.major_subsystem_version(),
                header.minor_subsystem_version()
            ),
            imports,
            delay_imports,
        })
    }

    pub fn check(&self, target: &Target) -> Result<()> {
        ensure!(
            matches!(target.libc, Libc::Mingw | Libc::Msvc),
            "PE requires a Windows target, not `{target}`"
        );
        let (arch, bits) = match target.arch() {
            "i586" | "i686" => ("x86", 32),
            "thumbv7a" => ("arm", 32),
            arch @ ("x86_64" | "aarch64" | "arm64ec") => (arch, 64),
            _ => bail!("unsupported Windows architecture for `{target}`"),
        };
        ensure!(
            self.arch == arch && self.bits == bits,
            "the file is {} ({}-bit PE), but `{target}` is {arch} ({bits}-bit)",
            self.arch,
            self.bits
        );
        // Only the two MinGW targets distinguish these CRTs. A static CRT,
        // optional delay-loads or a mixture of runtimes cannot identify the ABI.
        if target.libc == Libc::Mingw {
            let (expected, other) = if target.is_gnullvm() {
                ("UCRT", "MSVCRT")
            } else {
                ("MSVCRT", "UCRT")
            };
            if let Some(dll) = self.imports.iter().find(|dll| runtime(dll) == Some(other))
                && !self.runtimes().any(|(_, family)| family == expected)
            {
                bail!("the file imports {dll} ({other}), but `{target}` expects {expected}");
            }
        }
        Ok(())
    }

    fn runtimes(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.imports
            .iter()
            .chain(&self.delay_imports)
            .filter_map(|dll| runtime(dll).map(|family| (dll.as_str(), family)))
    }

    pub fn json(&self) -> Value {
        let runtimes: Vec<_> = self
            .runtimes()
            .map(|(library, family)| json!({"library": library, "family": family}))
            .collect();
        json!({
            "format": "pe", "kind": self.kind, "machine": self.machine, "arch": self.arch,
            "bits": self.bits, "endian": "little", "subsystem": self.subsystem,
            "subsystem_version": self.subsystem_version, "imports": self.imports,
            "delay_imports": self.delay_imports, "runtimes": runtimes,
        })
    }
}

fn runtime(dll: &str) -> Option<&'static str> {
    let lower = dll.to_ascii_lowercase();
    let name = lower.strip_suffix(".dll")?;
    if matches!(name, "ucrtbase" | "ucrtbased") || name.starts_with("api-ms-win-crt-") {
        Some("UCRT")
    } else if matches!(name, "msvcrt" | "msvcrtd") {
        Some("MSVCRT")
    } else if ["vcruntime", "msvcp", "msvcr", "concrt", "vcomp"]
        .iter()
        .any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        })
    {
        Some("MSVC")
    } else if matches!(
        name,
        "libwinpthread-1"
            | "libstdc++-6"
            | "libgcc_s_seh-1"
            | "libgcc_s_dw2-1"
            | "libgcc_s_sjlj-1"
            | "libssp-0"
            | "libgomp-1"
            | "libatomic-1"
    ) {
        Some("MinGW")
    } else {
        None
    }
}

impl fmt::Display for Audit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "  architecture: {} ({}-bit PE {}, machine {:#06x})",
            self.arch, self.bits, self.kind, self.machine
        )?;
        writeln!(
            f,
            "  subsystem:    {} (declared version {})",
            self.subsystem, self.subsystem_version
        )?;
        for (label, dlls) in [
            ("imports:", &self.imports),
            ("delay-load:", &self.delay_imports),
        ] {
            let list = if dlls.is_empty() {
                "none".into()
            } else {
                dlls.join(", ")
            };
            writeln!(f, "  {label:14}{list}")?;
        }
        for (dll, family) in self.runtimes() {
            writeln!(f, "  runtime:      {family} ({dll})")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm64ec_uses_load_config_size_not_legacy_directory_size() {
        use object::pod::from_bytes_mut;
        let mut bytes = [0u8; 0x400];
        let (dos, rest) = from_bytes_mut::<pe::ImageDosHeader>(&mut bytes).unwrap();
        dos.e_magic.set(LE, pe::IMAGE_DOS_SIGNATURE);
        dos.e_lfanew.set(LE, size_of::<pe::ImageDosHeader>() as u32);
        let (nt, rest) = from_bytes_mut::<pe::ImageNtHeaders64>(rest).unwrap();
        nt.signature.set(LE, pe::IMAGE_NT_SIGNATURE);
        nt.file_header.machine.set(LE, pe::IMAGE_FILE_MACHINE_AMD64);
        nt.file_header
            .characteristics
            .set(LE, pe::IMAGE_FILE_EXECUTABLE_IMAGE);
        nt.file_header.number_of_sections.set(LE, 1);
        nt.file_header.size_of_optional_header.set(LE, 240);
        nt.optional_header
            .magic
            .set(LE, pe::IMAGE_NT_OPTIONAL_HDR64_MAGIC);
        nt.optional_header.number_of_rva_and_sizes.set(LE, 16);
        nt.optional_header.image_base.set(LE, 0x140000000);
        let (dirs, rest) = from_bytes_mut::<[pe::ImageDataDirectory; 16]>(rest).unwrap();
        let dir = &mut dirs[pe::IMAGE_DIRECTORY_ENTRY_LOAD_CONFIG];
        dir.virtual_address.set(LE, 0x1000);
        dir.size.set(LE, 0x40);
        let (section, _) = from_bytes_mut::<pe::ImageSectionHeader>(rest).unwrap();
        section.virtual_address.set(LE, 0x1000);
        section.virtual_size.set(LE, 0x200);
        section.pointer_to_raw_data.set(LE, 0x200);
        section.size_of_raw_data.set(LE, 0x200);
        bytes[0x2c8..0x2d0].copy_from_slice(&0x140001180u64.to_le_bytes());
        bytes[0x380] = 1;
        for (size, arch) in [(0x140u32, "arm64ec"), (0x40, "x86_64")] {
            bytes[0x200..0x204].copy_from_slice(&size.to_le_bytes());
            assert_eq!(Audit::parse(&bytes).unwrap().arch, arch);
        }
    }

    #[test]
    fn mingw_rejects_only_unambiguous_crt_mismatches() {
        let gnu = Target::parse("i686-pc-windows-gnu").unwrap();
        let llvm = Target::parse("i686-pc-windows-gnullvm").unwrap();
        let msvc = Target::parse("i686-pc-windows-msvc").unwrap();
        let mut image = Audit {
            machine: pe::IMAGE_FILE_MACHINE_I386,
            arch: "x86",
            bits: 32,
            kind: "exe",
            subsystem: "console".into(),
            subsystem_version: "6.0".into(),
            imports: vec!["VCRUNTIME140.dll".into(), "libwinpthread-1.dll".into()],
            delay_imports: vec![],
        };
        for target in [&gnu, &llvm, &msvc] {
            image.check(target).unwrap();
        }
        image.imports.push("MSVCRT.dll".into());
        image.check(&gnu).unwrap();
        image.check(&msvc).unwrap();
        assert!(image.check(&llvm).unwrap_err().to_string().contains("UCRT"));
        for dll in ["ucrtbase.dll", "API-MS-WIN-CRT-stdio-l1-1-0.dll"] {
            image.imports = vec![dll.into()];
            image.check(&llvm).unwrap();
            image.check(&msvc).unwrap();
            assert!(
                image
                    .check(&gnu)
                    .unwrap_err()
                    .to_string()
                    .contains("MSVCRT")
            );
            image.imports.push("msvcrt.dll".into());
            image.check(&gnu).unwrap();
            image.check(&llvm).unwrap();
        }
        image.imports.clear();
        image.delay_imports.push("ucrtbase.dll".into());
        image.check(&gnu).unwrap();
    }
}
