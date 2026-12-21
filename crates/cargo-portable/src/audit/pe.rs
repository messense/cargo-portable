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
    let config = dir.data(bytes, &sections)?;
    const OFFSET: usize = offset_of!(pe::ImageLoadConfigDirectory64, chpe_metadata_pointer);
    let Some(field) = config.get(OFFSET..OFFSET + 8) else {
        return Ok(false);
    };
    let size = u32::from_le_bytes(config[..4].try_into()?) as usize;
    let va = u64::from_le_bytes(field.try_into()?);
    if size < OFFSET + 8 || va == 0 {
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
