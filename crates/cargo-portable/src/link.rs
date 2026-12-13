//! Translate the gcc-style link line rustc (or a build script) passes to `cc`
//! into a `rust-lld` command for ELF, Mach-O or MinGW COFF.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::{GlibcVersion, Libc, Target};

/// What the link driver knows beyond the command line.
pub struct LinkEnv<'a> {
    pub target: &'a Target,
    pub sysroot: Option<&'a Path>,
    /// Extra `-L` directories, such as the cached libc++.
    pub extra_lib_dirs: Vec<PathBuf>,
}

/// Expand `@file` response files (gcc quoting: whitespace separates
/// arguments, backslash escapes, single and double quotes group).
pub fn expand_response_files(args: Vec<OsString>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for a in args {
        let a = a
            .into_string()
            .map_err(|a| anyhow::anyhow!("non-UTF-8 argument {a:?}"))?;
        if let Some(file) = a.strip_prefix('@') {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("failed to read response file {file}"))?;
            out.extend(split_gcc(&text));
        } else {
            out.push(a);
        }
    }
    Ok(out)
}

fn split_gcc(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut has) = (Vec::new(), String::new(), false);
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', _) => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    has = true;
                }
            }
            (q @ ('"' | '\''), None) => {
                quote = Some(q);
                has = true;
            }
            (q, Some(open)) if q == open => quote = None,
            (c, None) if c.is_whitespace() => {
                if has {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (c, _) => {
                cur.push(c);
                has = true;
            }
        }
    }
    if has {
        out.push(cur);
    }
    out
}

