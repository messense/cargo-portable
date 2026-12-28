//! Translate the gcc-style link line rustc (or a build script) passes to `cc`
//! into a `rust-lld` command for ELF, Mach-O or MinGW COFF.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::{Libc, Target, target::DefaultLinker};

mod android;
mod args;
pub(crate) mod darwin;
mod elf;
mod mingw;
mod mold;
mod msvc;
mod plan;
mod raw;
mod stubs;
mod wasi;

use args::{LinkArg, LinkArgs, option_values};

pub(crate) use args::{
    link_operands, linker_flags, options, requested_libraries, takes_link_value, takes_target_value,
};
pub use mingw::missing_libs;
pub(crate) use mold::mold_command;
pub use msvc::{msvc_libpaths, msvc_static_crt};
pub use raw::run_ld_cli;

/// What the link driver knows beyond the command line.
pub struct LinkEnv<'a> {
    pub target: &'a Target,
    pub android_runtime: Option<&'a Path>,
    pub sysroot: Option<&'a Path>,
    /// A macOS SDK the user chose with `SDKROOT`, which wins over the
    /// generated one (and over the `-isysroot` rustc passes on macOS).
    pub sdkroot: Option<&'a Path>,
    /// rustup's library directory for the target: `compiler_builtins` and
    /// the `self-contained` crt objects.
    pub rust_libdir: &'a Path,
    /// `-L` directories searched before the caller's, such as the cached libc++.
    pub extra_lib_dirs: Vec<PathBuf>,
    /// `-L` directories searched last: a fallback libatomic, and MinGW import
    /// libraries generated for libraries the link names but rust-mingw lacks.
    pub late_lib_dirs: Vec<PathBuf>,
    /// Invoked as `c++`, so include the selected C++ runtime by default.
    pub cxx: bool,
    pub libstdcxx: Option<&'a Path>,
}

/// Whether to add the startup files and the default libraries, as gcc does
/// unless told otherwise. rustc always passes `-nodefaultlibs`, and
/// `-nostartfiles` when it adds crt objects itself.
pub(crate) fn defaults(args: &[String]) -> (bool, bool) {
    let has = |f: &str| args::driver_flags(args).any(|a| a == f);
    let nostdlib = has("-nostdlib");
    (
        !nostdlib && !has("-nostartfiles"),
        !nostdlib && !has("-nodefaultlibs"),
    )
}

pub(crate) fn is_compiler_builtins(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("libcompiler_builtins-") && n.ends_with(".rlib"))
}

/// Rust's `compiler_builtins`, which stands in for libgcc: the helpers
/// clang-built code calls, such as `__udivti3`.
fn compiler_builtins(env: &LinkEnv) -> Vec<String> {
    let runtime = env.sysroot.filter(|_| env.target.libc != Libc::Wasi);
    compiler_builtins_in(env.rust_libdir, runtime)
}

fn compiler_builtins_in(rust_libdir: &Path, runtime: Option<&Path>) -> Vec<String> {
    let mut libs = Vec::new();
    let Ok(entries) = std::fs::read_dir(rust_libdir) else {
        return libs;
    };
    if let Some(archive) = entries
        .flatten()
        .map(|e| e.path())
        .find(|p| is_compiler_builtins(p))
    {
        libs.push(path(archive));
        // Only default-library C links reach here (not -nodefaultlibs or -nolibc).
        // Search after user libraries so an actual Rust personality wins.
        if let Some(dir) = runtime {
            libs.push(path(dir.join("libportable_personality.a")));
        }
    }
    libs
}

fn path(p: PathBuf) -> String {
    p.display().to_string()
}

/// Expand `@file` response files (gcc quoting: whitespace separates
/// arguments, backslash escapes, single and double quotes group).
pub fn expand_response_files(args: Vec<OsString>) -> Result<Vec<String>> {
    expand_files(args, false, false)
}

pub(crate) fn expand_args(args: Vec<OsString>, darwin: bool) -> Result<Vec<String>> {
    expand_files(args, darwin, true)
}

/// Expand only existing `@file` response files in already-decoded linker arguments,
/// leaving literal `@rpath` or non-existent `@` tokens untouched for `ld64`.
pub(super) fn expand_existing_response_files(args: Vec<String>) -> Result<Vec<String>> {
    if !args.iter().any(|arg| arg.starts_with('@')) {
        return Ok(args);
    }
    let mut out = Vec::with_capacity(args.len());
    for arg in args {
        expand_token(arg, ResponseMode::ExistingOnly, 0, &mut out)?;
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum ResponseMode {
    Driver { darwin: bool },
    ExistingOnly,
}

fn expand_token(a: String, mode: ResponseMode, depth: usize, out: &mut Vec<String>) -> Result<()> {
    if let Some(file) = a.strip_prefix('@') {
        let should_expand = match mode {
            ResponseMode::Driver { darwin } => {
                // Only the Darwin driver accepts dyld paths in place of @files.
                let dyld = darwin
                    && matches!(
                        file.split('/').next(),
                        Some("rpath" | "loader_path" | "executable_path")
                    );
                !dyld || Path::new(file).try_exists()?
            }
            // Process substitution (e.g. @/dev/fd/63) is a pipe, while overlong
            // @loader_path/... strings must fall back to literal arguments.
            ResponseMode::ExistingOnly => Path::new(file).exists(),
        };
        if should_expand {
            anyhow::ensure!(depth < 32, "too many nested response files");
            for arg in read_response(file)? {
                expand_token(arg, mode, depth + 1, out)?;
            }
            return Ok(());
        }
    }
    out.push(a);
    Ok(())
}

fn expand_files(args: Vec<OsString>, darwin: bool, nested: bool) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for a in args {
        let a = a
            .into_string()
            .map_err(|a| anyhow::anyhow!("non-UTF-8 argument {a:?}"))?;
        if !nested && let Some(file) = a.strip_prefix('@') {
            out.extend(read_response(file)?);
        } else {
            expand_token(a, ResponseMode::Driver { darwin }, 0, &mut out)?;
        }
    }
    Ok(out)
}

fn read_response(file: &str) -> Result<Vec<String>> {
    Ok(split_gcc(&response_text(file)?))
}

pub(crate) fn response_text(file: &str) -> Result<String> {
    let bytes =
        std::fs::read(file).with_context(|| format!("failed to read response file {file}"))?;
    // LLVM accepts UTF-8 and BOM-marked UTF-16 in either byte order.
    let text = match bytes.as_slice() {
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => {
            let (pairs, tail) = bytes[2..].as_chunks::<2>();
            anyhow::ensure!(tail.is_empty(), "truncated UTF-16 response file {file}");
            let decode = if bytes[0] == 0xff {
                u16::from_le_bytes
            } else {
                u16::from_be_bytes
            };
            String::from_utf16(&pairs.iter().copied().map(decode).collect::<Vec<_>>())?
        }
        _ => String::from_utf8(bytes)?,
    };
    Ok(text)
}

fn split_gcc(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut has) = (Vec::new(), String::new(), false);
    let mut quote: Option<char> = None;
    let mut chars = s.strip_prefix('\u{feff}').unwrap_or(s).chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', _) => {
                cur.push(chars.next().unwrap_or('\\'));
                has = true;
            }
            (q @ ('"' | '\''), None) => {
                quote = Some(q);
                has = true;
            }
            (q, Some(open)) if q == open => quote = None,
            (' ' | '\t' | '\r' | '\n', None) => {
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

pub(crate) fn selects_linker(a: &str) -> bool {
    a.starts_with("-fuse-ld=") || a.starts_with("--ld-path=")
}

/// The driver acts on these during linking, but neither clang -c nor ld needs them.
pub(crate) fn suppresses_link_defaults(a: &str) -> bool {
    matches!(
        a,
        "-nodefaultlibs" | "-nostartfiles" | "-nostdlib" | "-nostdlib++"
    )
}

/// Flags a compiler driver accepts that mean nothing to the linker.
fn is_driver_only(a: &str) -> bool {
    matches!(
        a,
        "-pthread"
            | "-pipe"
            | "-w"
            | "-pedantic"
            | "-nolibc"
            | "-static-libgcc"
            | "-static-libstdc++"
            | "-fno-use-linker-plugin"
    ) || crate::cc::is_compile_only_flag(a)
        || selects_linker(a)
        || suppresses_link_defaults(a)
        || a.starts_with("--unwindlib=")
        || a.starts_with("--rtlib=")
        || a.starts_with("-B")
        // Code generation and debug info (-m64, -march=, -g3, ...), which
        // build systems pass to links too. MinGW's -mwindows and -mconsole
        // pick the subsystem, so gnu_common translates them first.
        || a.starts_with("-m")
        || a.starts_with("-g")
        || a.starts_with("-O")
        || (a.starts_with("-f") && a != "-flavor" && a != "-framework")
        || a.starts_with("-W")
        || a.starts_with("-std=")
        || a.starts_with("-stdlib=")
        || a.starts_with("-D")
        || a.starts_with("-U")
        || a.starts_with("-I")
}

/// Forward wasm-ld inputs without adding a runtime or a library search path.
pub(crate) fn wasm_inputs(args: &[String]) -> Vec<String> {
    let mut inputs = Vec::new();
    let mut it = LinkArgs::new(args);
    while let Some(arg) = it.next() {
        match arg {
            LinkArg::Driver(a) if a != "-l" && takes_link_value(a) => {
                inputs.push(a.into());
                inputs.extend(it.value().map(String::from));
            }
            LinkArg::Driver("-shared" | "-pie" | "-no-pie" | "-rdynamic") => (),
            LinkArg::Driver(a) if is_driver_only(a) => (),
            LinkArg::Driver(a) | LinkArg::Linker(a) => inputs.push(a.into()),
        }
    }
    inputs
}

/// The program that performs a link.
#[derive(Debug, PartialEq)]
pub enum Linker<'a> {
    RustLld,
    /// mold, run as this name on `PATH` or path.
    Mold(&'a str),
    /// wild, run as this name on `PATH` or path, with its GNU ld emulation.
    Wild(&'a str, &'static str),
    /// GNU ld (BFD), run as this name/path (or auto-discovered when `None`),
    /// with its GNU ld emulation.
    Bfd(Option<&'a str>, &'static str),
}

/// rustup's 32-bit PowerPC runtime uses BSS-PLT calls. The secure PLT stubs
/// in position-independent links then load the wrong address before main (#71).
pub(crate) fn powerpc_profiler<'a>(target: &Target, args: &'a [String]) -> Option<&'a str> {
    if !cross_sysroot::profiler::replaces_rustup(target) || is_relocatable(args) {
        return None;
    }
    let pic = LinkArgs::new(args)
        .filter_map(|arg| match arg.as_str() {
            "-pie" | "--pie" | "-static-pie" | "-shared" => Some(true),
            "-no-pie" | "--no-pie" | "-static" => Some(false),
            _ => None,
        })
        .last();
    if pic == Some(false) {
        return None;
    }
    // rustc copies the archive to a temporary directory for LTO, keeping
    // the hashed filename. Our own runtime has no hash.
    args.iter().find_map(|arg| {
        if arg.starts_with('-') {
            return None;
        }
        let name = Path::new(arg).file_name()?.to_str()?;
        (name.starts_with("libprofiler_builtins-") && name.ends_with(".rlib")).then_some(name)
    })
}

