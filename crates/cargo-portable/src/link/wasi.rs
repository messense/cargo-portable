use anyhow::Result;

use super::{
    LinkArg, LinkArgs, LinkEnv, LinkOption, compiler_builtins, defaults, is_driver_only,
    is_relocatable, path, replace_option,
};

/// A build system's own link line (`cc x.o -o x.wasm`), with rustup's
/// self-contained wasi-libc as the C library. rustc links WASI through our
/// `wasm-ld` wrapper instead.
pub(super) fn args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let (start, libs) = defaults(args);
    let sc = env.rust_libdir.join("self-contained");
    let mut user = Vec::new();
    for arg in LinkArgs::new(args) {
        match arg {
            LinkArg::Driver("-shared" | "-pie" | "-no-pie" | "-rdynamic") => {}
            LinkArg::Driver(a) if is_driver_only(a) => {}
            LinkArg::Driver(a) | LinkArg::Linker(a) => user.push(a.into()),
        }
    }
    // wasi-libc folds libm and libpthread into libc.a.
    for lib in ["m", "pthread"] {
        replace_option(&mut user, LinkOption::Library(lib), None);
    }
    let relocatable = is_relocatable(&user);
    let mut out = Vec::new();
    // WASIp3's libc switches stacks between tasks without shared memory.
    if env.target.triple == "wasm32-wasip3" && !relocatable {
        out.push("--cooperative-threading".into());
    }
    if env.target.is_wasi_threads() && !relocatable {
        for flag in ["--import-memory", "--export-memory", "--shared-memory"] {
            if !user.iter().any(|a| a == flag) {
                out.push(flag.into());
            }
        }
        if !user
            .iter()
            .any(|a| a == "--max-memory" || a.starts_with("--max-memory="))
        {
            out.push("--max-memory=1073741824".into());
        }
    }
    if start && !relocatable {
        out.push(path(sc.join("crt1-command.o")));
    }
    out.push(format!("-L{}", sc.display()));
    out.extend(
        env.extra_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    if libs && !relocatable {
        if env.cxx {
            out.push("-lc++".into());
        }
        out.push("-lc".into());
        out.extend(compiler_builtins(env));
    }
    Ok(out)
}
