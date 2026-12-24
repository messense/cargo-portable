use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use cross_sysroot::Libc;

/// mold dispatches by argv[0]. Preserve the installation directory and
/// never resolve a driver symlink to its ELF-defaulting destination.
pub(crate) fn mold_command(requested: &str, libc: &Libc) -> Result<Command> {
    let (name, flag, platform) = match libc {
        Libc::Darwin => ("ld64.mold", "-v", "macOS"),
        Libc::Msvc => ("mold-link", "--version", "x86-64 Windows MSVC"),
        _ => return Ok(Command::new(requested)),
    };
    let stem = crate::strip_exe(requested);
    let suffix = &requested[stem.len()..];
    let driver = Path::new(requested).with_file_name(format!("{name}{suffix}"));
    let hint = || {
        format!(
            "install mold 3.1.0 or newer as {} to use mold for {platform}",
            driver.display()
        )
    };
    let probe = Command::new(&driver)
        .arg(flag)
        .output()
        .with_context(hint)?;
    let supported = match libc {
        Libc::Msvc => String::from_utf8_lossy(&probe.stdout).contains("compatible with link.exe"),
        _ => probe.stderr.starts_with(b"mold-macho "),
    };
    ensure!(probe.status.success() && supported, "{}", hint());
    Ok(Command::new(driver))
}