/// The linker a link uses, and a note when the link asked for one it cannot
/// use. As with gcc and clang, the last `-fuse-ld=` wins, so a user's
/// `-Clink-arg=-fuse-ld=mold` overrides the `-fuse-ld=lld` rustc passes.
/// As with clang, the last `--ld-path=` takes precedence over any
/// `-fuse-ld=`. macOS uses ld64.mold and x64 MSVC uses mold-link. Linux also supports wild,
/// but only on the architectures it links correctly
/// (on powerpc64le it writes binaries that crash). PowerPC64 ELFv1 and SPARC64
/// targets require mold; 32-bit SPARC Linux requires GNU ld.
pub fn select_linker<'a>(target: &Target, args: &'a [String]) -> (Linker<'a>, Option<String>) {
    let default = match target.default_linker() {
        DefaultLinker::Mold => Linker::Mold("mold"),
        DefaultLinker::Bfd(emulation) => Linker::Bfd(None, emulation),
        DefaultLinker::RustLld => Linker::RustLld,
    };
    let last = |prefix: &str| {
        args::driver_flags(args)
            .filter_map(|a| a.strip_prefix(prefix))
            .last()
    };
    let Some((flag, requested)) = last("--ld-path=")
        .map(|r| ("--ld-path", r))
        .or_else(|| last("-fuse-ld=").map(|r| ("-fuse-ld", r)))
    else {
        return (default, None);
    };
    let basename = requested.rsplit(['/', '\\']).next().unwrap_or(requested);
    let lowercase = crate::strip_exe(basename).to_ascii_lowercase();
    let name = lowercase.as_str();
    let name = name.strip_prefix("ld.").unwrap_or(name);
    // rustc adds -fuse-ld=lld by default, even for targets lld cannot link.
    if matches!(name, "lld" | "rust-lld" | "lld-link") {
        return (default, None);
    }
    if matches!(default, Linker::Mold(_)) {
        if name == "mold" {
            return (Linker::Mold(requested), None);
        }
        return (
            default,
            Some(format!(
                "{} requires mold; ignoring {flag}={requested}",
                target.triple
            )),
        );
    }
    if let Linker::Bfd(_, emulation) = default {
        if flag == "-fuse-ld" && requested == "bfd" {
            return (default, None);
        }
        if !matches!(name, "mold" | "wild" | "gold")
            && (flag == "--ld-path"
                || requested.contains(['/', '\\'])
                || name == "bfd"
                || name == "ld"
                || name.ends_with("-ld"))
        {
            return (Linker::Bfd(Some(requested), emulation), None);
        }
        return (
            default,
            Some(format!(
                "{} requires GNU ld ({emulation}); ignoring {flag}={requested}",
                target.triple
            )),
        );
    }
    let linux = matches!(target.libc, Libc::Glibc(_) | Libc::Musl) && !target.is_hurd();
    let fallback = |why: String| {
        (
            Linker::RustLld,
            Some(format!("{why}; linking with rust-lld")),
        )
    };
    match name {
        "mold" | "mold-link" if target.libc == Libc::Msvc && target.arch() == "x86_64" => {
            (Linker::Mold(requested), None)
        }
        "mold" | "ld64.mold"
            if target.libc == Libc::Darwin && matches!(target.arch(), "aarch64" | "x86_64") =>
        {
            if darwin::plugin_lto(args) {
                return fallback("macOS linker-plugin LTO requires rust-lld".into());
            }
            (Linker::Mold(requested), None)
        }
        "mold-link" | "mold" if !linux => fallback(format!("{name} is not supported for {target}")),
        "wild" if !linux => fallback("wild is used only for Linux targets".into()),
        "mold" if powerpc_profiler(target, args).is_some() => {
            fallback("the PowerPC profile runtime requires --remap-inputs".into())
        }
        "mold" => (Linker::Mold(requested), None),
        "wild" => {
            let Some(emulation) = raw::elf_emulation(target).filter(|_| {
                target.is_64_bit()
                    && matches!(
                        target.arch(),
                        "x86_64" | "aarch64" | "riscv64" | "riscv64gc" | "loongarch64"
                    )
            }) else {
                return fallback(format!("wild does not support {}", target.arch()));
            };
            (Linker::Wild(requested, emulation), None)
        }
        _ => fallback(format!(
            "{flag}={requested} is not supported (use mold, wild, or lld)"
        )),
    }
}

