use anyhow::Result;

use super::{LinkEnv, compiler_builtins, defaults, is_driver_only, is_relocatable, path};

/// A build system's own link line (`cc x.o -o x.wasm`), with rustup's
/// self-contained wasi-libc as the C library. rustc links WASI through our
/// `wasm-ld` wrapper instead.
pub(super) fn args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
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
        } else if a == "-l" {
            if let Some(lib) = it.next()
                && !matches!(lib.as_str(), "m" | "pthread")
            {
                user.push("-l".into());
                user.push(lib.clone());
            }
        } else if matches!(a, "-lm" | "-lpthread") {
            // wasi-libc folds libm and libpthread into libc.a.
        } else if !matches!(a, "-shared" | "-pie" | "-no-pie" | "-rdynamic") && !is_driver_only(a) {
            user.push(a.into());
        }
    }
    let relocatable = is_relocatable(&user);
    let mut out = vec!["-flavor".to_string(), "wasm".to_string()];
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
