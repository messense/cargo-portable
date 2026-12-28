//! Meson cross files for `cargo portable env --meson`.

use std::path::Path;

use anyhow::{Context, Result, bail};
use cargo_portable::{Libc, RustTarget, Target, Tool, env_vars, pkg_config_libdir, wrapper};

pub(super) fn host_machine(target: &Target) -> Result<String> {
    let system = match target.libc {
        Libc::Glibc(_) | Libc::Musl if !target.is_hurd() => "linux",
        Libc::Darwin => "darwin",
        Libc::Mingw => "windows",
        _ => bail!("env --meson does not support target `{target}`"),
    };
    let family = match target.arch_family() {
        "powerpc" => "ppc",
        "powerpc64" => "ppc64",
        family @ ("s390x" | "aarch64" | "arm" | "x86" | "x86_64" | "riscv64" | "loongarch64") => {
            family
        }
        _ => bail!(
            "env --meson does not support architecture `{}`",
            target.arch()
        ),
    };
    let endian = if target.is_big_endian() {
        "big"
    } else {
        "little"
    };
    Ok(format!(
        "[host_machine]\nsystem = '{system}'\ncpu_family = '{family}'\ncpu = '{}'\nendian = '{endian}'\n",
        target.arch()
    ))
}

fn quoted(value: &str) -> Result<String> {
    // Meson doubles backslashes before parsing machine files, so a backslash
    // cannot escape an apostrophe. Multiline literals are raw strings.
    if value.contains(['\r', '\n'])
        || value.contains("'''")
        || value.ends_with('\'')
        || value.contains("@DIRNAME@")
        || value.contains("@GLOBAL_SOURCE_ROOT@")
    {
        bail!("env --meson cannot represent path `{value}` in a cross file");
    }
    if !value.contains('\'') {
        return Ok(format!("'{value}'"));
    }
    if !cfg!(windows) && value.contains('\\') {
        bail!("env --meson cannot represent path `{value}` in a cross file");
    }
    Ok(format!("'''{}'''", value.replace('\\', "/")))
}

pub(super) fn write_cross_file(rust: &RustTarget) -> Result<(String, String)> {
    let dir = rust.linker.parent().context("missing wrapper directory")?;
    let config = wrapper::Config::read(dir)?;
    let path = |p: &Path| quoted(p.to_str().context("env --meson requires UTF-8 paths")?);
    let tool = |t: Tool| path(&dir.join(t.exe_name()));
    let strip = dir.join(format!("strip{}", std::env::consts::EXE_SUFFIX));
    let strip = if strip.is_file() {
        format!("strip = {}\n", path(&strip)?)
    } else {
        String::new()
    };
    // An empty list leaves pkg-config's host defaults enabled. Use a single
    // empty entry to explicitly clear LIBDIR. Prefix .pc files already name
    // absolute installation paths, which sys_root would incorrectly rebase.
    let properties = if let Some(prefix) = config.native_prefix {
        format!(
            "sys_root = '/'\npkg_config_libdir = [{}]",
            quoted(&pkg_config_libdir(&prefix)?)?
        )
    } else {
        let root = config.sdkroot.or(config.sysroot);
        format!(
            "sys_root = {}\npkg_config_libdir = ['']",
            path(root.as_deref().unwrap_or(dir))?
        )
    };
    let text = format!(
        "[binaries]\n\
         c = {}\n\
         cpp = {}\n\
         ar = {}\n\
         ranlib = {}\n\
         {strip}pkg-config = {}\n\n\
         [properties]\n\
         needs_exe_wrapper = true\n\
         {properties}\n\n\
         [built-in options]\n\
         pkg_config_path = []\n\n{}",
        tool(Tool::Cc)?,
        tool(Tool::Cxx)?,
        tool(Tool::Ar)?,
        tool(Tool::Ranlib)?,
        tool(Tool::PkgConfig)?,
        host_machine(&rust.target)?
    );
    let file = dir.join("meson-cross.ini");
    crate::atomic_file::write_if_changed(&file, text.as_bytes(), false)
        .with_context(|| format!("writing {}", file.display()))?;
    let suffix = env_vars::tool_target_suffix(&rust.target.triple);
    Ok((
        format!("{}_{suffix}", env_vars::MESON_CROSS_FILE),
        file.display().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meson_machine_uses_family_and_target_byte_order() {
        for (spec, system, family, endian) in [
            ("aarch64-apple-darwin", "darwin", "aarch64", "little"),
            ("i686-pc-windows-gnu", "windows", "x86", "little"),
            ("armv7-unknown-linux-musleabihf", "linux", "arm", "little"),
            ("riscv64gc-unknown-linux-gnu", "linux", "riscv64", "little"),
            ("powerpc64le-unknown-linux-gnu", "linux", "ppc64", "little"),
            ("powerpc-unknown-linux-gnu", "linux", "ppc", "big"),
            ("s390x-unknown-linux-gnu", "linux", "s390x", "big"),
        ] {
            let target = Target::parse(spec).unwrap();
            let machine = host_machine(&target).unwrap();
            assert!(
                machine.contains(&format!("system = '{system}'")),
                "{machine}"
            );
            assert!(
                machine.contains(&format!("cpu_family = '{family}'")),
                "{machine}"
            );
            assert!(
                machine.contains(&format!("endian = '{endian}'")),
                "{machine}"
            );
        }
    }
}
