//! Deployment auditing for Rust static libraries targeting Apple platforms.

mod targets;
pub use targets::{PLATFORMS, Platform, Target};

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::target::MacosVersion as Version;
use object::macho;
use object::read::archive::ArchiveFile;
use object::read::macho::{LoadCommandVariant, MachHeader};

pub struct Archive {
    pub platform: &'static Platform,
    pub minimum: Version,
}

impl Archive {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut archive: Option<Self> = None;
        for member in ArchiveFile::parse(bytes)?.members() {
            let member = member?;
            let object = Self::parse_object(member.data(bytes)?)
                .with_context(|| String::from_utf8_lossy(member.name()).into_owned())?;
            if let Some(current) = &mut archive {
                ensure!(
                    current.platform == object.platform,
                    "mixed Apple objects: {} and {}",
                    current.platform.triple,
                    object.platform.triple
                );
                // Prebuilt std objects can have an older minimum than the crate itself.
                current.minimum = current.minimum.max(object.minimum);
            } else {
                archive = Some(object);
            }
        }
        archive.context("empty Apple archive")
    }

    pub fn check(&self, target: &Target, exact: bool) -> Result<()> {
        self.check_version(target.platform.triple, target.version, exact)
    }

    pub(super) fn check_version(&self, triple: &str, version: Version, exact: bool) -> Result<()> {
        ensure!(
            self.platform.triple == triple,
            "archive is for {}, expected {triple}",
            self.platform.triple
        );
        ensure!(
            self.minimum == version || (!exact && self.minimum < version),
            "archive requires {} {}, expected {version}{}",
            self.platform.name,
            self.minimum,
            if exact { "" } else { " or earlier" }
        );
        Ok(())
    }

    fn parse_object(bytes: &[u8]) -> Result<Self> {
        let header = macho::MachHeader64::<object::LittleEndian>::parse(bytes, 0)?;
        let endian = header.endian()?;
        let cpu = header.cputype(endian);
        ensure!(
            header.filetype(endian) == macho::MH_OBJECT,
            "expected Mach-O object"
        );
        let mut commands = header.load_commands(endian, bytes, 0)?;
        let mut deployment = None;
        while let Some(cmd) = commands.next()? {
            let (id, v) = match cmd.variant()? {
                LoadCommandVariant::BuildVersion(b) => {
                    (b.platform.get(endian), b.minos.get(endian))
                }
                // Legacy objects (including prebuilt std) predate ARM64 simulators.
                LoadCommandVariant::VersionMin(v) => {
                    let id = match cmd.cmd() {
                        macho::LC_VERSION_MIN_IPHONEOS if cpu == macho::CPU_TYPE_X86_64 => {
                            macho::PLATFORM_IOSSIMULATOR
                        }
                        macho::LC_VERSION_MIN_IPHONEOS => macho::PLATFORM_IOS,
                        macho::LC_VERSION_MIN_TVOS => macho::PLATFORM_TVOS,
                        macho::LC_VERSION_MIN_WATCHOS => macho::PLATFORM_WATCHOS,
                        _ => bail!("unsupported Apple deployment command {:#x}", cmd.cmd()),
                    };
                    (id, v.version.get(endian))
                }
                _ => continue,
            };
            ensure!(deployment.is_none(), "multiple Apple deployment commands");
            deployment = Some(Self {
                platform: Platform::from_macho(cpu, id)?,
                minimum: Version((v >> 16) as u16, (v >> 8) as u8, v as u8),
            });
        }
        deployment.context("missing Apple deployment command")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_watchos_requires_a_single_device_deployment() {
        let mut words = vec![
            macho::MH_MAGIC_64,
            macho::CPU_TYPE_ARM64,
            0,
            macho::MH_OBJECT,
            1,
            16,
            0,
            0,
            macho::LC_VERSION_MIN_WATCHOS,
            16,
            26 << 16,
            0,
        ];
        let parse = |words: &[u32]| {
            Archive::parse_object(
                &words
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect::<Vec<_>>(),
            )
        };
        let object = parse(&words).unwrap();
        assert_eq!(object.platform.triple, "aarch64-apple-watchos");
        assert_eq!(object.minimum, Version(26, 0, 0));
        words[4] = 2;
        words[5] += 16;
        words.extend([macho::LC_VERSION_MIN_IPHONEOS, 16, 15 << 16, 0]);
        assert!(parse(&words).is_err());
    }

    #[test]
    fn build_version_requires_a_supported_cpu_and_platform_pair() {
        use macho::{CPU_TYPE_ARM64 as ARM, CPU_TYPE_X86_64 as INTEL};
        for (cpu, platform, expected) in [
            (ARM, macho::PLATFORM_IOS, Some("aarch64-apple-ios")),
            (
                ARM,
                macho::PLATFORM_IOSSIMULATOR,
                Some("aarch64-apple-ios-sim"),
            ),
            (ARM, macho::PLATFORM_MACOS, None),
            (
                INTEL,
                macho::PLATFORM_IOSSIMULATOR,
                Some("x86_64-apple-ios"),
            ),
            (INTEL, macho::PLATFORM_IOS, None),
            (INTEL, macho::PLATFORM_MACOS, None),
            (
                INTEL,
                macho::PLATFORM_MACCATALYST,
                Some("x86_64-apple-ios-macabi"),
            ),
            (INTEL, macho::PLATFORM_TVOS, None),
            (INTEL, macho::PLATFORM_WATCHOSSIMULATOR, None),
            (INTEL, macho::PLATFORM_VISIONOSSIMULATOR, None),
        ] {
            let mut obj = Vec::new();
            for word in [
                macho::MH_MAGIC_64,
                cpu,
                0,
                macho::MH_OBJECT,
                1,
                24,
                0,
                0,
                macho::LC_BUILD_VERSION,
                24,
                platform,
                15 << 16,
                0,
                0,
            ] {
                obj.extend_from_slice(&word.to_le_bytes());
            }
            assert_eq!(
                Archive::parse_object(&obj).ok().map(|a| a.platform.triple),
                expected
            );
        }
    }
}
