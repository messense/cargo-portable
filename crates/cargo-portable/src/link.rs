//! Translate the gcc-style link line rustc (or a build script) passes to `cc`
//! into a `rust-lld` command for ELF, Mach-O or MinGW COFF.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::{Bsd, GlibcVersion, Libc, Target};

/// What the link driver knows beyond the command line.
pub struct LinkEnv<'a> {
    pub target: &'a Target,
    pub sysroot: Option<&'a Path>,
    /// A macOS SDK the user chose with `SDKROOT`, which wins over the
    /// generated one (and over the `-isysroot` rustc passes on macOS).
    pub sdkroot: Option<&'a Path>,
    /// rustup's library directory for the target: `compiler_builtins` and
    /// the `self-contained` crt objects.
    pub rust_libdir: &'a Path,
    /// Extra `-L` directories, such as the cached libc++.
    pub extra_lib_dirs: Vec<PathBuf>,
    /// `-L` directories searched last: MinGW import libraries generated for
    /// libraries the link names but rust-mingw lacks.
    pub late_lib_dirs: Vec<PathBuf>,
    /// Invoked as `c++`, so the default libraries include libc++.
    pub cxx: bool,
}

/// Whether to add the startup files and the default libraries, as gcc does
/// unless told otherwise. rustc always passes `-nodefaultlibs`, and
/// `-nostartfiles` when it adds crt objects itself.
fn defaults(args: &[String]) -> (bool, bool) {
    let has = |f: &str| args.iter().any(|a| a == f);
    let nostdlib = has("-nostdlib");
    (
        !nostdlib && !has("-nostartfiles"),
        !nostdlib && !has("-nodefaultlibs"),
    )
}

/// Rust's `compiler_builtins`, which stands in for libgcc: the helpers
/// clang-built code calls, such as `__udivti3`.
fn compiler_builtins(libdir: &Path) -> Option<String> {
    std::fs::read_dir(libdir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("libcompiler_builtins-") && n.ends_with(".rlib"))
        })
        .map(|p| p.display().to_string())
}

fn path(p: PathBuf) -> String {
    p.display().to_string()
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
            | "-pthread"
            | "-pipe"
            | "-w"
            | "-pedantic"
            | "-nolibc"
            | "-static-libgcc"
            | "-static-libstdc++"
            | "-fno-use-linker-plugin"
    ) || a.starts_with("-fuse-ld=")
        || a.starts_with("--unwindlib=")
        || a.starts_with("--rtlib=")
        || a.starts_with("-B")
        // Code generation and debug info (-m64, -march=, -g3, ...), which
        // build systems pass to links too. MinGW's -mwindows and -mconsole
        // pick the subsystem, so gnu_common translates them first.
        || a.starts_with("-m")
        || a.starts_with("-g")
        || a.starts_with("--target=")
        || a.starts_with("-O")
        || (a.starts_with("-f") && a != "-flavor" && a != "-framework")
        || a.starts_with("-W") && !a.starts_with("-Wl,")
        || a.starts_with("-std=")
        || a.starts_with("-stdlib=")
        || a.starts_with("-D")
        || a.starts_with("-U")
        || a.starts_with("-I")
}

