use anyhow::{Context, Result};

use super::{LinkArg, LinkArgs, LinkEnv, Linker, defaults};

/// Whether MSVC code links the static runtime (`libcmt`) rather than the
/// DLL one (`msvcrt`): asked for on the command line as clang does, or by
/// `-C target-feature=+crt-static`, which Cargo tells build scripts in
/// `CARGO_CFG_TARGET_FEATURE`.
pub fn msvc_static_crt(args: &[String]) -> bool {
    if let Some(a) = args
        .iter()
        .rev()
        .find_map(|a| a.strip_prefix("-fms-runtime-lib="))
    {
        return a.starts_with("static");
    }
    std::env::var(crate::env_vars::CARGO_CFG_TARGET_FEATURE)
        .is_ok_and(|f| f.split(',').any(|f| f == "crt-static"))
}

/// Target and SDK options shared by the `lld-link` and GNU-style drivers.
pub fn msvc_libpaths(env: &LinkEnv, linker: &Linker<'_>) -> Result<Vec<String>> {
    let root = env.sysroot.context("no MSVC SDK")?;
    let mut dirs = cross_sysroot::msvc_sdk::lib_dirs(root, env.target)?;
    let mut args: Vec<_> = dirs
        .iter()
        .map(|d| format!("/libpath:{}", d.display()))
        .collect();
    // An EC object can also be part of ARM64X. Unlike rustc, standalone
    // clang and CMake links don't necessarily specify a machine.
    if env.target.arch() == "arm64ec" {
        args.push("/machine:arm64ec".into());
    }
    // mold-link looks up library names case-insensitively itself and rejects /vfsoverlay.
    if !cfg!(windows) && matches!(linker, Linker::RustLld) {
        dirs.retain(|d| d.is_dir());
        if !dirs.is_empty() {
            let overlay = cross_sysroot::clang::msvc_vfs_overlay(&dirs)?;
            args.push(format!("/vfsoverlay:{}", overlay.display()));
        }
    }
    Ok(args)
}

/// A gcc-style link line, as CMake and one-step `cc x.c -o x.exe` builds
/// give clang for MSVC targets, as `lld-link` options. As with clang, the
/// default libraries are the C runtime and `oldnames`.
pub(super) fn args(env: &LinkEnv, args: &[String], linker: &Linker<'_>) -> Result<Vec<String>> {
    let mut out: Vec<String> = ["/nologo", "/Brepro", "/ignore:4099"]
        .map(String::from)
        .into();
    let lib = |l: &str| {
        if l.to_ascii_lowercase().ends_with(".lib") {
            l.to_string()
        } else {
            format!("{l}.lib")
        }
    };
    let mut debug = false;
    let mut it = LinkArgs::new(args);
    while let Some(arg) = it.next() {
        let a = match arg {
            LinkArg::Driver(a) => a,
            LinkArg::Linker(a) => {
                out.push(a.into());
                continue;
            }
        };
        if a == "-o" {
            out.push(format!("/out:{}", it.value().context("-o needs a value")?));
        } else if a == "-L" {
            out.push(format!(
                "/libpath:{}",
                it.value().context("-L needs a value")?
            ));
        } else if a == "-l" {
            out.push(lib(it.value().context("-l needs a value")?));
        } else if a == "-e" {
            out.push(format!(
                "/entry:{}",
                it.value().context("-e needs a value")?
            ));
        } else if a == "-u" {
            out.push(format!(
                "/include:{}",
                it.value().context("-u needs a symbol")?
            ));
        } else if super::link_operands(a) > 0 {
            // Unsupported driver options must not turn their operands into input files.
            for _ in 0..super::link_operands(a) {
                it.value().with_context(|| format!("{a} needs a value"))?;
            }
        } else if matches!(a, "-g" | "-g0" | "-g1" | "-g2" | "-g3" | "-gcodeview") {
            debug = a != "-g0";
        } else if a == "-shared" {
            out.push("/dll".into());
        } else if a == "-mwindows" || a == "-mconsole" {
            out.push(format!("/subsystem:{}", &a[2..]));
        } else if let Some(o) = a.strip_prefix("-o") {
            out.push(format!("/out:{o}"));
        } else if let Some(d) = a.strip_prefix("-L") {
            out.push(format!("/libpath:{d}"));
        } else if let Some(l) = a.strip_prefix("-l") {
            out.push(lib(l));
        } else if !a.starts_with('-') {
            // Objects, archives, and import libraries such as kernel32.lib.
            out.push(a.to_string());
        }
        // Other driver options (-O2, -fuse-ld=lld-link, ...) do not
        // reach the linker.
    }
    if debug {
        out.push("/debug".into());
    }
    out.extend(msvc_libpaths(env, linker)?);
    if defaults(args).1 {
        let crt = if msvc_static_crt(args) {
            "libcmt"
        } else {
            "msvcrt"
        };
        out.extend([format!("/defaultlib:{crt}"), "/defaultlib:oldnames".into()]);
    }
    Ok(out)
}
