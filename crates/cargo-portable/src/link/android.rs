use anyhow::{Context, Result};

use super::{
    LinkEnv, compiler_builtins_in, defaults, gnu_common, has_dynamic_linker, is_relocatable,
};

pub(super) fn args(env: &LinkEnv, args: &[String], api: u32) -> Result<Vec<String>> {
    let (start, libs) = defaults(args);
    let mut user = Vec::new();
    let (shared, is_static) = gnu_common(args, &mut user);
    let dirs = env
        .extra_lib_dirs
        .iter()
        .map(|d| format!("-L{}", d.display()));
    if is_relocatable(&user) {
        user.extend(dirs);
        return Ok(user);
    }
    let root = env.sysroot.context("missing portable Android sysroot")?;
    let lib = cross_sysroot::android::lib_dir(root, env.target);
    let platform = lib.join(api.to_string());
    anyhow::ensure!(
        !is_static,
        "portable Android has no static libc; link dynamically or use the Android NDK"
    );
    let page = match env.target.arch() {
        "aarch64" | "x86_64" => 16384,
        _ => 4096,
    };
    let mut out = vec![
        format!("-L{}", platform.display()),
        format!("-L{}", lib.display()),
    ];
    out.extend(dirs);
    if !super::linker_flags(&user).any(|a| a == "--eh-frame-hdr") {
        out.push("--eh-frame-hdr".into());
    }
    let (begin, end) = if shared {
        ("crtbegin_so.o", "crtend_so.o")
    } else {
        anyhow::ensure!(
            !super::linker_flags(&user).any(|a| a == "--no-pie" || a == "-no-pie"),
            "Android requires PIE executables; remove -no-pie"
        );
        if !has_dynamic_linker(&user) {
            let linker = cross_sysroot::android::linker(env.target);
            out.push(format!("--dynamic-linker={linker}"));
        }
        if !super::linker_flags(&user).any(|a| a == "-pie" || a == "--pie") {
            out.push("-pie".into());
        }
        ("crtbegin_dynamic.o", "crtend_android.o")
    };
    if start {
        out.push(platform.join(begin).display().to_string());
    }
    out.extend(user);
    out.extend(
        env.late_lib_dirs
            .iter()
            .map(|d| format!("-L{}", d.display())),
    );
    if libs {
        if env.cxx {
            out.push("-lc++".into());
        }
        // Older exported wrappers predate the separate personality archive.
        out.extend(compiler_builtins_in(env.rust_libdir, env.android_runtime));
        out.extend(["-lunwind", "-ldl", "-lc", "-lm"].map(String::from));
    }
    if start {
        out.push(platform.join(end).display().to_string());
    }
    out.extend(
        [
            "--exclude-libs=libunwind.a",
            "--hash-style=both",
            "-z",
            "defs",
            "-z",
            "relro",
            "-z",
            "now",
            "-z",
        ]
        .map(String::from),
    );
    out.push(format!("max-page-size={page}"));
    Ok(out)
}
