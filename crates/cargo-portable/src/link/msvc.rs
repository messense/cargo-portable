use anyhow::{Context, Result};

use super::{LinkEnv, defaults};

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
pub fn msvc_libpaths(env: &LinkEnv) -> Result<Vec<String>> {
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
    if !cfg!(windows) {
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
pub(super) fn args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = ["-flavor", "link", "/nologo", "/Brepro", "/ignore:4099"]
        .map(String::from)
        .into();
    let lib = |l: &str| {
        if l.to_ascii_lowercase().ends_with(".lib") {
            l.to_string()
        } else {
            format!("{l}.lib")
        }
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.as_str();
        if let Some(rest) = a.strip_prefix("-Wl,") {
            out.extend(rest.split(',').filter(|x| !x.is_empty()).map(String::from));
        } else if a == "-Xlinker" {
            out.extend(it.next().cloned());
        } else if a == "-o" {
            out.push(format!("/out:{}", it.next().context("-o needs a value")?));
        } else if a == "-L" {
            out.push(format!(
                "/libpath:{}",
                it.next().context("-L needs a value")?
            ));
        } else if a == "-l" {
            out.push(lib(it.next().context("-l needs a value")?));
        } else if a == "-target" || a == "--target" {
            it.next();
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
        // Other driver options (-O2, -g, -fuse-ld=lld-link, ...) do not
        // reach the linker.
    }
    out.extend(msvc_libpaths(env)?);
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
