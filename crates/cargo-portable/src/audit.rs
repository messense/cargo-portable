//! Static binary-format auditing for `cargo-portable`: ELF (Linux GNU/musl,
//! Android, BSD, illumos/Solaris), Mach-O (macOS), PE (Windows), Apple static
//! archives, and recursive `DT_NEEDED` resolution inside a staged sysroot.

pub mod apple;
pub mod diff;
mod elf;
pub mod ios;
pub mod macho;
pub mod pe;
mod report;
pub mod resolver;

pub use elf::*;