/// Build the `rust-lld` command line for this link.
pub fn lld_args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    match env.target.libc {
        Libc::Glibc(_) | Libc::Musl | Libc::Bsd(..) => elf(env, args),
        Libc::Mingw => mingw(env, args),
        Libc::Darwin => darwin(env, args),
        Libc::Wasi => wasi(env, args),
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
        } else if a == "-mwindows" || a == "-mconsole" {
            out.extend(["--subsystem".into(), a[2..].to_string()]);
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
    let (start, libs) = defaults(args);
    let pie = args.iter().any(|a| a == "-pie" || a == "-static-pie");
    let mut user = Vec::new();
    let (shared, is_static) = gnu_common(args, &mut user);
    let mut out = vec!["-flavor".to_string(), "gnu".to_string()];
    let mut tail = Vec::new();
    match env.target.libc {
        Libc::Glibc(_) => {
            // openssl-sys and similar C builds pass -latomic unconditionally on
            // 32-bit targets; clang emits native atomics on armv7/i686 and the
            // sysroot ships no libatomic. Code that truly needs a helper fails
            // to link naming the symbol.
            user.retain(|a| a != "-latomic");
            if let Some(sr) = env.sysroot {
                if !shared {
                    if start {
                        out.push(path(sr.join("Scrt1.o")));
                    }
                    if !is_static {
                        let ldso = cross_sysroot::glibc::ldso(env.target)?;
                        out.push(format!("--dynamic-linker={ldso}"));
                        // Like clang and gcc today, link PIE unless told
                        // otherwise; rustc always says.
                        if !args.iter().any(|a| a == "-pie" || a == "-no-pie") {
                            out.push("-pie".into());
                        }
                    }
                }
                // __dso_handle, needed by atexit and Rust's thread-local destructors.
                if start {
                    out.push(path(sr.join("crtbeginS.o")));
                }
                out.push(format!("-L{}", sr.display()));
            }
            if libs {
                tail.push("--as-needed".into());
                if env.cxx {
                    tail.extend(["-lc++", "-lm"].map(String::from));
                }
                if env.cxx || args.iter().any(|a| a == "-pthread") {
                    tail.push("-lpthread".into());
                }
                tail.extend(["-lgcc_s", "--no-as-needed", "-lc"].map(String::from));
                tail.extend(compiler_builtins(env.rust_libdir));
            }
        }
        Libc::Musl => {
            // musl's libc.a holds libm, libpthread and the rest, and rustup
            // ships no empty archives for them, as musl installs do.
            user.retain(|a| {
                !matches!(
                    a.as_str(),
                    "-lm"
                        | "-lpthread"
                        | "-ldl"
                        | "-lrt"
                        | "-lutil"
                        | "-lcrypt"
                        | "-lresolv"
                        | "-lxnet"
                        | "-latomic"
                )
            });
            // rustup's self-contained musl: crt objects, libc.a, libunwind.a.
            let sc = env.rust_libdir.join("self-contained");
            if start || libs {
                out.push(format!("-L{}", sc.display()));
            }
            if libs {
                if env.cxx {
                    tail.extend(["-lc++", "-lunwind"].map(String::from));
                }
                tail.push("-lc".into());
                if let Some(nonshared) = env.sysroot.map(|sr| sr.join("libc_nonshared.a")) {
                    tail.push(path(nonshared));
                }
                tail.extend(compiler_builtins(env.rust_libdir));
            }
            if start {
                let s = if shared || pie { "S" } else { "" };
                if !shared {
                    out.push(path(sc.join(if pie { "rcrt1.o" } else { "crt1.o" })));
                }
                out.push(path(sc.join("crti.o")));
                out.push(path(sc.join(format!("crtbegin{s}.o"))));
                tail.push(path(sc.join(format!("crtend{s}.o"))));
                tail.push(path(sc.join("crtn.o")));
            }
        }
        Libc::Bsd(os, ..) => {
            // Libraries rustc's libc crate names that zig has no lists for
            // (FreeBSD's libkvm and friends). Code that calls them fails to
            // link, naming the function.
            user.retain(|a| {
                !matches!(
                    a.as_str(),
                    "-lkvm" | "-lmemstat" | "-lprocstat" | "-ldevstat"
                )
            });
            if let Some(sr) = env.sysroot {
                if !shared {
                    if start {
                        out.push(path(sr.join("Scrt1.o")));
                    }
                    if !is_static {
                        let ldso = match os {
                            Bsd::FreeBsd => "/libexec/ld-elf.so.1",
                            Bsd::NetBsd => "/usr/libexec/ld.elf_so",
                            Bsd::OpenBsd => "/usr/libexec/ld.so",
                        };
                        out.push(format!("--dynamic-linker={ldso}"));
                        if !args.iter().any(|a| a == "-pie" || a == "-no-pie") {
                            out.push("-pie".into());
                        }
                    }
                }
                if start {
                    out.push(path(sr.join("crtbeginS.o")));
                }
                out.push(format!("-L{}", sr.display()));
            }
            if libs {
                tail.push("--as-needed".into());
                if env.cxx {
                    tail.extend(["-lc++", "-lm"].map(String::from));
                }
                if env.cxx || args.iter().any(|a| a == "-pthread") {
                    tail.push("-lpthread".into());
                }
                if os != Bsd::OpenBsd {
                    tail.push("-lgcc_s".into());
                }
                tail.extend(["--no-as-needed", "-lc"].map(String::from));
                tail.extend(compiler_builtins(env.rust_libdir));
            }
            // NetBSD's crtendS.o ends the .eh_frame crtbeginS.o registers.
            if let Some(end) = env
                .sysroot
                .map(|sr| sr.join("crtendS.o"))
                .filter(|p| p.is_file())
                && start
            {
                tail.push(path(end));
            }
        }
        _ => unreachable!(),
    }
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    out.extend(tail);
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
    let (start, libs) = defaults(args);
    // rustc passes gnullvm links `-nolibc` (no C runtime libraries, but
    // the unwinder it names with --unwindlib) instead of `-nodefaultlibs`.
    let nolibc = env.target.is_gnullvm() && args.iter().any(|a| a == "-nolibc");
    // rustc names its rsbegin.o and rsend.o by path; the sysroot has fixed
    // copies of them where rustup's are unusable (i686-pc-windows-gnu).
    let args: Vec<String> = args
        .iter()
        .map(|a| {
            let p = Path::new(a);
            let own = matches!(
                p.file_name().and_then(|n| n.to_str()),
                Some("rsbegin.o" | "rsend.o")
            )
            .then(|| env.sysroot.map(|sr| sr.join(p.file_name().unwrap())))
            .flatten()
            .filter(|o| o.is_file());
            own.map_or_else(|| a.clone(), path)
        })
        .collect();
    let args = &args[..];
    let mut user = Vec::new();
    let (shared, _) = gnu_common(args, &mut user);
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
    if start {
        let crt = if shared { "dllcrt2.o" } else { "crt2.o" };
        // The sysroot has its own crt objects where rustup's are unusable.
        let own = env.sysroot.map(|sr| sr.join(crt)).filter(|p| p.is_file());
        out.push(path(own.unwrap_or_else(|| {
            env.rust_libdir.join("self-contained").join(crt)
        })));
    }
    out.extend(user);
    // Import libraries generated for this link, searched after every other
    // directory so the user's own libraries win.
    out.extend(
        env.late_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    if nolibc {
        out.push("-lunwind".into());
    } else if libs && env.target.is_gnullvm() {
        // llvm-mingw's defaults: libunwind instead of libgcc, and the UCRT
        // that rust-mingw's libmsvcrt.a imports from.
        if env.cxx {
            out.push("-lc++".into());
        }
        out.extend(
            [
                "-lmingw32",
                "-lunwind",
                "-lmingwex",
                "-lmsvcrt",
                "-lkernel32",
                "-ladvapi32",
                "-lshell32",
                "-luser32",
            ]
            .map(String::from),
        );
        out.extend(compiler_builtins(env.rust_libdir));
    } else if libs {
        if env.cxx {
            out.push("-lc++".into());
        }
        out.extend(
            [
                "-lmingw32",
                "-lgcc",
                "-lgcc_eh",
                // i686's libgcc unwinds with DWARF and locks with winpthreads.
                "-lpthread",
                "-lmoldname",
                "-lmingwex",
                "-lmsvcrt",
                "-lkernel32",
                "-ladvapi32",
                "-lshell32",
                "-luser32",
            ]
            .map(String::from),
        );
    }
    Ok(out)
}

/// The `-l` libraries of a MinGW `rust-lld` command that none of its `-L`
/// directories holds, under any name lld's MinGW driver searches.
pub fn missing_libs(lld_args: &[String]) -> Vec<String> {
    let (mut dirs, mut libs): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let mut it = lld_args.iter().map(String::as_str);
    while let Some(a) = it.next() {
        if a == "-L" {
            dirs.extend(it.next());
        } else if a == "-l" {
            libs.extend(it.next());
        } else if let Some(d) = a.strip_prefix("-L") {
            dirs.push(d);
        } else if let Some(l) = a.strip_prefix("-l").filter(|l| !l.starts_with(':')) {
            libs.push(l);
        }
    }
    let mut missing: Vec<String> = Vec::new();
    for lib in libs {
        let names = [
            format!("lib{lib}.dll.a"),
            format!("{lib}.dll.a"),
            format!("lib{lib}.a"),
            format!("{lib}.lib"),
            format!("lib{lib}.dll"),
            format!("{lib}.dll"),
        ];
        let found = dirs
            .iter()
            .any(|d| names.iter().any(|n| Path::new(d).join(n).is_file()));
        if !found && !missing.iter().any(|m| m == lib) {
            missing.push(lib.to_string());
        }
    }
    missing
}

/// A build system's own link line (`cc x.o -o x.wasm`), with rustup's
/// self-contained wasi-libc as the C library. rustc links WASI itself.
fn wasi(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let (start, libs) = defaults(args);
    let sc = env.rust_libdir.join("self-contained");
    let mut user = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let a = a.as_str();
        if let Some(rest) = a.strip_prefix("-Wl,") {
            user.extend(rest.split(',').filter(|x| !x.is_empty()).map(String::from));
        } else if a == "-Xlinker" {
            user.extend(it.next().cloned());
        } else if a == "-target" {
            it.next();
        } else if !matches!(a, "-shared" | "-pie" | "-no-pie" | "-rdynamic") && !is_driver_only(a) {
            user.push(a.into());
        }
    }
    let mut out = vec!["-flavor".to_string(), "wasm".to_string()];
    if start {
        out.push(path(sc.join("crt1-command.o")));
    }
    out.push(format!("-L{}", sc.display()));
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    if libs {
        out.push("-lc".into());
        out.extend(compiler_builtins(env.rust_libdir));
    }
    Ok(out)
}

