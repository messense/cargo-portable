//! Static binary-format auditing for `cargo-portable`: ELF (Linux GNU/musl,
//! Android, BSD, illumos/Solaris), Mach-O (macOS), PE (Windows), iOS static
//! archives, and recursive `DT_NEEDED` resolution inside a staged sysroot.

pub mod elf;
pub mod ios;
pub mod macho;
pub mod pe;
pub mod resolver;

/// Builds for both macOS architectures, then merges them with `fat-macho`.
pub const UNIVERSAL2: &str = "universal2-apple-darwin";
