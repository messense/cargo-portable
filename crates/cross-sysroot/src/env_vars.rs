//! Centralized environment variable names and boolean parsing shared across
//! `cross-sysroot` and its callers.

use std::ffi::OsStr;

/// Lazy Cargo settings supplied only by the standalone compiler CLI.
#[doc(hidden)]
pub struct DriverConfig {
    pub rustc: fn() -> anyhow::Result<std::path::PathBuf>,
    pub offline: fn() -> anyhow::Result<Option<bool>>,
}

#[doc(hidden)]
pub static DRIVER_CONFIG: std::sync::OnceLock<DriverConfig> = std::sync::OnceLock::new();

pub const CARGO_PORTABLE_CACHE_DIR: &str = "CARGO_PORTABLE_CACHE_DIR";
pub const CARGO_PORTABLE_DATA: &str = "CARGO_PORTABLE_DATA";
pub const CARGO_PORTABLE_DATA_URL: &str = "CARGO_PORTABLE_DATA_URL";
pub const CARGO_PORTABLE_DATA_UNVERIFIED: &str = "CARGO_PORTABLE_DATA_UNVERIFIED";
pub const CARGO_PORTABLE_ANDROID_BACKEND: &str = "CARGO_PORTABLE_ANDROID_BACKEND";
pub const CARGO_PORTABLE_ANDROID_SYSROOT: &str = "CARGO_PORTABLE_ANDROID_SYSROOT";
pub const CARGO_PORTABLE_MSVC_SDK: &str = "CARGO_PORTABLE_MSVC_SDK";
pub const CARGO_PORTABLE_MUSL_SOURCE: &str = "CARGO_PORTABLE_MUSL_SOURCE";
pub const CARGO_PORTABLE_RUST_MINGW: &str = "CARGO_PORTABLE_RUST_MINGW";
pub const CARGO_PORTABLE_I686_RUST_STD: &str = "CARGO_PORTABLE_I686_RUST_STD";
pub const CARGO_PORTABLE_UNIVERSAL2: &str = "CARGO_PORTABLE_UNIVERSAL2";

pub const CARGO_NET_OFFLINE: &str = "CARGO_NET_OFFLINE";
pub const CARGO_BUILD_BUILD_DIR: &str = "CARGO_BUILD_BUILD_DIR";
pub const CARGO_ENCODED_RUSTFLAGS: &str = "CARGO_ENCODED_RUSTFLAGS";
pub const CLANG: &str = "CLANG";
pub const CPATH: &str = "CPATH";
pub const C_INCLUDE_PATH: &str = "C_INCLUDE_PATH";
pub const CPLUS_INCLUDE_PATH: &str = "CPLUS_INCLUDE_PATH";
pub const OBJC_INCLUDE_PATH: &str = "OBJC_INCLUDE_PATH";
pub const OBJCPLUS_INCLUDE_PATH: &str = "OBJCPLUS_INCLUDE_PATH";
pub(crate) const CLANG_INCLUDE_PATHS: &[&str] = &[
    CPATH,
    C_INCLUDE_PATH,
    CPLUS_INCLUDE_PATH,
    OBJC_INCLUDE_PATH,
    OBJCPLUS_INCLUDE_PATH,
];
pub const DYLD_FALLBACK_LIBRARY_PATH: &str = "DYLD_FALLBACK_LIBRARY_PATH";
pub const LD_LIBRARY_PATH: &str = "LD_LIBRARY_PATH";
pub const PATH: &str = "PATH";
pub const SDKROOT: &str = "SDKROOT";
pub const IPHONEOS_DEPLOYMENT_TARGET: &str = "IPHONEOS_DEPLOYMENT_TARGET";
pub const RUSTC: &str = "RUSTC";
pub const RUSTUP_AUTO_INSTALL: &str = "RUSTUP_AUTO_INSTALL";
#[cfg(unix)]
pub(crate) const RUSTUP_HOME: &str = "RUSTUP_HOME";
#[cfg(unix)]
pub(crate) const RUSTUP_TOOLCHAIN: &str = "RUSTUP_TOOLCHAIN";
pub const CARGO_HOME: &str = "CARGO_HOME";
pub(crate) const RUSTC_BOOTSTRAP: &str = "RUSTC_BOOTSTRAP";
pub const ANDROID_NDK_HOME: &str = "ANDROID_NDK_HOME";
pub const MACOSX_DEPLOYMENT_TARGET: &str = "MACOSX_DEPLOYMENT_TARGET";

/// Parse a user-facing boolean environment flag (`1`, `true`, `yes`, case-insensitive).
pub fn parse_flag(val: Option<&OsStr>) -> bool {
    val.and_then(OsStr::to_str)
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Whether Cargo's `CARGO_NET_OFFLINE` variable enables offline mode.
pub fn is_offline() -> bool {
    std::env::var(CARGO_NET_OFFLINE).is_ok_and(|s| s == "true" || s == "1")
}