fn darwin(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let (_, libs) = defaults(args);
    let mut user = Vec::new();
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
        } else if a == "-isysroot" || a == "--sysroot" || a == "-iframework" {
            // rustc's -isysroot names Xcode's SDK on macOS, whose .tbd files
            // rust-lld may not read; the SDK comes from LinkEnv instead.
            // -iframework only adds a header search path.
            it.next();
        } else if a.starts_with("--sysroot=") {
        } else if let Some(v) = a.strip_prefix("-mmacosx-version-min=") {
            min = v.to_string();
        } else if a == "-arch" {
            arch = it.next().cloned().unwrap_or(arch);
        } else if a == "-target" {
            it.next();
        } else if a == "-l" {
            // ld64 (rust-lld -flavor darwin) only accepts joined `-l<name>`.
            if let Some(lib) = it.next() {
                user.push(format!("-l{lib}"));
            }
        } else if a == "-dynamiclib" || a == "-shared" {
            user.push("-dylib".into());
        } else if a == "-pie" || a == "-no-pie" || is_driver_only(a) {
        } else {
            user.push(a.into());
        }
    }
    let sdk = env
        .sdkroot
        .or(env.sysroot)
        .context("no macOS SDK: set SDKROOT")?;
    let sdk_version = cross_sysroot::darwin_sdk_version(sdk).unwrap_or_else(|_| min.clone());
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
    if libs {
        if env.cxx {
            out.push("-lc++".into());
        }
        out.push("-lSystem".into());
    }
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
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
        };
        let out = lld_args(
            &env,
            &s(&[
                "-m64",
                "-pipe",
                "-g3",
                "-w",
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
        let out = lld_args(&env, &s(&["-shared", "x.o", "-nodefaultlibs"])).unwrap();
        assert!(
            !out.iter()
                .any(|a| a.contains("Scrt1") || a.contains("dynamic-linker"))
        );
        // Without rustc behind it, a link gets gcc's defaults, as CMake's
        // compiler check expects; -nostartfiles drops only the crt objects.
        let out = lld_args(&env, &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"/sr/Scrt1.o".into()) && out.contains(&"-lc".into()));
        assert!(out.iter().position(|a| a == "x.o") < out.iter().position(|a| a == "-lc"));
        let out = lld_args(&env, &s(&["-nostartfiles", "-latomic", "x.o"])).unwrap();
        assert!(!out.iter().any(|a| a.contains("crt")) && out.contains(&"-lc".into()));
        assert!(!out.contains(&"-latomic".into()));
        // musl's libc.a holds libm, and rustup ships no libm.a.
        let musl = Target::parse("aarch64-unknown-linux-musl").unwrap();
        let env = LinkEnv {
            target: &musl,
            sysroot: None,
            ..env
        };
        let out = lld_args(&env, &s(&["x.o", "-lm", "-latomic", "-lz"])).unwrap();
        assert!(
            !out.contains(&"-lm".into())
                && !out.contains(&"-latomic".into())
                && out.contains(&"-lz".into())
        );
    }

    fn env_for(t: &Target) -> LinkEnv<'_> {
        LinkEnv {
            target: t,
            sysroot: Some(Path::new("/sr")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![PathBuf::from("/gen")],
            cxx: false,
        }
    }

    #[test]
    fn darwin_keeps_framework_pairs() {
        let t = Target::parse("aarch64-apple-darwin").unwrap();
        let args = s(&[
            "x.o",
            "-framework",
            "Security",
            "-l",
            "System",
            "-fstack-protector",
            "-o",
            "out",
        ]);
        let out = lld_args(&env_for(&t), &args).unwrap();
        let i = out.iter().position(|a| a == "-framework").unwrap();
        assert_eq!(out[i + 1], "Security");
        assert!(out.contains(&"-lSystem".into()));
        assert!(!out.contains(&"-l".into()));
        assert!(!out.contains(&"-fstack-protector".into()));
    }

    #[test]
    fn gnullvm_links_like_llvm_mingw() {
        let t = Target::parse("x86_64-pc-windows-gnullvm").unwrap();
        // rustc's line: its own libraries, then -nolibc and the unwinder.
        let rustc = s(&[
            "x.o",
            "-lkernel32",
            "-static-libgcc",
            "--unwindlib=libunwind",
            "-nolibc",
            "-w",
            "-o",
            "x.exe",
        ]);
        let out = lld_args(&env_for(&t), &rustc).unwrap();
        for dropped in ["-static-libgcc", "--unwindlib=libunwind", "-nolibc", "-w"] {
            assert!(!out.contains(&dropped.into()), "{dropped} reached lld");
        }
        assert_eq!(out.last().unwrap(), "-lunwind");
        assert!(!out.iter().any(|a| a == "-lgcc" || a == "-lmingw32"));
        // Generated import libraries are searched after everything else.
        let late = out.iter().position(|a| a == "-L/gen").unwrap();
        assert!(out.iter().position(|a| a == "-L/sr").unwrap() < late);
        // A plain `cc x.c -o x.exe` gets llvm-mingw's defaults, not libgcc.
        let out = lld_args(&env_for(&t), &s(&["x.o", "-o", "x.exe"])).unwrap();
        assert!(out.contains(&"-lunwind".into()) && out.contains(&"-lmsvcrt".into()));
        assert!(!out.contains(&"-lgcc".into()));
        // windows-gnu keeps its libgcc-based defaults.
        let gnu = Target::parse("x86_64-pc-windows-gnu").unwrap();
        let out = lld_args(&env_for(&gnu), &s(&["x.o", "-w", "-o", "x.exe"])).unwrap();
        assert!(out.contains(&"-lgcc".into()) && !out.contains(&"-w".into()));
    }

    #[test]
    fn finds_libraries_no_search_dir_has() {
        let dir = std::env::temp_dir().join(format!("cp-missing-libs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["libkernel32.a", "libfoo.dll.a", "bar.lib"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let d = dir.display().to_string();
        let args = s(&[
            "-L",
            &d,
            "-lkernel32",
            "-lfoo",
            "-l",
            "bar",
            "-ladvapi32",
            "-l:x.a",
            "-ladvapi32",
        ]);
        assert_eq!(missing_libs(&args), ["advapi32"]);
        assert_eq!(missing_libs(&s(&["-lbar"])), ["bar"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bsd_and_wasi_link_lines() {
        let fbsd = Target::parse("x86_64-unknown-freebsd.14").unwrap();
        let out = lld_args(&env_for(&fbsd), &s(&["x.o", "-lkvm", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/libexec/ld-elf.so.1".into()));
        assert!(out.contains(&"/sr/Scrt1.o".into()) && out.contains(&"-lc".into()));
        assert!(!out.contains(&"-lkvm".into()));

        let nbsd = Target::parse("x86_64-unknown-netbsd.10.1").unwrap();
        let sr = std::env::temp_dir().join(format!("cp-nbsd-link-{}", std::process::id()));
        std::fs::create_dir_all(&sr).unwrap();
        std::fs::write(sr.join("crtendS.o"), "").unwrap();
        let mut nbsd_env = env_for(&nbsd);
        nbsd_env.sysroot = Some(&sr);
        let out = lld_args(&nbsd_env, &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/usr/libexec/ld.elf_so".into()));
        assert_eq!(out.last().unwrap(), &path(sr.join("crtendS.o")));
        std::fs::remove_dir_all(&sr).unwrap();

        let wasi = Target::parse("wasm32-wasip1").unwrap();
        let out = lld_args(&env_for(&wasi), &s(&["x.o", "-o", "out.wasm"])).unwrap();
        assert_eq!(&out[..2], &s(&["-flavor", "wasm"]));
        assert!(out.contains(&"/rust/lib/self-contained/crt1-command.o".into()));
        assert!(out.contains(&"-lc".into()));
        let out = lld_args(
            &env_for(&wasi),
            &s(&["-nostartfiles", "-nodefaultlibs", "x.o", "-o", "out.wasm"]),
        )
        .unwrap();
        assert!(!out.iter().any(|a| a.contains("crt1-command.o")));
        assert!(!out.contains(&"-lc".into()));
    }
}