/// Generic gcc → GNU ld translation shared by ELF and MinGW.
fn gnu_common(args: &[String], out: &mut Vec<String>) -> (bool, bool) {
    let (mut shared, mut is_static) = (false, false);
    let mut it = LinkArgs::new(args);
    while let Some(arg) = it.next() {
        let a = match arg {
            LinkArg::Driver(a) => a,
            LinkArg::Linker(a) => {
                out.push(a.into());
                continue;
            }
        };
        // Like args::options, let a library name arrive via -Wl or -Xlinker.
        if a != "-l" && takes_link_value(a) {
            out.push(a.into());
            out.extend(it.value().map(String::from));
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

pub(crate) fn relocatable_flag(arg: &str) -> bool {
    matches!(arg, "-r" | "--relocatable")
}

pub(crate) fn is_relocatable(user: &[String]) -> bool {
    args::options(user).any(|(flag, _)| relocatable_flag(flag))
}

/// Explicit scripts, forwarded response files and unrecognized positional
/// inputs can introduce library requests that aren't visible to the driver.
pub(crate) fn needs_library_search(args: &[String]) -> bool {
    requested_libraries(args).next().is_some() || has_opaque_inputs(args)
}

pub(crate) fn is_script_or_response_option(arg: &str, value: Option<&str>) -> bool {
    arg.starts_with("-T")
        || matches!(
            arg.split('=').next(),
            Some("-script" | "--script" | "-default-script" | "--default-script")
        )
        || arg.starts_with('@')
        || value.is_some_and(|v| v.starts_with('@'))
}

pub(crate) fn has_opaque_inputs(args: &[String]) -> bool {
    args::options(args).any(|(arg, value)| {
        is_script_or_response_option(arg, value)
            || (!arg.starts_with('-')
                && !matches!(
                    Path::new(arg).extension().and_then(|ext| ext.to_str()),
                    Some("o" | "obj" | "bc" | "rlib")
                ))
    })
}

fn has_dynamic_linker(user: &[String]) -> bool {
    linker_flags(user).any(|a| {
        matches!(
            a,
            "--dynamic-linker" | "-dynamic-linker" | "--no-dynamic-linker"
        ) || a.starts_with("--dynamic-linker=")
            || a.starts_with("-dynamic-linker=")
            || a.starts_with("-I")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lld_args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
        let (linker, _) = select_linker(env.target, args);
        Ok(linker.plan(env, args)?.args().map(String::from).collect())
    }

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
    fn msvc_gnu_link_lines_become_lld_link_options() {
        let target = Target::parse("aarch64-pc-windows-msvc").unwrap();
        let env = LinkEnv {
            target: &target,
            android_runtime: None,
            sysroot: Some(Path::new("/sdk")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
            libstdcxx: None,
        };
        // CMake's link line for Windows clang.
        let cmake = s(&[
            "-fuse-ld=lld-link",
            "-nostartfiles",
            "-nostdlib",
            "-O2",
            "main.obj",
            "-o",
            "app.exe",
            "-Xlinker",
            "/MANIFEST:EMBED",
            "-Wl,/subsystem:console,/version:0.0",
            "-L",
            "dep",
            "-lkernel32",
            "-l",
            "util.lib",
            "libz.a",
        ]);
        assert_eq!(
            lld_args(&env, &cmake).unwrap()[5..],
            s(&[
                "main.obj",
                "/out:app.exe",
                "/MANIFEST:EMBED",
                "/subsystem:console",
                "/version:0.0",
                "/libpath:dep",
                "kernel32.lib",
                "util.lib",
                "libz.a",
                "/libpath:/sdk/crt/lib/aarch64",
                "/libpath:/sdk/sdk/lib/um/aarch64",
                "/libpath:/sdk/sdk/lib/ucrt/aarch64",
            ])
        );
        // `cc x.o -o x.exe` gets clang's default libraries, for the runtime
        // the compile chose.
        let onestep = lld_args(&env, &s(&["x.o", "-shared", "-o", "x.dll"])).unwrap();
        assert!(onestep.ends_with(&s(&["/defaultlib:msvcrt", "/defaultlib:oldnames"])));
        assert!(onestep.contains(&"/dll".into()));
        let debug = lld_args(&env, &s(&["-g", "-e", "start", "x.o"])).unwrap();
        assert!(debug.contains(&"/debug".into()));
        assert!(debug.contains(&"/entry:start".into()));
        assert!(!debug.contains(&"start".into()));
        let grouped = lld_args(
            &env,
            &s(&[
                "-u",
                "anchor",
                "-arch",
                "arm64",
                "-sectcreate",
                "a",
                "b",
                "c",
                "x.o",
            ]),
        )
        .unwrap();
        assert!(grouped.contains(&"/include:anchor".into()));
        assert!(grouped.contains(&"x.o".into()));
        assert!(
            !grouped
                .iter()
                .any(|s| matches!(s.as_str(), "anchor" | "arm64" | "a" | "b" | "c"))
        );
        assert!(lld_args(&env, &s(&["x.o", "-u"])).is_err());
        assert!(
            !lld_args(&env, &s(&["-g", "-g0", "x.o"]))
                .unwrap()
                .contains(&"/debug".into())
        );
        let static_crt = lld_args(&env, &s(&["x.o", "-fms-runtime-lib=static", "-o", "x.exe"]));
        assert!(static_crt.unwrap().contains(&"/defaultlib:libcmt".into()));
    }

    #[test]
    fn fuse_ld_picks_mold_or_wild_only_where_they_work() {
        let pick = |spec: &str, args: &[&str]| {
            let t = Target::parse(spec).unwrap();
            let args = s(args);
            let (linker, note) = select_linker(&t, &args);
            (format!("{linker:?}"), note.is_some())
        };
        let lld = ("RustLld".to_string(), false);
        let x86 = "x86_64-unknown-linux-gnu.2.17";
        assert_eq!(pick(x86, &["x.o"]), lld);
        assert_eq!(
            pick(x86, &["-o", "-fuse-ld=wild", "-Xlinker", "--ld-path=mold"]),
            lld
        );
        let mut user = vec![];
        gnu_common(&s(&["x.o", "-o", "-fuse-ld=wild"]), &mut user);
        assert_eq!(user, s(&["x.o", "-o", "-fuse-ld=wild"]));
        assert_eq!(pick(x86, &[r"--ld-path=C:\Bin\Rust-LLD.EXE"]), lld);
        assert_eq!(
            pick(x86, &["--ld-path=/Bin/LD.Mold.exe"]),
            (r#"Mold("/Bin/LD.Mold.exe")"#.into(), false)
        );
        for spec in [
            "powerpc64-unknown-linux-gnu",
            "sparc64-unknown-linux-gnu",
            "sparc64-unknown-netbsd",
            "sparc64-unknown-openbsd",
            "sparcv9-sun-solaris",
        ] {
            let mold = (r#"Mold("mold")"#.to_string(), false);
            assert_eq!(pick(spec, &[]), mold);
            assert_eq!(pick(spec, &["-fuse-ld=lld"]), mold);
            assert_eq!(pick(spec, &["-fuse-ld=wild"]), (mold.0, true));
            assert_eq!(
                pick(spec, &["--ld-path=/opt/mold"]),
                (r#"Mold("/opt/mold")"#.into(), false)
            );
        }
        let bfd = (r#"Bfd(None, "elf32_sparc")"#.to_string(), false);
        assert_eq!(pick("sparc-unknown-linux-gnu", &[]), bfd);
        assert_eq!(pick("sparc-unknown-linux-gnu", &["-fuse-ld=lld"]), bfd);
        assert_eq!(pick("sparc-unknown-linux-gnu", &["-fuse-ld=bfd"]), bfd);
        assert_eq!(
            pick(
                "sparc-unknown-linux-gnu",
                &["-fuse-ld=bfd", "--ld-path=ld.bfd"]
            ),
            (r#"Bfd(Some("ld.bfd"), "elf32_sparc")"#.into(), false)
        );
        assert_eq!(
            pick(
                "sparc-unknown-linux-gnu",
                &["-fuse-ld=sparc64-linux-gnu-ld"]
            ),
            (
                r#"Bfd(Some("sparc64-linux-gnu-ld"), "elf32_sparc")"#.into(),
                false
            )
        );
        assert_eq!(
            pick("sparc-unknown-linux-gnu", &["--ld-path=/opt/ld"]),
            (r#"Bfd(Some("/opt/ld"), "elf32_sparc")"#.into(), false)
        );
        assert_eq!(
            pick("sparc-unknown-linux-gnu", &["-fuse-ld=mold"]),
            (bfd.0.clone(), true)
        );
        assert_eq!(
            pick("sparc-unknown-linux-gnu", &["-fuse-ld=wild"]),
            (bfd.0, true)
        );
        assert_eq!(pick("powerpc64-unknown-linux-musl", &[]), lld);
        assert_eq!(pick("powerpc64le-unknown-linux-gnu", &[]), lld);
        // rustc passes -fuse-ld=lld first; the user's link-arg comes later.
        assert_eq!(
            pick(x86, &["-fuse-ld=lld", "x.o", "-fuse-ld=mold"]),
            (r#"Mold("mold")"#.into(), false)
        );
        assert_eq!(pick(x86, &["-fuse-ld=mold", "-fuse-ld=lld"]), lld);
        assert_eq!(
            pick("aarch64-unknown-linux-musl", &["-fuse-ld=/opt/bin/ld.mold"]),
            (r#"Mold("/opt/bin/ld.mold")"#.into(), false)
        );
        assert_eq!(
            pick("riscv64gc-unknown-linux-gnu", &["-fuse-ld=wild"]),
            (r#"Wild("wild", "elf64lriscv")"#.into(), false)
        );
        let unsupported = ("RustLld".to_string(), true);
        let runtime = "/tmp/rustcLTO/libprofiler_builtins-1234.rlib";
        assert_eq!(
            pick(
                "powerpc-unknown-linux-gnu",
                &["-fuse-ld=mold", "-pie", runtime]
            ),
            unsupported
        );
        assert_eq!(
            pick(
                "powerpc-unknown-linux-gnu",
                &["-fuse-ld=mold", "-no-pie", runtime]
            ),
            (r#"Mold("mold")"#.into(), false)
        );
        // wild links powerpc64le binaries that crash, and rejects armv7.
        assert_eq!(
            pick("powerpc64le-unknown-linux-gnu", &["-fuse-ld=wild"]),
            unsupported
        );
        assert_eq!(
            pick("armv7-unknown-linux-gnueabihf", &["-fuse-ld=wild"]),
            unsupported
        );
        assert_eq!(
            pick("x86_64-unknown-freebsd", &["-fuse-ld=mold"]),
            unsupported
        );
        for mac in ["aarch64-apple-darwin", "x86_64-apple-darwin.12.0"] {
            assert_eq!(pick(mac, &[]), lld);
            assert_eq!(
                pick(mac, &["-fuse-ld=lld", "-fuse-ld=mold"]),
                (r#"Mold("mold")"#.into(), false)
            );
            assert_eq!(
                pick(mac, &["--ld-path=/my bin/ld64.mold", "-fuse-ld=lld"]),
                (r#"Mold("/my bin/ld64.mold")"#.into(), false)
            );
            assert_eq!(pick(mac, &["-fuse-ld=wild"]), unsupported);
            assert_eq!(
                pick(mac, &["-fuse-ld=mold", "-Wl,-plugin-opt=O2"]),
                unsupported
            );
        }
        assert_eq!(pick(x86, &["-fuse-ld=ld64.mold"]), unsupported);
        let msvc = "x86_64-pc-windows-msvc";
        assert_eq!(pick(msvc, &[]), lld);
        assert_eq!(pick(msvc, &["-fuse-ld=mold", "-fuse-ld=lld"]), lld);
        assert_eq!(
            pick(msvc, &["--ld-path=/my bin/mold-link.exe", "-fuse-ld=lld"]),
            (r#"Mold("/my bin/mold-link.exe")"#.into(), false)
        );
        for triple in [
            "i686-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
            "arm64ec-pc-windows-msvc",
            "x86_64-pc-windows-gnu",
            "x86_64-pc-windows-gnullvm",
        ] {
            assert_eq!(pick(triple, &["-fuse-ld=mold"]), unsupported);
            assert_eq!(pick(triple, &["--ld-path=mold-link.exe"]), unsupported);
        }
        assert_eq!(pick(x86, &["-fuse-ld=gold"]), unsupported);
        // clang's --ld-path= wins over -fuse-ld= wherever it appears.
        assert_eq!(
            pick(x86, &["--ld-path=/usr/bin/mold", "-fuse-ld=lld"]),
            (r#"Mold("/usr/bin/mold")"#.into(), false)
        );
        assert_eq!(
            pick(x86, &["-fuse-ld=mold", "--ld-path=/usr/bin/ld.lld"]),
            lld
        );
    }

    #[test]
    fn missing_response_files_are_not_literal_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let missing = format!("@{}", temp.path().join("missing.rsp").display());
        assert!(expand_response_files(vec![missing.clone().into()]).is_err());
        assert!(expand_args(vec![missing.into()], true).is_err());
        assert!(expand_response_files(vec!["@rpath/missing.dylib".into()]).is_err());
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
            android_runtime: None,
            sysroot: Some(Path::new("/sr")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
            libstdcxx: None,
        };
        let out = lld_args(
            &env,
            &s(&[
                "-m64",
                "-pipe",
                "-g3",
                "-w",
                "x.o",
                "-Lnative",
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
                "/sr/lld/crtbeginS.o",
                "--build-id=sha1",
                "--eh-frame-hdr",
                "x.o",
                "-Lnative",
                "--as-needed",
                "-z",
                "noexecstack",
                "-lc",
                "-pie",
                "-o",
                "out",
                "-L/sr",
                "/sr/lld/crtendS.o"
            ])
        );
        let out = lld_args(&env, &s(&["x.o", "-fuse-ld=mold", "-nodefaultlibs"])).unwrap();
        assert!(out.contains(&"/sr/crtbeginS.o".into()));
        assert!(!out.iter().any(|a| a.contains("crtendS")));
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
        let out = lld_args(&env, &s(&["-nostartfiles", "x.o"])).unwrap();
        assert!(!out.iter().any(|a| a.contains("crt")) && out.contains(&"-lc".into()));
    }

    fn env_for(t: &Target) -> LinkEnv<'_> {
        LinkEnv {
            target: t,
            android_runtime: Some(Path::new("/android-runtime")),
            sysroot: Some(Path::new("/sr")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![PathBuf::from("/gen")],
            cxx: false,
            libstdcxx: None,
        }
    }

    #[test]
    fn ohos_links_dynamic_executables_and_shared_libraries() {
        for (arch, loader) in [
            ("armv7", "arm"),
            ("aarch64", "aarch64"),
            ("x86_64", "x86_64"),
            ("loongarch64", "loongarch64"),
        ] {
            let target = Target::parse(&format!("{arch}-unknown-linux-ohos")).unwrap();
            let env = env_for(&target);
            let exe = lld_args(&env, &s(&["main.o"])).unwrap();
            assert!(exe.contains(&format!("--dynamic-linker=/lib/ld-musl-{loader}.so.1")));
            assert!(exe.contains(&"-pie".into()));
            assert!(exe.contains(&"-lunwind".into()) && exe.contains(&"-lc".into()));
            assert_eq!(
                exe.contains(&"--no-rosegment".into()),
                arch == "loongarch64"
            );
            assert!(exe.iter().any(|arg| arg.ends_with("Scrt1.o")));
            let so = lld_args(&env, &s(&["-shared", "-nodefaultlibs", "lib.o"])).unwrap();
            assert!(
                !so.iter()
                    .any(|a| a.contains("dynamic-linker") || a.ends_with("Scrt1.o") || a == "-lc")
            );
            let partial = lld_args(&env, &s(&["-r", "lib.o"])).unwrap();
            assert!(
                !partial
                    .iter()
                    .any(|a| a.contains("crt") || a == "-lc" || a == "-pie")
            );
            for flag in ["-static", "-static-pie", "-no-pie", "-Wl,--no-pie"] {
                assert!(lld_args(&env, &s(&[flag, "main.o"])).is_err());
            }
        }
    }

    #[test]
    fn linker_startup_options_stay_outside_response_files() {
        let linux = "x86_64-unknown-linux-gnu";
        for (triple, selector, prefix, posix, windows) in [
            (linux, "lld", &["-flavor", "gnu"][..], true, false),
            (linux, "mold", &[], false, false),
            (linux, "wild", &["-m", "elf_x86_64"], false, false),
            ("x86_64-pc-windows-msvc", "mold", &[], false, true),
            (
                "sparc-unknown-linux-gnu",
                "bfd",
                &["-m", "elf32_sparc", "-nostdlib"],
                false,
                false,
            ),
            (
                "i686-pc-windows-gnu",
                "lld",
                &["-flavor", "gnu", "-m", "i386pe"],
                false,
                cfg!(windows),
            ),
            (
                "aarch64-pc-windows-msvc",
                "lld",
                &["-flavor", "link"],
                false,
                true,
            ),
            (
                "aarch64-apple-darwin",
                "lld",
                &["-flavor", "darwin"],
                false,
                false,
            ),
            ("wasm32-wasip1", "lld", &["-flavor", "wasm"], true, false),
            (
                "aarch64-linux-android.21",
                "lld",
                &["-flavor", "gnu"],
                true,
                false,
            ),
        ] {
            let target = Target::parse(triple).unwrap();
            let args = s(&[&format!("-fuse-ld={selector}"), "first file.o", "second.o"]);
            let (linker, note) = select_linker(&target, &args);
            assert_eq!(note, None);
            let mut plan = linker.plan(&env_for(&target), &args).unwrap();
            assert_eq!(plan.prefix, prefix, "{triple} {selector}");
            assert!(
                !plan
                    .body
                    .iter()
                    .any(|a| matches!(a.as_str(), "-flavor" | "-nostdlib" | "-m"))
            );
            assert!(
                plan.body
                    .windows(2)
                    .any(|w| w == ["first file.o", "second.o"])
            );
            plan.body.push("x".repeat(4096));
            let mut cmd = std::process::Command::new(selector);
            cmd.args(&plan.prefix);
            let rsp = plan.append_body(&mut cmd).unwrap().unwrap();
            let mut expected: Vec<OsString> = prefix.iter().map(OsString::from).collect();
            if posix {
                expected.push("--rsp-quoting=posix".into());
            }
            let mut path = OsString::from("@");
            path.push(rsp.path());
            expected.push(path);
            assert!(cmd.get_args().eq(&expected), "{cmd:?}");
            assert_eq!(
                std::fs::read_to_string(rsp.path()).unwrap(),
                response_file(&plan.body, windows)
            );
        }
    }

    #[test]
    fn response_threshold_counts_prefix_and_utf8_bytes() {
        let target = Target::parse("x86_64-unknown-linux-gnu").unwrap();
        let mut plan = Linker::RustLld
            .plan(&env_for(&target), &s(&["main.o"]))
            .unwrap();
        // 12 bytes for `-flavor gnu `, two for é, one separator.
        plan.body = vec![format!("é{}", "x".repeat(4080))];
        let mut short = std::process::Command::new("rust-lld");
        short.args(&plan.prefix);
        assert!(plan.append_body(&mut short).unwrap().is_none());
        assert!(short.get_args().eq(plan.args()));
        plan.body[0].push('x');
        let mut long = std::process::Command::new("rust-lld");
        long.args(&plan.prefix);
        let rsp = plan.append_body(&mut long).unwrap().unwrap();
        assert_eq!(
            split_gcc(&std::fs::read_to_string(rsp.path()).unwrap()),
            plan.body
        );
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
        let flags = s(&[
            "-ObjC",
            "-filelist",
            "objects.txt",
            "-force_load",
            "plugin.a",
            "-sectcreate",
            "__TEXT",
            "__info",
            "-foo",
        ]);
        let out = lld_args(&env_for(&t), &flags).unwrap();
        assert!(out.windows(flags.len()).any(|w| w == flags));
    }

    #[test]
    fn only_mingw_ignores_known_elf_z_options() {
        let args = s(&[
            "-Wl,-z,nodelete,-z,now,--gc-sections",
            "-Xlinker",
            "-z",
            "-Xlinker",
            "relro",
            "-Wl,-z,unknown",
            "x.o",
            "-Wl,-z",
        ]);
        for triple in [
            "x86_64-pc-windows-gnu",
            "aarch64-pc-windows-gnullvm",
            "x86_64-unknown-linux-gnu",
        ] {
            let t = Target::parse(triple).unwrap();
            let out = lld_args(&env_for(&t), &args).unwrap();
            for opt in ["nodelete", "now", "relro"] {
                assert_eq!(out.iter().any(|a| a == opt), t.libc != Libc::Mingw);
            }
            assert!(out.windows(4).any(|w| w == ["-z", "unknown", "x.o", "-z"]));
            assert!(out.iter().any(|a| a == "--gc-sections"));
        }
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
    fn mingw_crt_objects_from_sysroot_or_self_contained() {
        // rust-std's self-contained layout: no sysroot copies, so both come
        // from <rust libdir>/self-contained, as for x86_64 and gnullvm.
        let crt = |env: &LinkEnv, args: &[&str]| {
            let out = lld_args(env, &s(args)).unwrap();
            let crts: Vec<String> = out
                .iter()
                .filter(|a| a.ends_with("crt2.o"))
                .cloned()
                .collect();
            if let Some(c) = crts.first() {
                // Startup code comes before the user's objects.
                assert!(out.iter().position(|a| a == c) < out.iter().position(|a| a == "x.o"));
            }
            crts
        };
        for triple in [
            "x86_64-pc-windows-gnu",
            "x86_64-pc-windows-gnullvm",
            "aarch64-pc-windows-gnullvm",
        ] {
            let t = Target::parse(triple).unwrap();
            let env = env_for(&t);
            assert_eq!(
                crt(&env, &["x.o", "-o", "x.exe"]),
                ["/rust/lib/self-contained/crt2.o"],
                "{triple}"
            );
            assert_eq!(
                crt(&env, &["-shared", "x.o", "-o", "x.dll"]),
                ["/rust/lib/self-contained/dllcrt2.o"],
                "{triple}"
            );
            assert!(crt(&env, &["-nostartfiles", "x.o", "-o", "x.exe"]).is_empty());
        }

        // The prepared sysroot's copies win (i686-pc-windows-gnu, whose
        // rust-std crt objects are x86_64), each one independently.
        let temp = tempfile::tempdir().unwrap();
        let sr = temp.path();
        std::fs::write(sr.join("crt2.o"), "").unwrap();
        let t = Target::parse("i686-pc-windows-gnu").unwrap();
        let mut env = env_for(&t);
        env.sysroot = Some(sr);
        assert_eq!(
            crt(&env, &["x.o", "-o", "x.exe"]),
            [path(sr.join("crt2.o"))]
        );
        assert_eq!(
            crt(&env, &["-shared", "x.o", "-o", "x.dll"]),
            ["/rust/lib/self-contained/dllcrt2.o"]
        );
        std::fs::write(sr.join("dllcrt2.o"), "").unwrap();
        assert_eq!(
            crt(&env, &["-shared", "x.o", "-o", "x.dll"]),
            [path(sr.join("dllcrt2.o"))]
        );
        assert!(crt(&env, &["-nostdlib", "-shared", "x.o"]).is_empty());
    }

    #[test]
    fn finds_libraries_no_search_dir_has() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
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
    }

    #[test]
    fn haiku_distinguishes_apps_libraries_and_partial_links() {
        let t = Target::parse("x86_64-unknown-haiku").unwrap();
        let sr = tempfile::tempdir().unwrap();
        let mut env = env_for(&t);
        env.sysroot = Some(sr.path());
        let link = |args: &[&str]| lld_args(&env, &s(args)).unwrap();
        assert!(
            !link(&["main.o"])
                .iter()
                .any(|a| a.ends_with("libc_nonshared.a"))
        );
        std::fs::write(sr.path().join("libc_nonshared.a"), []).unwrap();
        let app = link(&["-pie", "main.o", "-nodefaultlibs", "-lroot"]);
        let pos = |name: &str| app.iter().position(|a| a.ends_with(name)).unwrap();
        assert!(pos("-lroot") < pos("libc_nonshared.a"));
        assert!(pos("crtbeginS.o") < pos("start_dyn.o"));
        assert!(pos("init_term_dyn.o") < pos("main.o"));
        assert!(pos("main.o") < pos("crtendS.o"));
        assert!(app.contains(&"_start".into()) && app.contains(&"-shared".into()));
        assert!(pos("-pie") < pos("--no-pie"));
        assert!(!app.iter().any(|a| a.starts_with("--dynamic-linker")));
        assert_eq!(app.iter().filter(|a| *a == "-lroot").count(), 1);
        let lib = link(&["-shared", "lib.o"]);
        assert!(
            !lib.iter()
                .any(|a| a.ends_with("start_dyn.o") || a == "_start")
        );
        assert!(lib.iter().any(|a| a.ends_with("init_term_dyn.o")));
        assert!(lib.contains(&"-lroot".into()));
        let partial = link(&["-r", "a.o"]);
        assert!(
            !partial
                .iter()
                .any(|a| a.ends_with("dyn.o") || a == "-shared" || a == "-lroot")
        );
        assert!(lld_args(&env, &s(&["-static", "a.o"])).is_err());
    }

    #[test]
    fn illumos_link_lines() {
        let t = Target::parse("x86_64-unknown-illumos").unwrap();
        let sr = Path::new("/sr");
        // rustc's executable and cdylib links, abridged.
        let args = s(&[
            "-m64",
            "-std=c99",
            "x.o",
            "-Wl,-z,ignore",
            "-lsocket",
            "-latomic",
            "-lgcc_s",
            "-lc",
            "-lssp",
            "-o",
            "out",
            "-nodefaultlibs",
        ]);
        let out = lld_args(&env_for(&t), &args).unwrap();
        let pos = |a: &str| out.iter().position(|x| x == a).unwrap();
        assert!(pos("--as-needed") < pos("-lsocket") && pos("-lsocket") < pos("-lssp"));
        assert!(!out.iter().any(|a| a == "ignore" || a == "-std=c99"));
        assert!(out.contains(&"--dynamic-linker=/usr/lib/amd64/ld.so.1".into()));
        assert!(
            out.contains(&"--hash-style=sysv".into()) && out.contains(&"--eh-frame-hdr".into())
        );
        assert!(
            !out.iter()
                .any(|a| a == "-pie" || a.starts_with("--build-id"))
        );
        assert_eq!(out[2], path(sr.join("crt1.o")));
        assert!(pos(&path(sr.join("crtbegin.o"))) < pos("x.o"));

        let shared = [&args[..], &s(&["-shared"])].concat();
        let out = lld_args(&env_for(&t), &shared).unwrap();
        assert!(!out.contains(&path(sr.join("crt1.o"))));
        assert!(!out.iter().any(|a| a.starts_with("--dynamic-linker")));
        assert!(out.contains(&path(sr.join("crtbegin.o"))));
        assert!(!out.iter().any(|a| a == "-lm"));

        let out = lld_args(&env_for(&t), &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.ends_with(&s(&[
            "--as-needed",
            "-lm",
            "-lgcc_s",
            "--no-as-needed",
            "-lc"
        ])));
    }

    #[test]
    fn bsd_and_wasi_link_lines() {
        let fbsd = Target::parse("x86_64-unknown-freebsd.14").unwrap();
        let out = lld_args(&env_for(&fbsd), &s(&["x.o", "-lkvm", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/libexec/ld-elf.so.1".into()));
        assert!(out.contains(&"/sr/Scrt1.o".into()) && out.contains(&"-lc".into()));
        assert!(out.contains(&"-lkvm".into()));

        let dfly = Target::parse("x86_64-unknown-dragonfly").unwrap();
        let out = lld_args(&env_for(&dfly), &s(&["x.o", "-pthread"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/usr/libexec/ld-elf.so.2".into()));
        assert!(out.contains(&"-lpthread".into()));
        assert!(out.contains(&"-lgcc_pic".into()));
        assert!(!out.contains(&"-lgcc_s".into()));
        let pos = |arg| out.iter().position(|s| s == arg).unwrap();
        assert!(pos("/sr/crti.o") < pos("x.o") && pos("x.o") < pos("/sr/crtn.o"));

        let nbsd = Target::parse("x86_64-unknown-netbsd.10.1").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let sr = temp.path();
        std::fs::write(sr.join("crtendS.o"), "").unwrap();
        let mut nbsd_env = env_for(&nbsd);
        nbsd_env.sysroot = Some(sr);
        let out = lld_args(&nbsd_env, &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/usr/libexec/ld.elf_so".into()));
        assert_eq!(out.last().unwrap(), &path(sr.join("crtendS.o")));

        // rustc's OpenBSD links: compiler_builtins adds the host's /usr/lib.
        let obsd = Target::parse("x86_64-unknown-openbsd").unwrap();
        let rustc = s(&[
            "x.o",
            "-L",
            "/usr/lib",
            "-lc++abi",
            "-lcompiler_rt",
            "-o",
            "out",
        ]);
        let out = lld_args(&env_for(&obsd), &rustc).unwrap();
        assert!(out.contains(&"--dynamic-linker=/usr/libexec/ld.so".into()));
        assert!(out.windows(2).any(|w| w == ["-z", "nobtcfi"]));
        assert!(!out.contains(&"/usr/lib".into()) && out.contains(&"-lc++abi".into()));
        let mut cxx = env_for(&obsd);
        cxx.cxx = true;
        let out = lld_args(&cxx, &s(&["x.o", "-o", "out"])).unwrap();
        for lib in ["-lc++", "-lc++abi", "-lc", "-lcompiler_rt"] {
            assert!(out.contains(&lib.into()), "{lib}");
        }
        assert!(!out.contains(&"-lgcc_s".into()));

        // OpenBSD SPARC64 uses mold, which does not accept -z nobtcfi.
        let obsd_sparc64 = Target::parse("sparc64-unknown-openbsd").unwrap();
        let out = lld_args(&env_for(&obsd_sparc64), &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/usr/libexec/ld.so".into()));
        assert!(!out.windows(2).any(|w| w == ["-z", "nobtcfi"]));

        // 32-bit SPARC Linux uses GNU ld (single-pass): compiler_builtins must
        // precede -lm and -lc so references from compiler_builtins resolve.
        let sparc = Target::parse("sparc-unknown-linux-gnu.2.17").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let rust_lib = temp.path();
        let builtins = rust_lib.join("libcompiler_builtins-1234.rlib");
        std::fs::write(&builtins, "").unwrap();
        let mut sparc_env = env_for(&sparc);
        sparc_env.rust_libdir = rust_lib;
        let out = lld_args(&sparc_env, &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"--dynamic-linker=/lib/ld-linux.so.2".into()));
        assert!(out.contains(&"/sr/crtbeginS.o".into()));
        assert!(!out.contains(&"/sr/lld/crtbeginS.o".into()));
        let builtins_str = path(builtins);
        let builtins_pos = out.iter().position(|a| a == &builtins_str).unwrap();
        let m_pos = out.iter().position(|a| a == "-lm").unwrap();
        let c_pos = out.iter().position(|a| a == "-lc").unwrap();
        assert!(builtins_pos < m_pos && m_pos < c_pos, "{out:?}");

        let wasi = Target::parse("wasm32-wasip1").unwrap();
        let out = lld_args(&env_for(&wasi), &s(&["x.o", "-o", "-nostdlib"])).unwrap();
        assert!(out.windows(2).any(|w| w == ["-o", "-nostdlib"]));
        assert!(!linker_flags(&out).any(|a| a == "-nostdlib"));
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

        // C++ on WASI links -lc++ before -lc.
        let mut wasi_cxx = env_for(&wasi);
        wasi_cxx.cxx = true;
        wasi_cxx.extra_lib_dirs = vec![PathBuf::from("/libcxx")];
        let out = lld_args(&wasi_cxx, &s(&["x.o", "-o", "out.wasm"])).unwrap();
        let cxx_pos = out.iter().position(|a| a == "-lc++").unwrap();
        let c_pos = out.iter().position(|a| a == "-lc").unwrap();
        assert!(cxx_pos < c_pos, "{out:?}");
        assert!(out.contains(&"-L/libcxx".into()));

        let p3 = Target::parse("wasm32-wasip3").unwrap();
        let out = lld_args(&env_for(&p3), &s(&["x.o", "-o", "out.wasm"])).unwrap();
        assert!(out.contains(&"--cooperative-threading".into()));
        assert!(!out.contains(&"--shared-memory".into()));
        let reloc = lld_args(&env_for(&p3), &s(&["-r", "x.o", "-o", "out.o"])).unwrap();
        assert!(!reloc.contains(&"--cooperative-threading".into()));
        assert!(
            !reloc
                .iter()
                .any(|a| a.ends_with("crt1-command.o") || a == "-lc")
        );

        // wasm32-wasip1-threads gets shared-memory flags unless relocatable or overridden.
        let threads = Target::parse("wasm32-wasip1-threads").unwrap();
        let out = lld_args(&env_for(&threads), &s(&["x.o", "-o", "out.wasm"])).unwrap();
        for flag in [
            "--import-memory",
            "--export-memory",
            "--shared-memory",
            "--max-memory=1073741824",
        ] {
            assert!(out.contains(&flag.into()), "missing {flag}: {out:?}");
        }
        let custom_max = lld_args(
            &env_for(&threads),
            &s(&["-Wl,--max-memory=67108864", "x.o", "-o", "out.wasm"]),
        )
        .unwrap();
        assert!(!custom_max.contains(&"--max-memory=1073741824".into()));
        assert!(custom_max.contains(&"--max-memory=67108864".into()));
        let reloc = lld_args(&env_for(&threads), &s(&["-r", "x.o", "-o", "out.o"])).unwrap();
        assert!(!reloc.contains(&"--shared-memory".into()));
    }

    #[test]
    fn musl_32bit_includes_libc_nonshared_even_with_nodefaultlibs_and_shared() {
        for spec in ["i686-unknown-linux-musl", "armv7-unknown-linux-musleabihf"] {
            let t = Target::parse(spec).unwrap();
            let env = env_for(&t);
            for args in [
                s(&["-nodefaultlibs", "-nostartfiles", "x.o", "-o", "out"]),
                s(&["-nodefaultlibs", "-shared", "x.o", "-o", "libx.so"]),
                s(&["x.o", "-o", "out"]),
            ] {
                let out = lld_args(&env, &args).unwrap();
                let x_pos = out.iter().position(|a| a == "x.o").unwrap();
                let ns_pos = out
                    .iter()
                    .position(|a| a == "/sr/libc_nonshared.a")
                    .unwrap();
                assert!(x_pos < ns_pos, "{spec}: {out:?}");
            }
            // Relocatable links (-r / --relocatable) do not pull libc_nonshared.a.
            let reloc = lld_args(&env, &s(&["-r", "-nostdlib", "x.o", "-o", "out.o"])).unwrap();
            assert!(!reloc.contains(&"/sr/libc_nonshared.a".into()));
        }
    }

    #[test]
    fn libraries_and_option_values_reach_the_linker_unchanged() {
        let forwarded = [
            "--wrap",
            "-lm",
            "--library=m",
            "-l",
            "gcc_s",
            "-lstdc++",
            "-latomic",
            "-lgcc",
            "-lwinpthread",
            "-L",
            "/usr/lib",
        ];
        for spec in [
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-openbsd",
            "x86_64-unknown-illumos",
            "x86_64-pc-windows-gnu",
            "aarch64-linux-android.21",
            "wasm32-wasip1",
        ] {
            let target = Target::parse(spec).unwrap();
            let args = s(&["a.o", &format!("-Wl,{}", forwarded.join(",")), "b.o"]);
            let out = lld_args(&env_for(&target), &args).unwrap();
            let start = out.iter().position(|a| a == "a.o").unwrap();
            assert_eq!(out[start + 1..][..forwarded.len()], forwarded, "{spec}");
        }
    }

    #[test]
    fn musl_links_dynamically_for_shared_objects_and_libgcc_s() {
        let t = Target::parse("aarch64-unknown-linux-musl").unwrap();
        let env = env_for(&t);
        let sc = "/rust/lib/self-contained";
        let dynamic_linker = |out: &[String]| out.iter().any(|a| a.starts_with("--dynamic-linker"));
        // rustc's links with -C target-feature=-crt-static.
        let so = s(&[
            "-shared",
            "-nodefaultlibs",
            "x.o",
            "-lgcc_s",
            "-lc",
            "-o",
            "libx.so",
        ]);
        let so = lld_args(&env, &so).unwrap();
        let exe = s(&["-pie", "-nodefaultlibs", "x.o", "-lgcc_s", "-lc", "-o", "x"]);
        let exe = lld_args(&env, &exe).unwrap();
        for out in [&so, &exe] {
            // The stub libc.so must come before self-contained's libc.a.
            let stub = out.iter().position(|a| a == "-L/sr").unwrap();
            let static_libc = out.iter().position(|a| *a == format!("-L{sc}")).unwrap();
            assert!(stub < static_libc, "{out:?}");
        }
        assert!(
            exe.contains(&"--dynamic-linker=/lib/ld-musl-aarch64.so.1".into()),
            "{exe:?}"
        );
        assert!(exe.contains(&format!("{sc}/Scrt1.o")), "{exe:?}");
        assert!(
            !dynamic_linker(&so) && !so.iter().any(|a| a.ends_with("crt1.o")),
            "{so:?}"
        );
        // Links with crt-static, and C executables, stay static.
        let native = lld_args(&env, &s(&["-static", "x.o", "-lgcc_s"])).unwrap();
        assert!(!dynamic_linker(&native));
        for (flags, crt) in [
            (s(&["-Xlinker", "-pie"]), "rcrt1.o"),
            (s(&["-Wl,-pie"]), "rcrt1.o"),
            (s(&["-no-pie", "-Wl,--pie"]), "rcrt1.o"),
            (s(&["-pie", "-Wl,--no-pie"]), "crt1.o"),
            (s(&["-o", "-pie"]), "crt1.o"),
        ] {
            let args = [s(&["-static", "x.o"]), flags].concat();
            let out = lld_args(&env, &args).unwrap();
            assert!(out.contains(&format!("{sc}/{crt}")), "{args:?}: {out:?}");
        }
        for gcc_s in ["-Wl,-l,gcc_s", "-Wl,--library=gcc_s"] {
            assert!(dynamic_linker(
                &lld_args(&env, &s(&["x.o", gcc_s])).unwrap()
            ));
        }
        let shadowed = lld_args(&env, &s(&["-static-pie", "-L/native", "-lunwind"])).unwrap();
        let unwind = shadowed.iter().position(|a| a == "-lunwind").unwrap();
        assert!(shadowed[unwind + 1..].contains(&format!("{sc}/libunwind.a")));
        for args in [
            s(&["-static-pie", "-nostartfiles", "x.o", "-lc", "-o", "x"]),
            s(&["x.o", "-o", "x"]),
        ] {
            let out = lld_args(&env, &args).unwrap();
            assert!(
                !out.contains(&"-L/sr".into()) && !dynamic_linker(&out),
                "{out:?}"
            );
        }
    }

    #[test]
    fn hexagon_static_link_uses_native_runtime_and_respects_defaults() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join("libcompiler_rt.a"), []).unwrap();
        let target = Target::parse(cross_sysroot::musl::HEXAGON).unwrap();
        let mut env = env_for(&target);
        env.sysroot = Some(dir);
        for (args, start, libs) in [
            (&["main.o"][..], true, true),
            (&["-nostartfiles", "main.o"], false, true),
            (&["-nodefaultlibs", "main.o"], true, false),
            (&["-nostdlib", "main.o"], false, false),
        ] {
            let out = lld_args(&env, &s(args)).unwrap();
            assert!(
                out.contains(&"-static".into()) && !has_dynamic_linker(&out),
                "{out:?}"
            );
            assert_eq!(out.contains(&path(dir.join("crt1.o"))), start);
            assert_eq!(out.contains(&"-lc".into()), libs);
            assert_eq!(out.contains(&path(dir.join("libcompiler_rt.a"))), libs);
            assert!(
                !out.iter()
                    .any(|a| a.ends_with("libc_nonshared.a") || a == "-lgcc_s")
            );
        }
    }

    #[test]
    fn source_musl_supplies_the_shared_unwinder_for_native_links() {
        let temp = tempfile::tempdir().unwrap();
        let sr = temp.path();
        std::fs::write(sr.join("libc.a"), []).unwrap();
        let target = Target::parse("riscv32gc-unknown-linux-musl").unwrap();
        let mut env = env_for(&target);
        env.sysroot = Some(sr);
        for (args, count) in [
            (&["x.o"][..], 1),
            (&["x.o", "-lgcc_s"], 1),
            (&["x.o", "-l", "gcc_s"], 1),
            (&["x.o", "-nodefaultlibs"], 0),
            (&["x.o", "-static"], 0),
        ] {
            let out = lld_args(&env, &s(args)).unwrap();
            assert_eq!(
                option_values(&out, "-l", "--library")
                    .filter(|lib| *lib == "gcc_s")
                    .count(),
                count,
                "{out:?}"
            );
        }
    }

    #[test]
    fn personality_fallback_is_only_for_default_library_links() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join("libcompiler_builtins-test.rlib"), []).unwrap();
        for (spec, rustc_flag) in [
            ("x86_64-unknown-linux-gnu", "-nodefaultlibs"),
            ("x86_64-unknown-linux-musl", "-nodefaultlibs"),
            ("x86_64-unknown-freebsd", "-nodefaultlibs"),
            ("x86_64-unknown-illumos", "-nodefaultlibs"),
            ("riscv64-linux-android.35", "-nodefaultlibs"),
            ("aarch64-pc-windows-gnullvm", "-nolibc"),
        ] {
            let t = Target::parse(spec).unwrap();
            let mut env = env_for(&t);
            env.rust_libdir = dir;
            let has_fallback = |args: &[&str]| {
                lld_args(&env, &s(args))
                    .unwrap()
                    .iter()
                    .any(|a| a.ends_with("libportable_personality.a"))
            };
            assert!(has_fallback(&["x.o"]), "{spec}");
            assert!(!has_fallback(&["x.o", rustc_flag]), "{spec}");
        }
    }

    #[test]
    fn legacy_arm_rust_links_prefer_nonwriting_sync_loads() {
        for spec in [
            "armv4t-unknown-linux-gnueabi",
            "armv5te-unknown-linux-gnueabi",
            "armv5te-unknown-linux-musleabi",
        ] {
            let t = Target::parse(spec).unwrap();
            let builtins = "/rust/lib/libcompiler_builtins-test.rlib";
            let args = s(&["-nodefaultlibs", "x.o", "libstd-test.rlib", builtins, "-lc"]);
            let out = lld_args(&env_for(&t), &args).unwrap();
            let i = out.iter().position(|a| a == builtins).unwrap();
            assert!(out[i - 1].ends_with("libc_nonshared.a"), "{spec}: {out:?}");
        }
    }

    #[test]
    fn glibc_variant_link_flags() {
        let args = |spec: &str, input: &[&str]| {
            let target = Target::parse(spec).unwrap();
            lld_args(&env_for(&target), &s(input)).unwrap()
        };
        let be = "armeb-unknown-linux-gnueabi";
        assert!(args(be, &["x.o"]).contains(&"--be8".into()));
        assert!(!args(be, &["-r", "x.o"]).contains(&"--be8".into()));
        let vega = args("armv7-vega-linux-gnueabihf", &["x.o"]);
        assert!(vega.contains(&"-lunwind".into()));
        assert!(!vega.contains(&"-lgcc_s".into()));
    }

    #[test]
    fn android_links_executables_and_shared_libraries() {
        for (spec, linker) in [
            ("aarch64-linux-android.21", "/system/bin/linker64"),
            ("riscv64-linux-android.35", "/system/bin/linker64"),
            ("armv7-linux-androideabi.29", "/system/bin/linker"),
        ] {
            let t = Target::parse(spec).unwrap();
            let platform = cross_sysroot::android::lib_dir(Path::new("/sr"), &t)
                .join(spec.rsplit_once('.').unwrap().1);
            let crt = |name: &str| path(platform.join(name));
            let out = lld_args(&env_for(&t), &s(&["x.o", "-o", "app"])).unwrap();
            let pos = |a: &str| out.iter().position(|x| x == a).unwrap();
            assert!(
                out.contains(&format!("--dynamic-linker={linker}")),
                "{out:?}"
            );
            assert!(out.contains(&"-pie".into()));
            assert!(pos(&crt("crtbegin_dynamic.o")) < pos("x.o"));
            assert!(pos("-lc") < pos(&crt("crtend_android.o")));
            assert!(!out.iter().any(|a| a.contains("_so.o")));
            assert!(!out.contains(&"-lc++".into()));
            let mut cxx = env_for(&t);
            cxx.cxx = true;
            cxx.extra_lib_dirs.push(PathBuf::from("/libcxx"));
            let out = lld_args(&cxx, &s(&["x.o"])).unwrap();
            assert!(out.contains(&"-L/libcxx".into()));
            let pos = |a: &str| out.iter().position(|x| x == a).unwrap();
            assert!(pos("x.o") < pos("-lc++") && pos("-lc++") < pos("-lunwind"));
            for flag in ["-r", "-nodefaultlibs", "-nostdlib"] {
                assert!(
                    !lld_args(&cxx, &s(&[flag, "x.o"]))
                        .unwrap()
                        .contains(&"-lc++".into())
                );
            }

            let out = lld_args(&env_for(&t), &s(&["-shared", "x.o"])).unwrap();
            assert!(out.contains(&crt("crtbegin_so.o")) && out.contains(&crt("crtend_so.o")));
            assert!(
                !out.iter()
                    .any(|a| a == "-pie" || a.starts_with("--dynamic-linker"))
            );

            let err = lld_args(&env_for(&t), &s(&["-static", "x.o"])).unwrap_err();
            assert!(err.to_string().contains("no static libc"), "{err}");

            for flag in ["-no-pie", "-Wl,--no-pie", "-Wl,-no-pie"] {
                let err = lld_args(&env_for(&t), &s(&[flag, "x.o"])).unwrap_err();
                assert!(err.to_string().contains("requires PIE"), "{err}");
            }
        }
    }

    #[test]
    fn late_library_directories_follow_the_callers() {
        for spec in [
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-illumos",
            "i686-pc-windows-gnu",
            "armv7-linux-androideabi.21",
        ] {
            let t = Target::parse(spec).unwrap();
            let out = lld_args(&env_for(&t), &s(&["x.o", "-L/native", "-latomic"])).unwrap();
            let pos = |dir| out.iter().rposition(|a| a == dir).unwrap();
            assert!(pos("-L/native") < pos("-L/gen"), "{spec}: {out:?}");
        }
    }

    #[test]
    fn bsd_omits_the_linux_build_id() {
        for spec in ["x86_64-unknown-freebsd.14", "x86_64-unknown-netbsd.10.1"] {
            let t = Target::parse(spec).unwrap();
            let out = lld_args(&env_for(&t), &s(&["x.o", "-o", "out"])).unwrap();
            assert!(!out.iter().any(|a| a.starts_with("--build-id")));
        }
    }

    #[test]
    fn netbsd_riscv64_binds_lazily() {
        let args = s(&["x.o", "-z", "relro", "-z", "now", "-o", "out"]);
        let rv = Target::parse("riscv64gc-unknown-netbsd").unwrap();
        let out = lld_args(&env_for(&rv), &args).unwrap();
        let now = out.windows(2).rposition(|w| w == ["-z", "now"]).unwrap();
        let lazy = out.windows(2).rposition(|w| w == ["-z", "lazy"]).unwrap();
        assert!(lazy > now, "{out:?}");
        let arm = Target::parse("aarch64-unknown-netbsd").unwrap();
        let out = lld_args(&env_for(&arm), &args).unwrap();
        assert!(!out.windows(2).any(|w| w == ["-z", "lazy"]), "{out:?}");
    }

    #[test]
    fn explicit_dynamic_linker_overrides_default() {
        let targets = [
            (
                Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap(),
                "--dynamic-linker=/lib/ld-linux-aarch64.so.1",
            ),
            (
                Target::parse("x86_64-unknown-freebsd.14").unwrap(),
                "--dynamic-linker=/libexec/ld-elf.so.1",
            ),
        ];
        let overrides: &[&[&str]] = &[
            &["-Wl,--dynamic-linker=/custom/ld.so", "x.o"],
            &["-Wl,--dynamic-linker,/custom/ld.so", "x.o"],
            &["-Wl,-dynamic-linker=/custom/ld.so", "x.o"],
            &["-Wl,-dynamic-linker,/custom/ld.so", "x.o"],
            &[
                "-Xlinker",
                "--dynamic-linker",
                "-Xlinker",
                "/custom/ld.so",
                "x.o",
            ],
            &["-Wl,--no-dynamic-linker", "x.o"],
            &["-Wl,-I/custom/ld.so", "x.o"],
            &["-Wl,-I,/custom/ld.so", "x.o"],
        ];
        for (t, default_flag) in &targets {
            let env = env_for(t);
            // Compile-only -I is stripped by is_driver_only and does NOT suppress the default.
            let with_inc = lld_args(&env, &s(&["-I/some/include", "x.o"])).unwrap();
            assert!(with_inc.contains(&(*default_flag).into()));
            for ov in overrides {
                let out = lld_args(&env, &s(ov)).unwrap();
                assert!(
                    !out.contains(&(*default_flag).into()),
                    "{t} with {ov:?} kept default dynamic linker: {out:?}"
                );
            }
        }
    }

    #[test]
    fn riscv64gc_lto_target_abi_flag() {
        let rv = Target::parse("riscv64gc-unknown-linux-gnu.2.29").unwrap();
        let env = env_for(&rv);
        let out = lld_args(&env, &s(&["x.o", "-o", "target-abi-test"])).unwrap();
        assert!(out.contains(&"--plugin-opt=-target-abi=lp64d".into()));

        // User-specified target-abi suppresses the default.
        let custom = lld_args(
            &env,
            &s(&["-Wl,--plugin-opt=-target-abi=lp64", "x.o", "-o", "out"]),
        )
        .unwrap();
        assert!(!custom.contains(&"--plugin-opt=-target-abi=lp64d".into()));
        assert!(custom.contains(&"--plugin-opt=-target-abi=lp64".into()));

        // Relocatable links suppress it.
        for flag in ["-r", "--relocatable"] {
            let reloc = lld_args(&env, &s(&[flag, "x.o", "-o", "out.o"])).unwrap();
            assert!(!reloc.contains(&"--plugin-opt=-target-abi=lp64d".into()));
        }

        // Non-RISC-V targets do not get it.
        let arm = Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
        let out = lld_args(&env_for(&arm), &s(&["x.o", "-o", "out"])).unwrap();
        assert!(!out.iter().any(|a| a.contains("target-abi")));
    }

    #[test]
    fn elf_partial_links_only_include_requested_inputs() {
        for spec in [
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-illumos",
            "aarch64-linux-android.21",
            "riscv64-linux-android.35",
        ] {
            let target = Target::parse(spec).unwrap();
            let mut env = env_for(&target);
            env.cxx = true;
            let args = s(&["-Wl,--relocatable", "x.o", "-lcustom", "-o", "out.o"]);
            let mut out = lld_args(&env, &args).unwrap();
            out.retain(|a| !a.starts_with("-L"));
            assert_eq!(
                out,
                s(&[
                    "-flavor",
                    "gnu",
                    "--relocatable",
                    "x.o",
                    "-lcustom",
                    "-o",
                    "out.o"
                ]),
                "{spec}"
            );
        }
    }

    #[test]
    fn deterministic_link_flags_and_overrides() {
        let target = Target::parse("aarch64-unknown-linux-gnu").unwrap();
        let env = env_for(&target);
        let ordinary = lld_args(&env, &s(&["x.o", "-o", "out"])).unwrap();
        for name in [
            "--build-id",
            "--eh-frame-hdr",
            "-pthread",
            "-no-pie",
            "-Ifoo",
        ] {
            let mut out = lld_args(&env, &s(&["x.o", "-o", name])).unwrap();
            let i = out.iter().position(|a| a == "-o").unwrap();
            assert_eq!(out[i + 1], name);
            out[i + 1] = "out".into();
            assert_eq!(out, ordinary, "{name}");
        }
        let out = lld_args(&env, &s(&["-Wl,--wrap", "-Xlinker", "--build-id", "x.o"])).unwrap();
        assert!(out.contains(&"--build-id=sha1".into()));

        // Linux ELF (glibc + musl): --build-id=sha1 unless overridden or -r.
        for spec in ["x86_64-unknown-linux-gnu.2.28", "x86_64-unknown-linux-musl"] {
            let t = Target::parse(spec).unwrap();
            let env = env_for(&t);
            let out = lld_args(&env, &s(&["x.o", "-o", "out"])).unwrap();
            assert!(out.contains(&"--build-id=sha1".into()), "{spec}: {out:?}");
            for suppress in [
                s(&["-Wl,--build-id=none", "x.o"]),
                s(&["-Wl,--build-id", "x.o"]),
                s(&["-r", "x.o"]),
                s(&["--relocatable", "x.o"]),
            ] {
                let out = lld_args(&env, &suppress).unwrap();
                assert!(
                    !out.contains(&"--build-id=sha1".into()),
                    "{spec} with {suppress:?}: {out:?}"
                );
            }
        }

        // ELF executables get --eh-frame-hdr once, as gcc adds it; -r does not.
        for spec in [
            "x86_64-linux-android.21",
            "x86_64-unknown-linux-gnu.2.28",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-freebsd",
        ] {
            let t = Target::parse(spec).unwrap();
            let env = env_for(&t);
            for args in [s(&["x.o", "-o", "out"]), s(&["-Wl,--eh-frame-hdr", "x.o"])] {
                let out = lld_args(&env, &args).unwrap();
                let n = out.iter().filter(|a| *a == "--eh-frame-hdr").count();
                assert_eq!(n, 1, "{spec} {args:?}: {out:?}");
            }
            let reloc = lld_args(&env, &s(&["-r", "x.o"])).unwrap();
            assert!(
                !reloc.contains(&"--eh-frame-hdr".into()),
                "{spec}: {reloc:?}"
            );
        }
        let mingw = lld_args(
            &env_for(&Target::parse("x86_64-pc-windows-gnullvm").unwrap()),
            &s(&["x.o"]),
        )
        .unwrap();
        assert!(!mingw.contains(&"--eh-frame-hdr".into()));

        // MinGW: --no-insert-timestamp unless overridden or -r.
        let mingw = Target::parse("x86_64-pc-windows-gnullvm").unwrap();
        let env = env_for(&mingw);
        let out = lld_args(&env, &s(&["x.o", "-o", "x.exe"])).unwrap();
        assert!(out.contains(&"--no-insert-timestamp".into()));
        assert_eq!(&out[..4], &s(&["-flavor", "gnu", "-m", "i386pep"]));
        let with_ts = lld_args(&env, &s(&["-Wl,--insert-timestamp", "x.o"])).unwrap();
        assert!(!with_ts.contains(&"--no-insert-timestamp".into()));
        assert!(with_ts.contains(&"--insert-timestamp".into()));
        let explicit_no_ts = lld_args(&env, &s(&["-Wl,--no-insert-timestamp", "x.o"])).unwrap();
        assert_eq!(
            explicit_no_ts
                .iter()
                .filter(|a| *a == "--no-insert-timestamp")
                .count(),
            1
        );
        for flag in ["-r", "--relocatable"] {
            let reloc = lld_args(&env, &s(&[flag, "x.o"])).unwrap();
            assert!(!reloc.contains(&"--no-insert-timestamp".into()));
        }

        // macOS: -headerpad_max_install_names and -no_warn_duplicate_libraries.
        let darwin = Target::parse("aarch64-apple-darwin").unwrap();
        let env = env_for(&darwin);
        let out = lld_args(&env, &s(&["x.o", "-o", "out"])).unwrap();
        assert!(out.contains(&"-headerpad_max_install_names".into()));
        assert!(out.contains(&"-no_warn_duplicate_libraries".into()));
        let custom_pad = lld_args(&env, &s(&["-Wl,-headerpad,0x100", "x.o"])).unwrap();
        assert!(!custom_pad.contains(&"-headerpad_max_install_names".into()));
        assert!(custom_pad.contains(&"-no_warn_duplicate_libraries".into()));
        let explicit_max =
            lld_args(&env, &s(&["-Wl,-headerpad_max_install_names", "x.o"])).unwrap();
        assert_eq!(
            explicit_max
                .iter()
                .filter(|a| *a == "-headerpad_max_install_names")
                .count(),
            1
        );
        let reloc = lld_args(&env, &s(&["-r", "x.o"])).unwrap();
        assert!(!reloc.contains(&"-headerpad_max_install_names".into()));
        assert!(!reloc.contains(&"-no_warn_duplicate_libraries".into()));
    }

    #[test]
    fn darwin_lto_object_path() {
        let target = Target::parse("aarch64-apple-darwin").unwrap();
        let paths = |args: &[&str]| {
            let mut args = s(args);
            args.extend(s(&["-o", "my lib.dylib"]));
            lld_args(&env_for(&target), &args)
                .unwrap()
                .windows(2)
                .filter(|w| w[0] == "-object_path_lto")
                .map(|w| w[1].clone())
                .collect::<Vec<_>>()
        };
        let plugin = "-Wl,-plugin-opt=O2";
        assert_eq!(paths(&[plugin]), ["my lib.dylib.lto"]);
        assert_eq!(paths(&[plugin, "-Wl,-object_path_lto,custom"]), ["custom"]);
        assert!(paths(&["x.o"]).is_empty());
        for flag in ["-r", "-Wl,-S", "-s", "--plugin-opt=emit-llvm"] {
            assert!(paths(&[plugin, flag]).is_empty(), "{flag}");
        }
    }

    #[test]
    fn lto_flags_preserved_and_driver_flto_stripped() {
        // GNU ELF and MinGW preserve -plugin-opt= / --thinlto-* / --lto-* and strip -flto*.
        for spec in [
            "aarch64-unknown-linux-gnu.2.28",
            "x86_64-pc-windows-gnullvm",
        ] {
            let t = Target::parse(spec).unwrap();
            let out = lld_args(
                &env_for(&t),
                &s(&[
                    "-flto",
                    "-flto=thin",
                    "-flto=full",
                    "-fno-lto",
                    "-Wl,-plugin-opt=O2,-plugin-opt=mcpu=generic",
                    "--plugin-opt=O3",
                    "-Wl,--thinlto-jobs=4,--thinlto-cache-dir=/tmp/lto",
                    "--lto-O2",
                    "-Wl,--lto-partitions=2",
                    "x.o",
                    "-o",
                    "out",
                ]),
            )
            .unwrap();
            for stripped in ["-flto", "-flto=thin", "-flto=full", "-fno-lto"] {
                assert!(!out.contains(&stripped.into()), "{spec} kept {stripped}");
            }
            for kept in [
                "-plugin-opt=O2",
                "-plugin-opt=mcpu=generic",
                "--plugin-opt=O3",
                "--thinlto-jobs=4",
                "--thinlto-cache-dir=/tmp/lto",
                "--lto-O2",
                "--lto-partitions=2",
            ] {
                assert!(out.contains(&kept.into()), "{spec} dropped {kept}: {out:?}");
            }
        }

        // Darwin strips -flto*, preserves native ld64.lld LTO flags, and translates
        // rustc's GNU-style -plugin-opt= flags into ld64.lld equivalents.
        let darwin = Target::parse("aarch64-apple-darwin").unwrap();
        let out = lld_args(
            &env_for(&darwin),
            &s(&[
                "-flto=thin",
                "-flto=full",
                "-Wl,-plugin-opt=O3,-plugin-opt=mcpu=apple-m1",
                "-Wl,-plugin-opt=jobs=4,-plugin-opt=cache-dir=/tmp/c,-plugin-opt=cache-policy=prune_after=1h",
                "-Wl,-plugin-opt=emit-llvm,-plugin-opt=-inline-threshold=100",
                "--plugin-opt=O1",
                "-Wl,--thinlto-jobs=2,--lto-CGO2",
                "x.o",
                "-o",
                "out",
            ]),
        )
        .unwrap();
        assert!(!out.iter().any(|a| a.starts_with("-flto")));
        assert!(!out.iter().any(|a| a.contains("plugin-opt")));
        for kept in [
            "--lto-O3",
            "--lto-O1",
            "--lto-emit-llvm",
            "--thinlto-jobs=4",
            "--thinlto-cache-policy=prune_after=1h",
            "--thinlto-jobs=2",
            "--lto-CGO2",
        ] {
            assert!(out.contains(&kept.into()), "darwin missing {kept}: {out:?}");
        }
        assert!(out.windows(2).any(|w| w == ["-mcpu", "apple-m1"]));
        assert!(out.windows(2).any(|w| w == ["-cache_path_lto", "/tmp/c"]));
        assert!(
            out.windows(2)
                .any(|w| w == ["-mllvm", "-inline-threshold=100"])
        );
    }
}
