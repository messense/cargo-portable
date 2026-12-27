//! Centralized environment variable names used across `cargo-portable`.

pub use cross_sysroot::env_vars::*;

pub const CARGO_PORTABLE_ACCEPT_MSVC_LICENSE: &str = "CARGO_PORTABLE_ACCEPT_MSVC_LICENSE";
pub const CARGO_PORTABLE_BINDGEN: &str = "CARGO_PORTABLE_BINDGEN";
pub const CARGO_PORTABLE_GXX: &str = "CARGO_PORTABLE_GXX";
pub const CARGO_PORTABLE_VERBOSE: &str = "CARGO_PORTABLE_VERBOSE";
pub const CARGO_PORTABLE_LINK_EVIDENCE: &str = "CARGO_PORTABLE_LINK_EVIDENCE";

pub const CARGO: &str = "CARGO";
pub const CARGO_HOME: &str = "CARGO_HOME";
pub const CARGO_TARGET_DIR: &str = "CARGO_TARGET_DIR";
pub const CARGO_BUILD_RUSTC: &str = "CARGO_BUILD_RUSTC";
pub const CARGO_CFG_TARGET_FEATURE: &str = "CARGO_CFG_TARGET_FEATURE";
pub const CPATH: &str = "CPATH";
pub const C_INCLUDE_PATH: &str = "C_INCLUDE_PATH";
pub const CPLUS_INCLUDE_PATH: &str = "CPLUS_INCLUDE_PATH";
pub const LIBCLANG_PATH: &str = "LIBCLANG_PATH";
pub const TVOS_DEPLOYMENT_TARGET: &str = "TVOS_DEPLOYMENT_TARGET";
pub const WATCHOS_DEPLOYMENT_TARGET: &str = "WATCHOS_DEPLOYMENT_TARGET";
pub const XROS_DEPLOYMENT_TARGET: &str = "XROS_DEPLOYMENT_TARGET";

/// Cargo's per-target prefix for linker, runner and compiler flags.
pub fn cargo_target_prefix(triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}",
        triple.to_ascii_uppercase().replace(['-', '.'], "_")
    )
}

/// Underscored target suffix for cc, bindgen, CMake and pkg-config.
pub fn tool_target_suffix(triple: &str) -> String {
    triple.replace('-', "_")
}

pub fn is_verbose() -> bool {
    std::env::var_os(CARGO_PORTABLE_VERBOSE).is_some_and(|v| !v.is_empty())
}
