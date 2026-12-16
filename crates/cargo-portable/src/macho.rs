//! Inspect Mach-O headers and load commands without resolving dependencies.

use std::fmt;

use anyhow::{Context, Result, bail};
use cross_sysroot::target::MacosVersion;
use object::read::macho::{FatArch, LoadCommandVariant, MachHeader, MachOFatFile};
use object::{Endianness, FileKind, macho};
use serde_json::{Value, json};

use crate::{Libc, Target, UNIVERSAL2};

#[derive(Debug)]
pub struct Audit {
    pub slices: Vec<Slice>,
}

#[derive(Debug)]
pub struct Slice {
    pub arch: &'static str,
    pub min_macos: Option<MacosVersion>,
    pub dylibs: Vec<String>,
    pub rpaths: Vec<String>,
}

impl Audit {
    pub fn recognizes(bytes: &[u8]) -> bool {
        matches!(
            FileKind::parse(bytes),
            Ok(FileKind::MachO32 | FileKind::MachO64 | FileKind::MachOFat32 | FileKind::MachOFat64)
        )
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let slices = match FileKind::parse(bytes)? {
            FileKind::MachOFat32 => fat::<macho::FatArch32>(bytes)?,
            FileKind::MachOFat64 => fat::<macho::FatArch64>(bytes)?,
            _ => vec![thin(bytes, None)?],
        };
        Ok(Self { slices })
    }

    pub fn errors(&self, target: Option<&Target>, deny_absolute_rpath: bool) -> Vec<String> {
        let mut errors = Vec::new();
        if deny_absolute_rpath {
            for slice in &self.slices {
                for path in &slice.rpaths {
                    if path.starts_with('/') {
                        errors.push(format!("{}: absolute rpath `{path}`", slice.arch));
                    }
                }
            }
        }
        let Some(target) = target else { return errors };
        if target.libc != Libc::Darwin {
            errors.push(format!(
                "Mach-O requires an *-apple-darwin target, not `{target}`"
            ));
            return errors;
        }
        let wanted: &[&str] = if target.triple == UNIVERSAL2 {
            &["aarch64", "x86_64"]
        } else {
            &[target.arch()]
        };
        for &arch in wanted {
            let mut matching = self.slices.iter().filter(|s| s.arch == arch).peekable();
            if matching.peek().is_none() {
                errors.push(format!("missing {arch} slice for `{target}`"));
            }
            if let Some(pin) = target.macos_version {
                for slice in matching {
                    match slice.min_macos {
                        Some(min) if min > pin => {
                            errors.push(format!("{arch} requires macOS {min}, newer than {pin}"))
                        }
                        None => errors.push(format!(
                            "{arch}: no macOS deployment version for `{target}`"
                        )),
                        _ => {}
                    }
                }
            }
        }
        errors
    }

    pub fn json(&self) -> Value {
        let slices: Vec<_> = self
            .slices
            .iter()
            .map(|s| {
                json!({
                    "arch": s.arch, "min_macos": s.min_macos.map(|v| v.to_string()),
                    "dylibs": s.dylibs, "rpaths": s.rpaths,
                })
            })
            .collect();
        json!({"format": "macho", "slices": slices})
    }
}

impl fmt::Display for Audit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for s in &self.slices {
            writeln!(f, "  architecture: {} (Mach-O)", s.arch)?;
            match s.min_macos {
                Some(v) => writeln!(f, "  min macOS:    {v}")?,
                None => writeln!(f, "  min macOS:    unknown")?,
            }
            for (label, paths) in [("dylibs", &s.dylibs), ("rpaths", &s.rpaths)] {
                let list = if paths.is_empty() {
                    "none".into()
                } else {
                    paths.join(", ")
                };
                writeln!(f, "  {label}:       {list}")?;
            }
        }
        Ok(())
    }
}

fn fat<F: FatArch>(bytes: &[u8]) -> Result<Vec<Slice>> {
    let file = MachOFatFile::<F>::parse(bytes)?;
    if file.arches().is_empty() {
        bail!("Mach-O fat header has no slices");
    }
    file.arches()
        .iter()
        .enumerate()
        .map(|(i, arch)| {
            thin(arch.data(bytes)?, Some(arch.cputype()))
                .with_context(|| format!("invalid Mach-O slice {i}"))
        })
        .collect()
}

fn thin(bytes: &[u8], cpu: Option<u32>) -> Result<Slice> {
    match FileKind::parse(bytes)? {
        FileKind::MachO32 => read_slice::<macho::MachHeader32<Endianness>>(bytes, cpu),
        FileKind::MachO64 => read_slice::<macho::MachHeader64<Endianness>>(bytes, cpu),
        _ => bail!("expected a thin Mach-O file"),
    }
}

