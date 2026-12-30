//! Centralized environment variable names used across `cargo-portable`.

pub use cross_sysroot::env_vars::*;

pub const CARGO_PORTABLE_ACCEPT_MSVC_LICENSE: &str = "CARGO_PORTABLE_ACCEPT_MSVC_LICENSE";
pub const CARGO_PORTABLE_BINDGEN: &str = "CARGO_PORTABLE_BINDGEN";
pub const CARGO_PORTABLE_GXX: &str = "CARGO_PORTABLE_GXX";
pub const CARGO_PORTABLE_VERBOSE: &str = "CARGO_PORTABLE_VERBOSE";
pub const CARGO_PORTABLE_LINK_EVIDENCE: &str = "CARGO_PORTABLE_LINK_EVIDENCE";

pub const CARGO: &str = "CARGO";
pub const CARGO_TARGET_DIR: &str = "CARGO_TARGET_DIR";
pub const CARGO_BUILD_RUSTC: &str = "CARGO_BUILD_RUSTC";
pub const CARGO_CFG_TARGET_FEATURE: &str = "CARGO_CFG_TARGET_FEATURE";
pub const CARGO_ENCODED_RUSTDOCFLAGS: &str = "CARGO_ENCODED_RUSTDOCFLAGS";
pub const CARGO_MAKEFLAGS: &str = "CARGO_MAKEFLAGS";
pub const MAKEFLAGS: &str = "MAKEFLAGS";
pub const MSVC_CL_FLAGS: [&str; 2] = ["CL", "_CL_"];
pub const MSVC_LINK_FLAGS: [&str; 2] = ["LINK", "_LINK_"];
pub const LIB: &str = "LIB";
pub const LIBRARY_PATH: &str = "LIBRARY_PATH";
pub const COMPILER_PATH: &str = "COMPILER_PATH";
pub const GCC_EXEC_PREFIX: &str = "GCC_EXEC_PREFIX";
pub const LIBCLANG_PATH: &str = "LIBCLANG_PATH";
pub const BINDGEN_EXTRA_CLANG_ARGS: &str = "BINDGEN_EXTRA_CLANG_ARGS";
pub const PKG_CONFIG: &str = "PKG_CONFIG";
pub const PKG_CONFIG_PATH: &str = "PKG_CONFIG_PATH";
pub const PKG_CONFIG_LIBDIR: &str = "PKG_CONFIG_LIBDIR";
pub const PKG_CONFIG_SYSROOT_DIR: &str = "PKG_CONFIG_SYSROOT_DIR";
pub const OPENSSL_DIR: &str = "OPENSSL_DIR";
pub const OPENSSL_LIBS: &str = "OPENSSL_LIBS";
pub const OPENSSL_STATIC: &str = "OPENSSL_STATIC";
pub const OPENSSL_LIB_DIR: &str = "OPENSSL_LIB_DIR";
pub const OPENSSL_INCLUDE_DIR: &str = "OPENSSL_INCLUDE_DIR";
pub const CMAKE_TOOLCHAIN_FILE: &str = "CMAKE_TOOLCHAIN_FILE";
pub const CMAKE_GENERATOR: &str = "CMAKE_GENERATOR";
pub const CMAKE_PREFIX_PATH: &str = "CMAKE_PREFIX_PATH";
pub const CMAKE_INCLUDE_PATH: &str = "CMAKE_INCLUDE_PATH";
pub const CMAKE_LIBRARY_PATH: &str = "CMAKE_LIBRARY_PATH";
pub const MESON_CROSS_FILE: &str = "MESON_CROSS_FILE";
pub const QEMU_LD_PREFIX: &str = "QEMU_LD_PREFIX";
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

/// Single-quote a token for POSIX `sh` / `shlex::split`, substituting an
/// optional escape sequence for Cargo's `\x1f` unit separator.
#[doc(hidden)]
pub fn shell_single_quote(s: &str, unit_separator: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./=:+,@".contains(c))
    {
        s.to_string()
    } else {
        format!(
            "'{}'",
            s.replace('\'', "'\\''").replace('\x1f', unit_separator)
        )
    }
}

/// Quote one argument for POSIX `shlex::split`.
#[doc(hidden)]
pub fn posix_quote(s: &str) -> String {
    shell_single_quote(s, "\x1f")
}
