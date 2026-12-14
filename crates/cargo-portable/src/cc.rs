//! The `cc`/`c++` driver. Link lines go to `rust-lld`; anything that
//! compiles goes to clang with the header pack's include directories.

use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::Libc;
use cross_sysroot::clang::Clang;

use crate::link::{self, LinkEnv};
use crate::wrapper::Config;

const SOURCE_EXTS: &[&str] = &[
    "c", "cc", "cpp", "cxx", "c++", "C", "m", "mm", "s", "S", "asm", "i", "ii",
];

/// Whether this invocation only compiles, preprocesses or queries, so clang
/// handles all of it.
fn is_compile_only(args: &[String]) -> bool {
    // `-v` with inputs, as in CMake's ABI check, still links.
    let inputs = args.iter().any(|a| !a.starts_with('-'));
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "-c" | "-E" | "-S" | "-M" | "-MM" | "-fsyntax-only" | "--version" | "-"
        ) || (!inputs && matches!(a.as_str(), "-v" | "-###"))
            || a.starts_with("-print-")
            || a.starts_with("--print-")
    })
}

/// Compile options whose value is the next argument.
fn takes_compile_value(a: &str) -> bool {
    matches!(
        a,
        "-x" | "-I"
            | "-D"
            | "-U"
            | "-F"
            | "-include"
            | "-imacros"
            | "-isystem"
            | "-iquote"
            | "-idirafter"
            | "-iframework"
            | "-isysroot"
            | "-MF"
            | "-MT"
            | "-MQ"
            | "-arch"
    )
}

/// Link options whose value is the next argument.
fn takes_link_value(a: &str) -> bool {
    matches!(
        a,
        "-o" | "-Xlinker"
            | "-u"
            | "-L"
            | "-l"
            | "-framework"
            | "-weak_framework"
            | "-reexport_framework"
            | "-rpath"
            | "-install_name"
            | "-e"
            | "-T"
            | "-z"
            | "-soname"
            | "-exported_symbols_list"
    )
}

/// Options whose value is the next argument.
fn takes_value(a: &str) -> bool {
    a == "-target" || a == "--target" || takes_compile_value(a) || takes_link_value(a)
}

/// Indices of the source files among `args`.
fn sources(args: &[String]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if takes_value(a) {
            i += 1;
        } else if !a.starts_with('-')
            && std::path::Path::new(a)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| SOURCE_EXTS.contains(&e))
        {
            out.push(i);
        }
        i += 1;
    }
    out
}

/// `args` without any `--target`: ours names the target, and cc-rs's can
/// differ (it passes `arm-unknown-linux-gnueabihf` for armv7).
fn without_target(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-target" || a == "--target" {
            it.next();
        } else if !a.starts_with("--target=") {
            out.push(a.clone());
        }
    }
    out
}

/// Whether an argument only matters when linking.
fn is_link_only(a: &str) -> bool {
    a.starts_with("-l")
        || a.starts_with("-L")
        || a.starts_with("-o")
        || a.starts_with("-Wl,")
        || matches!(
            a,
            "-shared"
                | "-static"
                | "-static-pie"
                | "-pie"
                | "-no-pie"
                | "-rdynamic"
                | "-dynamiclib"
                | "-nostdlib"
                | "-nodefaultlibs"
                | "-nostartfiles"
        )
        || (!a.starts_with('-')
            && [".o", ".obj", ".a", ".lib", ".so", ".dylib", ".tbd"]
                .iter()
                .any(|e| a.ends_with(e) || a.contains(".so.")))
}

/// Filter a one-step `cc x.c ... -o x` invocation down to the flags clang needs
/// for `-c`, dropping sources, target overrides, and link-only flags (including
/// two-token link flags such as `-l m`, `-L /dir`, and `-framework Security`).
fn onestep_compile_args(args: &[String], srcs: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "-target" || a == "--target" || takes_link_value(a) {
            i += 2;
            continue;
        }
        if takes_compile_value(a) {
            out.push(a.clone());
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
            }
            i += 2;
            continue;
        }
        if !srcs.contains(&i) && !a.starts_with("--target=") && !is_link_only(a) {
            out.push(a.clone());
        }
        i += 1;
    }
    out
}

