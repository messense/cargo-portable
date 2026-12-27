//! CLI routing only. Native targets, including universal2 expansion and
//! deployment conflicts, remain the responsibility of `expand_targets`.

use anyhow::Result;
use cargo_portable::{DriverArgs, Target, UNIVERSAL2, apple, ios};

use super::FORTANIX_SGX;
use crate::commands::wasm;

#[derive(Clone, Copy)]
pub(crate) enum TargetKind<'a> {
    Native,
    Apple(&'a str, &'static apple::Platform),
    Wasm(&'a str),
    Sgx,
}

impl<'a> TargetKind<'a> {
    /// All target specifications shown in `cargo portable targets`.
    pub(crate) fn supported_specs() -> impl Iterator<Item = &'static str> {
        Target::supported_triples()
            .chain([UNIVERSAL2])
            .chain(apple::PLATFORMS.iter().map(|p| p.triple))
            .chain(wasm::TARGETS)
            .chain([FORTANIX_SGX])
    }

    // Listing targets must not consult deployment environment variables.
    pub(crate) fn of(spec: &'a str) -> Self {
        if let Some(platform) = apple::Platform::find(spec) {
            Self::Apple(spec, platform)
        } else if wasm::TARGETS.contains(&spec) {
            Self::Wasm(spec)
        } else if spec == FORTANIX_SGX {
            Self::Sgx
        } else {
            Self::Native
        }
    }

    /// Targets for which Cargo installs Rust components without native wrappers.
    pub(crate) fn rust_only(self) -> Result<Option<&'a str>> {
        Ok(match self {
            Self::Native => None,
            Self::Apple(spec, _) => Some(apple::Target::parse(spec)?.platform.triple),
            Self::Wasm(triple) => Some(triple),
            Self::Sgx => Some(FORTANIX_SGX),
        })
    }

    pub(crate) fn standalone_only(self) -> bool {
        match self {
            Self::Apple(_, platform) => ios::matches_spec(platform.triple),
            Self::Wasm(triple) => triple == DriverArgs::WASM,
            _ => false,
        }
    }

    pub(crate) fn list_label(self) -> Option<&'static str> {
        match self {
            Self::Apple(..) if self.standalone_only() => {
                Some("Rust staticlib, standalone cc and c++")
            }
            Self::Apple(..) => Some("Rust staticlib only"),
            Self::Wasm(_) if self.standalone_only() => Some("Rust, standalone cc and c++"),
            Self::Sgx => Some("build only, enclave ELF"),
            _ => None,
        }
    }

    pub(crate) fn doctor_label(self) -> &'static str {
        match self {
            Self::Sgx => "Rust only",
            _ => self.list_label().unwrap_or("Rust only"),
        }
    }
}