fn read_slice<H: MachHeader>(bytes: &[u8], cpu: Option<u32>) -> Result<Slice> {
    let header = H::parse(bytes, 0)?;
    let endian = header.endian()?;
    let actual = header.cputype(endian);
    if cpu.is_some_and(|expected| expected != actual) {
        bail!("Mach-O architecture differs from fat header");
    }
    let arch = match actual {
        macho::CPU_TYPE_ARM64 => "aarch64",
        macho::CPU_TYPE_X86_64 => "x86_64",
        macho::CPU_TYPE_X86 => "x86",
        macho::CPU_TYPE_ARM => "arm",
        macho::CPU_TYPE_POWERPC => "powerpc",
        macho::CPU_TYPE_POWERPC64 => "powerpc64",
        _ => bail!("unsupported Mach-O CPU type {actual:#x}"),
    };
    let mut commands = header.load_commands(endian, bytes, 0)?;
    let mut min_macos = None;
    let mut dylibs = Vec::new();
    let mut rpaths = Vec::new();
    while let Some(cmd) = commands.next()? {
        let path = |s| -> Result<String> {
            Ok(String::from_utf8_lossy(cmd.string(endian, s)?).into_owned())
        };
        let version = match cmd.variant()? {
            LoadCommandVariant::BuildVersion(b)
                if b.platform.get(endian) == macho::PLATFORM_MACOS =>
            {
                b.minos.get(endian)
            }
            LoadCommandVariant::VersionMin(v)
                if v.cmd.get(endian) == macho::LC_VERSION_MIN_MACOSX =>
            {
                v.version.get(endian)
            }
            LoadCommandVariant::Dylib(d) => {
                dylibs.push(path(d.dylib.name)?);
                continue;
            }
            LoadCommandVariant::Rpath(r) => {
                rpaths.push(path(r.path)?);
                continue;
            }
            _ => continue,
        };
        min_macos = min_macos.max(Some(MacosVersion(
            (version >> 16) as u16,
            (version >> 8) as u8,
            version as u8,
        )));
    }
    Ok(Slice {
        arch,
        min_macos,
        dylibs,
        rpaths,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal Mach-O executables so the audit tests also run without rustup targets.
    fn executable(cpu: u32, subtype: u32, commands: &[u32], count: u32) -> Vec<u8> {
        [
            macho::MH_MAGIC_64,
            cpu,
            subtype,
            macho::MH_EXECUTE,
            count,
            commands.len() as u32 * 4,
            0,
            0,
        ]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    #[test]
    fn checks_each_requested_slice_and_preserves_paths() {
        let x86 = executable(
            macho::CPU_TYPE_X86_64,
            3,
            &[macho::LC_VERSION_MIN_MACOSX, 16, 0x0a0f00, 0x0f0000],
            1,
        );
        let arm = executable(
            macho::CPU_TYPE_ARM64,
            0,
            &[
                macho::LC_BUILD_VERSION,
                24,
                macho::PLATFORM_MACOS,
                0x0d0001,
                0x0f0000,
                0,
                macho::LC_RPATH,
                16,
                12,
                u32::from_le_bytes(*b"/a\0\0"),
                macho::LC_LOAD_WEAK_DYLIB,
                32,
                24,
                0,
                0,
                0,
                u32::from_le_bytes(*b"/lib"),
                0,
            ],
            3,
        );
        let mut fat = fat_macho::FatWriter::new();
        fat.add(x86).unwrap();
        fat.add(arm).unwrap();
        let mut bytes = Vec::new();
        fat.write_to(&mut bytes).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        let target = Target::parse("universal2-apple-darwin.13.0").unwrap();
        assert_eq!(
            audit.errors(Some(&target), false),
            ["aarch64 requires macOS 13.0.1, newer than 13.0"]
        );
        assert_eq!(audit.errors(None, true), ["aarch64: absolute rpath `/a`"]);
        let intel = Target::parse("x86_64-apple-darwin.10.15").unwrap();
        assert!(audit.errors(Some(&intel), false).is_empty());
        assert_eq!(
            audit.json(),
            json!({"format":"macho", "slices":[
                {"arch":"x86_64", "min_macos":"10.15", "dylibs":[], "rpaths":[]},
                {"arch":"aarch64", "min_macos":"13.0.1", "dylibs":["/lib"], "rpaths":["/a"]}
            ]})
        );
        assert!(Audit::parse(&bytes[..32]).is_err());
    }

    #[test]
    fn ios_version_is_not_a_macos_minimum() {
        let bytes = executable(
            macho::CPU_TYPE_ARM64,
            0,
            &[
                macho::LC_BUILD_VERSION,
                24,
                macho::PLATFORM_IOS,
                0x0b0000,
                0x100000,
                0,
            ],
            1,
        );
        let audit = Audit::parse(&bytes).unwrap();
        let target = Target::parse("aarch64-apple-darwin.13.0").unwrap();
        assert!(audit.slices[0].min_macos.is_none());
        assert!(!audit.errors(Some(&target), false).is_empty());
    }
}