/// Drop compile-only flags and their values before passing one-step args to the
/// linker.
fn onestep_link_args(link_args: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = link_args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-x" | "-I" | "-D" | "-U" | "-include" | "-imacros" | "-isystem" | "-iquote"
            | "-idirafter" | "-iframework" | "-MF" | "-MT" | "-MQ" => {
                it.next();
            }
            "-MD" | "-MMD" | "-MP" => {}
            _ => out.push(a),
        }
    }
    out
}

pub fn run(config: &Config, args: Vec<OsString>, cxx: bool) -> Result<ExitCode> {
    let args = link::expand_response_files(args)?;
    if is_compile_only(&args) {
        let mut cmd = compile_command(config, &config.clang()?, cxx)?;
        cmd.args(without_target(&args));
        return exec(cmd);
    }
    let srcs = sources(&args);
    if srcs.is_empty() {
        return link(config, &args, cxx);
    }
    // `cc x.c -o x`, as autoconf and CMake's compiler checks run it: compile
    // each source to a temporary object, then link those with our linker.
    let clang = config.clang()?;
    let tmp = std::env::temp_dir().join(format!(
        "cargo-portable-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp)?;
    let result = (|| {
        let compile = onestep_compile_args(&args, &srcs);
        let mut link_args = args.clone();
        for (n, &i) in srcs.iter().enumerate() {
            let obj = tmp.join(format!("{n}.o")).display().to_string();
            let mut cmd = compile_command(config, &clang, cxx)?;
            cmd.args(&compile).args(["-c", &args[i], "-o", &obj]);
            let code = exec(cmd)?;
            if code != ExitCode::SUCCESS {
                return Ok(code);
            }
            link_args[i] = obj;
        }
        let out = onestep_link_args(link_args);
        link(config, &out, cxx)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// A clang command for the target. With a macOS SDK from `SDKROOT`, the
/// SDK's frameworks and its own headers (such as `libDER`, which
/// `Security.h` includes) come after the header pack's.
fn compile_command(config: &Config, clang: &Clang, cxx: bool) -> Result<Command> {
    let mut cmd = clang.compile_command(&config.target, cxx)?;
    if let Some(sdk) = &config.sdkroot {
        cmd.arg("-iframework")
            .arg(sdk.join("System/Library/Frameworks"))
            .arg("-idirafter")
            .arg(sdk.join("usr/include"));
    }
    Ok(cmd)
}

/// Whether a linker argument list references `libc++` or `libc++abi`.
fn requests_libcxx(args: &[String]) -> bool {
    let mut it = args.iter().map(String::as_str);
    while let Some(a) = it.next() {
        if matches!(a, "-lc++" | "-lc++abi") {
            return true;
        }
        if a == "-l" && matches!(it.next(), Some("c++" | "c++abi")) {
            return true;
        }
    }
    false
}

/// Build the `rust-lld` (or `wasm-component-ld` for `wasm32-wasip2`) command
/// for `wasm-ld`, inserting `-L <libcxx_dir>` when C++ is linked while keeping
/// the caller's `@rsp` files intact.
fn build_wasm_ld_command(config: &Config, args: &[OsString], libcxx_dir: Option<&Path>) -> Command {
    let has_flavor = args.len() >= 2 && args[0] == "-flavor" && args[1] == "wasm";
    let rest = if has_flavor { &args[2..] } else { args };
    let wcld_name = if cfg!(windows) {
        "wasm-component-ld.exe"
    } else {
        "wasm-component-ld"
    };
    let wcld = config.rust_lld.with_file_name(wcld_name);
    let use_component_ld = config.target.triple == "wasm32-wasip2" && wcld.is_file();

    let mut cmd = if use_component_ld {
        let mut c = cross_sysroot::toolchain::lld_command(&wcld);
        if let Some(gcc_ld) = config
            .rust_lld
            .parent()
            .map(|d| d.join("gcc-ld"))
            .filter(|d| d.is_dir())
        {
            let mut paths = vec![gcc_ld];
            if let Some(existing) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                c.env("PATH", joined);
            }
        }
        if has_flavor {
            c.args(["-flavor", "wasm"]);
        }
        c
    } else {
        let mut c = cross_sysroot::toolchain::lld_command(&config.rust_lld);
        c.args(["-flavor", "wasm"]);
        c
    };

    if let Some(dir) = libcxx_dir {
        cmd.arg("-L").arg(dir);
    }
    cmd.args(rest);
    cmd
}

/// The `wasm-ld` wrapper for WASI targets (`CARGO_TARGET_WASM32_WASIP*_LINKER`).
/// Pure Rust and C-only links pass straight through to `rust-lld` (or
/// `wasm-component-ld` on `wasm32-wasip2`) without touching clang; links that
/// reference `-lc++` or `-lc++abi` lazily build and prepend `-L <libcxx_dir>`.
pub fn run_wasm_ld(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    let expanded = link::expand_response_files(args.clone())?;
    let libcxx_dir = if requests_libcxx(&expanded) {
        let clang = config.clang()?;
        Some(cross_sysroot::libcxx::prepare(&clang, &config.target)?)
    } else {
        None
    };
    let cmd = build_wasm_ld_command(config, &args, libcxx_dir.as_deref());
    if std::env::var_os("CARGO_PORTABLE_VERBOSE").is_some_and(|v| !v.is_empty()) {
        let rendered: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        eprintln!(
            "cargo-portable: {} {}",
            Path::new(cmd.get_program()).display(),
            rendered.join(" ")
        );
    }
    exec(cmd)
}

fn link(config: &Config, args: &[String], cxx: bool) -> Result<ExitCode> {
    let mut extra_lib_dirs = Vec::new();
    // Prepare libc++ only when the link asks for it.
    if requests_libcxx(args) || cxx {
        let clang = config.clang()?;
        extra_lib_dirs.push(cross_sysroot::libcxx::prepare(&clang, &config.target)?);
    }
    let rust_libdir = config.target_libdir();
    let mut env = LinkEnv {
        target: &config.target,
        sysroot: config.sysroot.as_deref(),
        sdkroot: config.sdkroot.as_deref(),
        rust_libdir: &rust_libdir,
        extra_lib_dirs,
        late_lib_dirs: Vec::new(),
        cxx,
    };
    let mut lld_args = link::lld_args(&env, args)?;
    // rust-mingw ships only the import libraries Rust's standard library
    // needs; generate the others the link names from mingw-w64's definitions.
    if config.target.libc == Libc::Mingw {
        for name in link::missing_libs(&lld_args) {
            if let Some(dir) =
                cross_sysroot::mingw_import_lib(&config.rust_lld, &config.target, &name)?
            {
                env.late_lib_dirs.push(dir);
            }
        }
        if !env.late_lib_dirs.is_empty() {
            lld_args = link::lld_args(&env, args)?;
        }
    }
    if std::env::var_os("CARGO_PORTABLE_VERBOSE").is_some_and(|v| !v.is_empty()) {
        eprintln!(
            "cargo-portable: {} {}",
            config.rust_lld.display(),
            lld_args.join(" ")
        );
    }
    let mut cmd = cross_sysroot::toolchain::lld_command(&config.rust_lld);
    if lld_args.iter().map(|a| a.len() + 1).sum::<usize>() < 4096 {
        cmd.args(lld_args);
        return exec(cmd);
    }
    // Windows limits a command line to 32K characters, which a link line
    // easily exceeds, so pass long ones in a response file. `-flavor` and
    // MinGW's `-m` must stay on the command line, where lld looks for them.
    let mingw = config.target.libc == Libc::Mingw;
    let (head, rest) = lld_args.split_at(if mingw { 4 } else { 2 });
    cmd.args(head);
    // lld reads response files with Windows quoting on Windows hosts; ELF
    // can be told otherwise, and Mach-O always uses GNU quoting.
    let windows_quoting = cfg!(windows) && mingw;
    if config.target.is_elf() {
        cmd.arg("--rsp-quoting=posix");
    }
    let rsp = std::env::temp_dir().join(format!(
        "cargo-portable-{}-{}.rsp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::write(&rsp, link::response_file(rest, windows_quoting))
        .with_context(|| format!("failed to write {}", rsp.display()))?;
    cmd.arg(format!("@{}", rsp.display()));
    let code = exec(cmd);
    let _ = std::fs::remove_file(&rsp);
    code
}

fn exec(mut cmd: Command) -> Result<ExitCode> {
    let status = cmd
        .status()
        .with_context(|| format!("failed to run {:?}", cmd.get_program()))?;
    Ok(ExitCode::from(
        status.code().unwrap_or(1).clamp(0, 255) as u8
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn onestep_separates_two_token_compile_and_link_flags() {
        let args = s(&[
            "main.c",
            "-I",
            "inc",
            "-D",
            "FOO=1",
            "-F",
            "/Frameworks",
            "-L",
            "/lib/dir",
            "-l",
            "m",
            "-framework",
            "Security",
            "-target",
            "wrong-triple",
            "--target=also-wrong",
            "-O2",
            "-o",
            "app",
        ]);
        let srcs = sources(&args);
        assert_eq!(srcs, [0]);
        let compile = onestep_compile_args(&args, &srcs);
        assert_eq!(
            compile,
            s(&["-I", "inc", "-D", "FOO=1", "-F", "/Frameworks", "-O2"])
        );

        let mut linked = args.clone();
        linked[0] = "0.o".into();
        let link = onestep_link_args(linked);
        assert!(!link.contains(&"-I".into()) && !link.contains(&"inc".into()));
        assert!(!link.contains(&"-D".into()) && !link.contains(&"FOO=1".into()));
        assert!(link.contains(&"-L".into()) && link.contains(&"/lib/dir".into()));
        assert!(link.contains(&"-l".into()) && link.contains(&"m".into()));
        assert!(link.contains(&"-framework".into()) && link.contains(&"Security".into()));
        assert!(link.contains(&"-F".into()) && link.contains(&"/Frameworks".into()));
    }

    #[test]
    fn requests_libcxx_handles_joined_and_split_flags() {
        assert!(requests_libcxx(&s(&["foo.o", "-lc++", "-lc"])));
        assert!(requests_libcxx(&s(&["foo.o", "-lc++abi"])));
        assert!(requests_libcxx(&s(&["foo.o", "-l", "c++", "-l", "c"])));
        assert!(requests_libcxx(&s(&["foo.o", "-l", "c++abi"])));
        assert!(!requests_libcxx(&s(&["foo.o", "-lc", "-l", "c", "-lm"])));
        assert!(!requests_libcxx(&s(&["foo.o", "-l"])));
    }

    #[test]
    fn build_wasm_ld_command_handles_flavor_libcxx_and_wasip2() {
        let dir = std::env::temp_dir().join(format!("cp-wasm-ld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bin = dir.join("bin");
        let gcc_ld = bin.join("gcc-ld");
        std::fs::create_dir_all(&gcc_ld).unwrap();
        let rust_lld = bin.join("rust-lld");
        std::fs::write(&rust_lld, "").unwrap();

        let make_cfg = |spec: &str| Config {
            target: cross_sysroot::Target::parse(spec).unwrap(),
            sysroot: None,
            sdkroot: None,
            rust_sysroot: dir.clone(),
            rust_lld: rust_lld.clone(),
            clang: None,
        };
        let os = |v: &[&str]| -> Vec<OsString> { v.iter().map(OsString::from).collect() };
        let args_of = |cmd: &Command| -> Vec<String> {
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };

        // rustc-style invocation (leading -flavor wasm) without C++.
        let cfg1 = make_cfg("wasm32-wasip1");
        let cmd = build_wasm_ld_command(&cfg1, &os(&["-flavor", "wasm", "a.o", "-l", "c"]), None);
        assert_eq!(Path::new(cmd.get_program()), rust_lld);
        assert_eq!(args_of(&cmd), s(&["-flavor", "wasm", "a.o", "-l", "c"]));

        // rustc-style invocation with C++ inserts -L right after -flavor wasm.
        let libcxx = Path::new("/cache/libcxx");
        let cmd = build_wasm_ld_command(
            &cfg1,
            &os(&["-flavor", "wasm", "a.o", "-l", "c++"]),
            Some(libcxx),
        );
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-l", "c++"])
        );

        // Direct invocation without leading -flavor wasm prepends it.
        let cmd = build_wasm_ld_command(&cfg1, &os(&["a.o", "-lc++"]), Some(libcxx));
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-lc++"])
        );

        // wasm32-wasip2 delegates to sibling wasm-component-ld when present.
        let wcld = bin.join(if cfg!(windows) {
            "wasm-component-ld.exe"
        } else {
            "wasm-component-ld"
        });
        std::fs::write(&wcld, "").unwrap();
        let cfg2 = make_cfg("wasm32-wasip2");
        let cmd = build_wasm_ld_command(
            &cfg2,
            &os(&["-flavor", "wasm", "a.o", "-l", "c++"]),
            Some(libcxx),
        );
        assert_eq!(Path::new(cmd.get_program()), wcld);
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-l", "c++"])
        );
        let path_env = cmd
            .get_envs()
            .find_map(|(k, v)| (k == "PATH").then_some(v?))
            .expect("PATH should be set with gcc-ld");
        let first = std::env::split_paths(path_env).next().unwrap();
        assert_eq!(first, gcc_ld);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
