//! iOS staticlib deployment target and archive auditing.

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::target::MacosVersion as Version;
use object::macho;
use object::read::archive::ArchiveFile;
use object::read::macho::{LoadCommandVariant, MachHeader};

pub const DEVICE: &str = "aarch64-apple-ios";
pub const SIM: &str = "aarch64-apple-ios-sim";
pub const SDK_HINT: &str = "native dependencies using Apple headers or xcrun and final links (binaries or cdylibs) need Xcode's matching iPhoneOS or iPhoneSimulator SDK; cargo-portable only builds Rust staticlib archives for iOS";
pub const DEPLOYMENT_ENV: &str = crate::env_vars::IPHONEOS_DEPLOYMENT_TARGET;

pub fn matches_spec(spec: &str) -> bool {
    matches!(spec.split('.').next(), Some(DEVICE | SIM))
}

pub fn floor(triple: &str) -> Version {
    match triple {
        DEVICE => Version(10, 0, 0),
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
                    "mixed iOS device and simulator objects"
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
        ensure!(
            header.cputype(endian) == macho::CPU_TYPE_ARM64
                && header.filetype(endian) == macho::MH_OBJECT,
            "expected ARM64 Mach-O object"
        );
        let mut commands = header.load_commands(endian, bytes, 0)?;
        while let Some(cmd) = commands.next()? {
            let (platform, v) = match cmd.variant()? {
                LoadCommandVariant::BuildVersion(b) => {
                    (b.platform.get(endian), b.minos.get(endian))
                }
                // ARM64 predates the simulator on older iOS deployment targets.
                LoadCommandVariant::VersionMin(v)
                    if v.cmd.get(endian) == macho::LC_VERSION_MIN_IPHONEOS =>
                {
                    (macho::PLATFORM_IOS, v.version.get(endian))
                }
                _ => continue,
            };
            let triple = match platform {
                macho::PLATFORM_IOS => DEVICE,
                macho::PLATFORM_IOSSIMULATOR => SIM,
                _ => bail!("expected iOS device or simulator, found Mach-O platform {platform}"),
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
    fn arm64_alone_does_not_identify_the_platform() {
        let device = Target::parse("aarch64-apple-ios.15.0").unwrap();
        let simulator = Target::parse("aarch64-apple-ios-sim.15.0").unwrap();
        for platform in [
            macho::PLATFORM_IOS,
            macho::PLATFORM_IOSSIMULATOR,
            macho::PLATFORM_MACOS,
        ] {
            let mut obj = Vec::new();
            for word in [
                macho::MH_MAGIC_64,
                macho::CPU_TYPE_ARM64,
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
            let parsed = Archive::parse_object(&obj);
            match platform {
                macho::PLATFORM_IOS => {
                    let archive = parsed.unwrap();
                    assert!(archive.check(&device, true).is_ok());
                    assert!(archive.check(&simulator, false).is_err());
                }
                macho::PLATFORM_IOSSIMULATOR => {
                    let archive = parsed.unwrap();
                    assert!(archive.check(&simulator, true).is_ok());
                    assert!(archive.check(&device, false).is_err());
                }
                _ => assert!(parsed.is_err()),
            }
        }
    }
}
