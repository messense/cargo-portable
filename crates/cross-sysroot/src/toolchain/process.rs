//! Process execution, `rust-lld` command setup, and `PATH` executable lookup.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Start a `rust-lld` command. On macOS, point `DYLD_FALLBACK_LIBRARY_PATH` at
/// the toolchain's `lib/` directory so `rust-lld` in Rust 1.98.0–1.99.0 finds
/// `libLLVM.dylib` when invoked directly outside rustup (rust-lang/rust#163947).
pub fn lld_command(rust_lld: &Path) -> Command {
    let mut cmd = Command::new(rust_lld);
    if cfg!(target_os = "macos")
        && let Some(libdir) = rust_lld.ancestors().nth(4).filter(|d| d.is_dir())
    {
        let mut paths = vec![libdir.to_path_buf()];
        if let Some(existing) = std::env::var_os(crate::env_vars::DYLD_FALLBACK_LIBRARY_PATH) {
            paths.extend(std::env::split_paths(&existing));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env(crate::env_vars::DYLD_FALLBACK_LIBRARY_PATH, joined);
        }
    }
    cmd
}

/// Run a command and fail with its output if it fails.
pub fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("failed to start {cmd:?}"))?;
    if !out.status.success() {
        bail!(
            "{cmd:?} failed ({}):\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

pub(crate) fn output(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .output()
        .with_context(|| format!("failed to start {cmd:?}"))?;
    if !out.status.success() {
        bail!("{cmd:?} failed:\n{}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(String::from_utf8(out.stdout)?)
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

/// Find an executable on `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os(crate::env_vars::PATH).unwrap_or_default();
    std::env::split_paths(&path).find_map(|dir| {
        let p = dir.join(name);
        if executable(&p) {
            return Some(p);
        }
        let exe = dir.join(format!("{name}.exe"));
        executable(&exe).then_some(exe)
    })
}

/// Find a GNU `ld` executable on `PATH` supporting `emulation`.
pub fn find_bfd(emulation: &str) -> Result<PathBuf> {
    let candidates: &[&str] = match emulation {
        "elf32_sparc" => &["sparc-linux-gnu-ld", "sparc64-linux-gnu-ld", "ld.bfd", "ld"],
        _ => &["ld.bfd", "ld"],
    };
    for name in candidates {
        let Some(path) = which(name) else {
            continue;
        };
        if supports_bfd_emulation(&path, emulation) {
            return Ok(path);
        }
    }
    bail!(
        "requires GNU ld with {emulation} emulation on PATH (for example `sparc-linux-gnu-ld`, `sparc64-linux-gnu-ld`, or multiarch `ld.bfd`)"
    )
}

/// Whether `ld` is a GNU `ld` that reports `emulation` in `ld -V`.
pub fn supports_bfd_emulation(ld: &Path, emulation: &str) -> bool {
    let Ok(out) = Command::new(ld).arg("-V").output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.split_whitespace().any(|tok| tok == emulation)
}

/// The newest `<name>-NN` on `PATH` (as Debian installs LLVM tools), else
/// `<name>`.
pub fn which_versioned(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os(crate::env_vars::PATH).unwrap_or_default();
    let prefix = format!("{name}-");
    let mut best: Option<(u32, PathBuf)> = None;
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let file = e.file_name();
            let file = file.to_string_lossy();
            let stem = file.strip_suffix(".exe").unwrap_or(&file);
            if let Some(v) = stem
                .strip_prefix(&prefix)
                .and_then(|v| v.parse::<u32>().ok())
                && best.as_ref().is_none_or(|b| v > b.0)
                && executable(&e.path())
            {
                best = Some((v, e.path()));
            }
        }
    }
    best.map(|b| b.1).or_else(|| which(name))
}
