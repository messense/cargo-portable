//! iOS-only library API. The shared Apple archive reader also handles other platforms.

use super::apple;
use anyhow::{Result, ensure};
use cross_sysroot::target::MacosVersion as Version;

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
    apple::Platform::find(triple)
        .expect("checked by matches_spec")
        .floor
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
        ensure!(matches_spec(spec), "unsupported iOS target `{spec}`");
        let target = apple::Target::parse(spec)?;
        Ok(Self {
            triple: target.platform.triple.into(),
            version: target.version,
        })
    }
}

pub struct Archive {
    pub triple: &'static str,
    pub min_ios: Version,
}

impl Archive {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let archive = apple::Archive::parse(bytes)?;
        let triple = archive.platform.triple;
        ensure!(
            matches_spec(triple),
            "expected an iOS archive, found {triple}"
        );
        Ok(Self {
            triple,
            min_ios: archive.minimum,
        })
    }

    pub fn check(&self, target: &Target, exact: bool) -> Result<()> {
        ensure!(matches_spec(self.triple), "unsupported iOS archive");
        let archive = apple::Archive {
            platform: apple::Platform::find(self.triple).unwrap(),
            minimum: self.min_ios,
        };
        archive.check_version(&target.triple, target.version, exact)
    }
}
