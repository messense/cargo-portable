//! Rust targets with prebuilt std that only need a static archive, not a linker.

use anyhow::{Context, Result, ensure};
use cross_sysroot::target::MacosVersion as Version;
use object::macho;

use crate::{env_vars, ios};

#[derive(Debug, PartialEq, Eq)]
pub struct Platform {
    pub triple: &'static str,
    pub floor: Version,
    pub name: &'static str,
    pub deployment_env: &'static str,
    clang_os: &'static str,
    id: u32,
}

const fn platform(triple: &'static str, id: u32, major: u16, minor: u8) -> Platform {
    let (name, clang_os, deployment_env) = match id {
        macho::PLATFORM_IOS | macho::PLATFORM_IOSSIMULATOR => {
            ("iOS", "ios", env_vars::IPHONEOS_DEPLOYMENT_TARGET)
        }
        macho::PLATFORM_MACCATALYST => {
            ("Mac Catalyst", "ios", env_vars::IPHONEOS_DEPLOYMENT_TARGET)
        }
        macho::PLATFORM_TVOS | macho::PLATFORM_TVOSSIMULATOR => {
            ("tvOS", "tvos", env_vars::TVOS_DEPLOYMENT_TARGET)
        }
        macho::PLATFORM_WATCHOS | macho::PLATFORM_WATCHOSSIMULATOR => {
            ("watchOS", "watchos", env_vars::WATCHOS_DEPLOYMENT_TARGET)
        }
        macho::PLATFORM_VISIONOS | macho::PLATFORM_VISIONOSSIMULATOR => {
            ("visionOS", "xros", env_vars::XROS_DEPLOYMENT_TARGET)
        }
        _ => unreachable!(),
    };
    Platform {
        triple,
        id,
        floor: Version(major, minor, 0),
        name,
        clang_os,
        deployment_env,
    }
}

pub static PLATFORMS: &[Platform] = &[
    platform(ios::DEVICE, macho::PLATFORM_IOS, 10, 0),
    platform(ios::SIM, macho::PLATFORM_IOSSIMULATOR, 14, 0),
    platform(ios::X86_SIM, macho::PLATFORM_IOSSIMULATOR, 10, 0),
    platform(
        "aarch64-apple-ios-macabi",
        macho::PLATFORM_MACCATALYST,
        14,
        0,
    ),
    platform(
        "x86_64-apple-ios-macabi",
        macho::PLATFORM_MACCATALYST,
        13,
        1,
    ),
    platform("aarch64-apple-tvos", macho::PLATFORM_TVOS, 10, 0),
    platform(
        "aarch64-apple-tvos-sim",
        macho::PLATFORM_TVOSSIMULATOR,
        14,
        0,
    ),
    platform("aarch64-apple-watchos", macho::PLATFORM_WATCHOS, 26, 0),
    platform(
        "aarch64-apple-watchos-sim",
        macho::PLATFORM_WATCHOSSIMULATOR,
        7,
        0,
    ),
    platform("aarch64-apple-visionos", macho::PLATFORM_VISIONOS, 1, 0),
    platform(
        "aarch64-apple-visionos-sim",
        macho::PLATFORM_VISIONOSSIMULATOR,
        1,
        0,
    ),
];

impl Platform {
    pub fn find(spec: &str) -> Option<&'static Self> {
        let triple = spec.split('.').next()?;
        PLATFORMS.iter().find(|p| p.triple == triple)
    }

    pub(super) fn from_macho(cpu: u32, id: u32) -> Result<&'static Self> {
        let arch = match cpu {
            macho::CPU_TYPE_X86_64 => "x86_64",
            macho::CPU_TYPE_ARM64 => "aarch64",
            _ => anyhow::bail!("unsupported Mach-O CPU {cpu:#x}"),
        };
        PLATFORMS
            .iter()
            .find(|p| p.id == id && p.arch() == arch)
            .with_context(|| format!("unsupported Mach-O architecture {arch} and platform {id}"))
    }

    pub fn arch(&self) -> &'static str {
        self.triple.split('-').next().unwrap()
    }

    pub fn clang_triple(&self) -> String {
        self.clang_triple_at(self.floor)
    }

    pub(crate) fn clang_triple_at(&self, version: Version) -> String {
        let arch = if self.arch() == "aarch64" {
            "arm64"
        } else {
            "x86_64"
        };
        let variant = match self.id {
            macho::PLATFORM_MACCATALYST => "-macabi",
            macho::PLATFORM_IOSSIMULATOR
            | macho::PLATFORM_TVOSSIMULATOR
            | macho::PLATFORM_WATCHOSSIMULATOR
            | macho::PLATFORM_VISIONOSSIMULATOR => "-simulator",
            _ => "",
        };
        format!("{arch}-apple-{}{version}{variant}", self.clang_os)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub platform: &'static Platform,
    pub version: Version,
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.platform.triple, self.version)
    }
}

impl Target {
    pub fn parse(spec: &str) -> Result<Self> {
        let platform = Platform::find(spec)
            .with_context(|| format!("unsupported Apple archive target `{spec}`"))?;
        let env = platform.deployment_env;
        let value = match spec.split_once('.') {
            Some((_, suffix)) => suffix.to_owned(),
            None => match std::env::var(env) {
                Ok(s) => s,
                Err(std::env::VarError::NotPresent) => platform.floor.to_string(),
                Err(e) => return Err(e).context(env),
            },
        };
        let version = value.parse::<Version>().map_err(|_| anyhow::anyhow!(
            "invalid {} deployment target `{value}`; use major.minor[.patch] in the suffix or {env}", platform.name
        ))?;
        ensure!(
            version >= platform.floor,
            "{} requires {} {} or later, requested {version}",
            platform.triple,
            platform.name,
            platform.floor
        );
        Ok(Self { platform, version })
    }
}
