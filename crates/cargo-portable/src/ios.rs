//! Rust archives need neither the Darwin linker wrappers nor a macOS sysroot.
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::Toolchain;
use cross_sysroot::target::MacosVersion as Version;
use object::macho;
use object::read::archive::ArchiveFile;
use object::read::macho::{LoadCommandVariant, MachHeader};

pub const DEVICE: &str = "aarch64-apple-ios";
pub const SIM: &str = "aarch64-apple-ios-sim";
pub const SDK_HINT: &str = "native dependencies using Apple headers or xcrun and final links (binaries or cdylibs) need Xcode's matching iPhoneOS or iPhoneSimulator SDK; cargo-portable only builds Rust staticlib archives for iOS";
const DEPLOYMENT: &str = "IPHONEOS_DEPLOYMENT_TARGET";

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
    triple: String,
    version: Version,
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
            None => match std::env::var(DEPLOYMENT) {
                Ok(s) => s,
                Err(std::env::VarError::NotPresent) => floor.to_string(),
                Err(e) => return Err(e).context(DEPLOYMENT),
            },
        };
        let version = value.parse::<Version>().map_err(|_| anyhow::anyhow!(
            "invalid iOS deployment target `{value}`; use major.minor[.patch] in the suffix or {DEPLOYMENT}"
        ))?;
        ensure!(
            version >= floor,
            "{triple} requires iOS {floor} or later, requested {version}"
        );
        Ok(Self {
            triple: triple.into(),
            version,
        })
    }

    pub fn build(
        &self,
        options: crate::cli::BuildOptions,
        args: &[OsString],
        format: Option<&str>,
        config: &crate::cargo_config::CargoConfig,
    ) -> Result<ExitCode> {
        let tc = Toolchain::probe_compiler(config.rustc()?)?.into_toolchain();
        tc.prepare_std(&self.triple)?;
        let manifest = crate::cli::cargo_flag_value(args, "--manifest-path").map(Path::new);
        let dir = options.target_dir.as_deref();
        let (root, _) = crate::commands::cargo::cargo_dirs(&tc, None, manifest, false, dir, args)?;
        let mut cmd = Command::new(crate::commands::cargo::cargo());
        cmd.args(["build", "--target", &self.triple])
            .env(DEPLOYMENT, self.version.to_string());
        // Cargo does not fingerprint changes to IPHONEOS_DEPLOYMENT_TARGET.
        let key = self.to_string();
        let build_dir = if options.isolated {
            let dir = root.join("isolated").join(key);
            cmd.arg("--target-dir").arg(&dir);
            dir
        } else {
            root.join(key)
        };
        crate::commands::cargo::capture_artifacts(&mut cmd, format, "iOS archive validation")?;
        crate::commands::cargo::build_dir_args(&mut cmd, &build_dir, args)?;
        let (status, artifacts) =
            crate::commands::cargo::run_with_artifacts(cmd, format.is_some())?;
        if !status.success() {
            eprintln!("cargo-portable: note: {SDK_HINT}");
            return Ok(cargo_portable::child_exit_code(status.code()));
        }
        ensure!(artifacts.images.is_empty(), "{SDK_HINT}");
        let mut found = false;
        for path in artifacts
            .files
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "a"))
        {
            Archive::parse(&std::fs::read(path)?)
                .and_then(|archive| archive.check(self, true))
                .with_context(|| format!("invalid {} archive {}", self.triple, path.display()))?;
            if options.audit {
                eprintln!("{:>12} {}: {self}: ok", "Audited", path.display());
            }
            found = true;
        }
        ensure!(
            found,
            "no iOS static library produced; set [lib] crate-type = [\"staticlib\"] in Cargo.toml"
        );
        Ok(ExitCode::SUCCESS)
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
            let object: Vec<_> = [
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
                0x0f0000,
                0,
                0,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
            assert_eq!(
                Archive::parse_object(&object)
                    .and_then(|a| a.check(&device, true))
                    .is_ok(),
                platform == macho::PLATFORM_IOS
            );
            assert_eq!(
                Archive::parse_object(&object)
                    .and_then(|a| a.check(&simulator, true))
                    .is_ok(),
                platform == macho::PLATFORM_IOSSIMULATOR
            );
        }
    }
}
