//! iOS staticlib deployment target and archive auditing.

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::target::MacosVersion as Version;
use object::macho;
use object::read::archive::ArchiveFile;
use object::read::macho::{LoadCommandVariant, MachHeader};

pub const DEVICE: &str = "aarch64-apple-ios";
pub const SIM: &str = "aarch64-apple-ios-sim";
pub const X86_SIM: &str = "x86_64-apple-ios";
pub const TRIPLES: [&str; 3] = [DEVICE, SIM, X86_SIM];
pub const SDK_HINT: &str = "native dependencies using Apple headers or xcrun and final links (binaries or cdylibs) need Xcode's matching iPhoneOS or iPhoneSimulator SDK; cargo-portable only builds Rust staticlib archives for iOS";
pub const DEPLOYMENT_ENV: &str = crate::env_vars::IPHONEOS_DEPLOYMENT_TARGET;

pub fn matches_spec(spec: &str) -> bool {
    TRIPLES.contains(&spec.split('.').next().unwrap())
}

pub fn floor(triple: &str) -> Version {
    match triple {
        DEVICE | X86_SIM => Version(10, 0, 0),
        SIM => Version(14, 0, 0),
        _ => unreachable!("checked by matches_spec"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub triple: String,
    pub version: Version,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.triple, self.version)
    }
}

impl Target {
    pub fn parse(spec: &str) -> Result<Self> {
        let mut parts = spec.splitn(2, '.');
        let triple = parts.next().unwrap();
        let floor = floor(triple);
        let value = match parts.next() {
            Some(s) => s.to_owned(),
            None => match std::env::var(DEPLOYMENT_ENV) {
                Ok(s) => s,
                Err(std::env::VarError::NotPresent) => floor.to_string(),
                Err(e) => return Err(e).context(DEPLOYMENT_ENV),
            },
        };
        let version = value.parse::<Version>().map_err(|_| {
            anyhow::anyhow!(
                "invalid iOS deployment target `{value}`; use major.minor[.patch] in the suffix or {DEPLOYMENT_ENV}"
            )
        })?;
        ensure!(
            version >= floor,
            "{triple} requires iOS {floor} or later, requested {version}"
        );
        Ok(Self {
            triple: triple.into(),
            version,
        })
    }
}

pub struct Archive {
    pub triple: &'static str,
    pub min_ios: Version,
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
                    current.triple == object.triple,
                    "mixed iOS objects: {} and {}",
                    current.triple,
                    object.triple
                );
                // Prebuilt std objects can have an older minimum than the crate itself.
                current.min_ios = current.min_ios.max(object.min_ios);
            } else {
                archive = Some(object);
            }
        }
        archive.context("empty iOS archive")
    }

    pub fn check(&self, target: &Target, exact: bool) -> Result<()> {
        ensure!(
            self.triple == target.triple,
            "archive is for {}, expected {}",
            self.triple,
            target.triple
        );
        ensure!(
            self.min_ios == target.version || (!exact && self.min_ios < target.version),
            "archive requires iOS {}, expected {}{}",
            self.min_ios,
            target.version,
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
        while let Some(cmd) = commands.next()? {
            let (triple, v) = match cmd.variant()? {
                LoadCommandVariant::BuildVersion(b) => {
                    let triple = match (cpu, b.platform.get(endian)) {
                        (macho::CPU_TYPE_ARM64, macho::PLATFORM_IOS) => DEVICE,
                        (macho::CPU_TYPE_ARM64, macho::PLATFORM_IOSSIMULATOR) => SIM,
                        (macho::CPU_TYPE_X86_64, macho::PLATFORM_IOSSIMULATOR) => X86_SIM,
                        (_, platform) => {
                            bail!("unsupported iOS Mach-O CPU {cpu:#x} and platform {platform}")
                        }
                    };
                    (triple, b.minos.get(endian))
                }
                // Older objects (including prebuilt std) have no platform ID.
                // The simulator was Intel-only when this command was used.
                LoadCommandVariant::VersionMin(v)
                    if v.cmd.get(endian) == macho::LC_VERSION_MIN_IPHONEOS =>
                {
                    let triple = match cpu {
                        macho::CPU_TYPE_ARM64 => DEVICE,
                        macho::CPU_TYPE_X86_64 => X86_SIM,
                        _ => bail!("unsupported iOS Mach-O CPU {cpu:#x}"),
                    };
                    (triple, v.version.get(endian))
                }
                _ => continue,
            };
            return Ok(Self {
                triple,
                min_ios: Version((v >> 16) as u16, (v >> 8) as u8, v as u8),
            });
        }
        bail!("missing iOS deployment command")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_version_requires_a_supported_cpu_and_platform_pair() {
        use macho::{CPU_TYPE_ARM64 as ARM, CPU_TYPE_X86_64 as INTEL};
        for (cpu, platform, expected) in [
            (ARM, macho::PLATFORM_IOS, Some(DEVICE)),
            (ARM, macho::PLATFORM_IOSSIMULATOR, Some(SIM)),
            (ARM, macho::PLATFORM_MACOS, None),
            (INTEL, macho::PLATFORM_IOSSIMULATOR, Some(X86_SIM)),
            (INTEL, macho::PLATFORM_IOS, None),
            (INTEL, macho::PLATFORM_MACOS, None),
            (INTEL, macho::PLATFORM_MACCATALYST, None),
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
                (15 << 16),
                0,
                0,
            ] {
                obj.extend_from_slice(&word.to_le_bytes());
            }
            assert_eq!(Archive::parse_object(&obj).ok().map(|a| a.triple), expected);
        }
    }
}
