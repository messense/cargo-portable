use std::path::Path;

use anyhow::Result;

use super::{
    LinkEnv, compiler_builtins, defaults, filter_atomic, gnu_common, is_relocatable, path,
    rename_lib,
};

pub(super) fn args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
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
    // Cargo's cfg(target_env = "gnu") also matches MinGW. GNU ld warns
    // about ELF-only options there, but LLD rejects -z outright.
    let mut i = 0;
    while i + 1 < user.len() {
        if user[i] == "-z"
            && matches!(
                user[i + 1].as_str(),
                "nodelete" | "now" | "relro" | "noexecstack"
            )
        {
            eprintln!(
                "cargo-portable: warning: ignoring ELF-only `-z {}` on {}",
                user[i + 1],
                env.target.triple
            );
            user.drain(i..i + 2);
        } else {
            i += 1;
        }
    }
    // MSYS2 names winpthreads libwinpthread; rust-mingw ships it as
    // libpthread.
    if !env.target.is_gnullvm() {
        rename_lib(&mut user, "winpthread", Some("-lpthread"));
    }
    filter_atomic(env, &mut user);
    let relocatable = is_relocatable(&user);
    let mut out = vec![
        "-flavor".to_string(),
        "gnu".to_string(),
        "-m".to_string(),
        emulation.to_string(),
    ];
    if !relocatable
        && !user
            .iter()
            .any(|a| a == "--insert-timestamp" || a == "--no-insert-timestamp")
    {
        out.push("--no-insert-timestamp".into());
    }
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
    if !relocatable && let Some(sr) = env.sysroot {
        out.push(path(sr.join("libportable_atomic.a")));
    }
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
        out.extend(compiler_builtins(env));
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