/// A response file holding `args`, quoted for lld's GNU tokenizer or, with
/// `windows`, its Windows one (the MSVC C runtime's rules).
pub fn response_file(args: &[String], windows: bool) -> String {
    let mut out = String::new();
    for a in args {
        if windows {
            out.push('"');
            let mut backslashes = 0;
            for c in a.chars() {
                match c {
                    '\\' => backslashes += 1,
                    '"' => {
                        out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                        out.push('"');
                        backslashes = 0;
                    }
                    c => {
                        out.extend(std::iter::repeat_n('\\', backslashes));
                        out.push(c);
                        backslashes = 0;
                    }
                }
            }
            out.extend(std::iter::repeat_n('\\', backslashes * 2));
            out.push('"');
        } else if a.is_empty() {
            out.push_str("\"\"");
        } else {
            for c in a.chars() {
                if c.is_whitespace() || matches!(c, '\\' | '"' | '\'') {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        out.push('\n');
    }
    out
}

/// Flags a compiler driver accepts that mean nothing to the linker.
fn is_driver_only(a: &str) -> bool {
    matches!(
        a,
        "-nodefaultlibs"
            | "-nostartfiles"
            | "-nostdlib"
            | "-m64"
            | "-m32"
            | "-pthread"
            | "-g"
            | "-fno-use-linker-plugin"
    ) || a.starts_with("-fuse-ld=")
        || a.starts_with("-B")
        || a.starts_with("-march")
        || a.starts_with("-mcpu")
        || a.starts_with("-mtune")
        || a.starts_with("-mfloat-abi")
        || a.starts_with("-mfpu")
        || a.starts_with("--target=")
        || a.starts_with("-O")
        || (a.starts_with("-f") && a != "-flavor")
        || a.starts_with("-W") && !a.starts_with("-Wl,")
        || a.starts_with("-std=")
        || a.starts_with("-stdlib=")
        || a.starts_with("-D")
        || a.starts_with("-I")
}

/// Build the `rust-lld` command line for this link.
pub fn lld_args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    match env.target.libc {
        Libc::Glibc(_) | Libc::Musl => elf(env, args),
        Libc::Mingw => mingw(env, args),
        Libc::Darwin => darwin(env, args),
    }
}

/// Generic gcc → GNU ld translation shared by ELF and MinGW.
fn gnu_common(args: &[String], out: &mut Vec<String>) -> (bool, bool) {
    let (mut shared, mut is_static) = (false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.as_str();
        if let Some(rest) = a.strip_prefix("-Wl,") {
            out.extend(rest.split(',').filter(|x| !x.is_empty()).map(String::from));
        } else if a == "-Xlinker" {
            out.extend(it.next().cloned());
        } else if a == "-target" {
            it.next();
        } else if is_driver_only(a) {
        } else if a == "-shared" {
            shared = true;
            out.push("-shared".into());
        } else if a == "-static-pie" {
            is_static = true;
            out.extend(["-static", "-pie", "--no-dynamic-linker", "-z", "text"].map(String::from));
        } else if a == "-static" {
            is_static = true;
            out.push(a.into());
        } else if a == "-no-pie" {
            out.push("--no-pie".into());
        } else if a == "-rdynamic" {
            out.push("--export-dynamic".into());
        } else {
            out.push(a.into());
        }
    }
    (shared, is_static)
}

fn elf(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let mut user = Vec::new();
    let (shared, is_static) = gnu_common(args, &mut user);
    let mut out = vec!["-flavor".to_string(), "gnu".to_string()];
    if let (Libc::Glibc(_), Some(sr)) = (env.target.libc, env.sysroot) {
        let arch = cross_sysroot::glibc::ldso(env.target)?;
        if !shared {
            out.push(sr.join("Scrt1.o").display().to_string());
            if !is_static {
                out.push(format!("--dynamic-linker={arch}"));
            }
        }
        // __dso_handle, needed by atexit and Rust's thread-local destructors.
        out.push(sr.join("crtbeginS.o").display().to_string());
        out.push(format!("-L{}", sr.display()));
    }
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    // rust-lld puts .ARM.exidx between .rel.dyn and .rel.plt. With BIND_NOW,
    // ld.so before glibc 2.23 (bug 14341) reads them as one table and treats
    // unwind entries as relocations, so fall back to lazy binding there.
    if let Libc::Glibc(v) = env.target.libc {
        let arch = env.target.arch();
        if !is_static
            && v < GlibcVersion::new(2, 23, 0)
            && (arch.starts_with("arm") || arch.starts_with("thumb"))
        {
            out.extend(["-z".to_string(), "lazy".to_string()]);
        }
    }
    Ok(out)
}

fn mingw(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let emulation = match env.target.arch() {
        "x86_64" => "i386pep",
        "i686" | "i586" => "i386pe",
        "aarch64" => "arm64pe",
        "thumbv7a" => "thumb2pe",
        a => anyhow::bail!("unsupported windows-gnu architecture {a}"),
    };
    let mut user = Vec::new();
    gnu_common(args, &mut user);
    let mut out = vec![
        "-flavor".to_string(),
        "gnu".to_string(),
        "-m".to_string(),
        emulation.to_string(),
    ];
    if let Some(sr) = env.sysroot {
        out.push(format!("-L{}", sr.display()));
    }
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    Ok(out)
}

fn darwin(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let mut user = Vec::new();
    let mut sdk = std::env::var_os("SDKROOT")
        .map(PathBuf::from)
        .or(env.sysroot.map(Path::to_path_buf));
    let mut min = env.target.macos_deployment_target();
    let mut arch = if env.target.arch() == "aarch64" {
        "arm64".to_string()
    } else {
        env.target.arch().to_string()
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.as_str();
        if let Some(rest) = a.strip_prefix("-Wl,") {
            user.extend(rest.split(',').filter(|x| !x.is_empty()).map(String::from));
        } else if a == "-Xlinker" {
            user.extend(it.next().cloned());
        } else if a == "-isysroot" || a == "--sysroot" {
            sdk = it.next().map(PathBuf::from);
        } else if let Some(s) = a.strip_prefix("--sysroot=") {
            sdk = Some(s.into());
        } else if let Some(v) = a.strip_prefix("-mmacosx-version-min=") {
            min = v.to_string();
        } else if a == "-arch" {
            arch = it.next().cloned().unwrap_or(arch);
        } else if a == "-target" {
            it.next();
        } else if a == "-dynamiclib" || a == "-shared" {
            user.push("-dylib".into());
        } else if a == "-pie" || a == "-no-pie" || is_driver_only(a) {
        } else {
            user.push(a.into());
        }
    }
    let sdk = sdk.context("no macOS SDK: set SDKROOT")?;
    let sdk_version = cross_sysroot::darwin_sdk_version(&sdk).unwrap_or_else(|_| min.clone());
    let mut out: Vec<String> = [
        "-flavor",
        "darwin",
        "-arch",
        &arch,
        "-platform_version",
        "macos",
        &min,
        &sdk_version,
    ]
    .map(String::from)
    .into();
    out.push("-syslibroot".into());
    out.push(sdk.display().to_string());
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn writes_response_files_lld_reads_back() {
        let args = s(&["a b", "C:\\dir\\", "say \"hi\"", "", "plain"]);
        // GNU quoting reads back with the same tokenizer as rustc's files.
        assert_eq!(split_gcc(&response_file(&args, false)), args);
        assert_eq!(
            response_file(&args, true),
            "\"a b\"\n\"C:\\dir\\\\\"\n\"say \\\"hi\\\"\"\n\"\"\n\"plain\"\n"
        );
    }

    #[test]
    fn response_file_quoting() {
        assert_eq!(
            split_gcc("a\\ b \"c d\"\n'e\\'f' g\\\\h"),
            s(&["a b", "c d", "e'f", "g\\h"])
        );
    }

    #[test]
    fn glibc_executable_gets_startup_files() {
        let t = Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap();
        let env = LinkEnv {
            target: &t,
            sysroot: Some(Path::new("/sr")),
            extra_lib_dirs: vec![],
        };
        let out = lld_args(
            &env,
            &s(&[
                "-m64",
                "x.o",
                "-Wl,--as-needed,-z,noexecstack",
                "-lc",
                "-pie",
                "-o",
                "out",
                "-nodefaultlibs",
            ]),
        )
        .unwrap();
        assert_eq!(
            out,
            s(&[
                "-flavor",
                "gnu",
                "/sr/Scrt1.o",
                "--dynamic-linker=/lib/ld-linux-aarch64.so.1",
                "/sr/crtbeginS.o",
                "-L/sr",
                "x.o",
                "--as-needed",
                "-z",
                "noexecstack",
                "-lc",
                "-pie",
                "-o",
                "out"
            ])
        );
        let out = lld_args(&env, &s(&["-shared", "x.o"])).unwrap();
        assert!(
            !out.iter()
                .any(|a| a.contains("Scrt1") || a.contains("dynamic-linker"))
        );
    }
}
