//! Target include paths, libc++ defines, Darwin shims, and ABI compile flags.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::Clang;
use super::vfs::{glibc_vfs_overlay, msvc_vfs_overlay, windows_vfs_overlay};
use crate::target::arm_or_thumb;
use crate::{Bsd, Libc, Target, cache, data, libcxx::Pack};

/// Clang flags `bindgen` (`BINDGEN_EXTRA_CLANG_ARGS_<target>`) needs to parse
/// C headers for `target`. Works with a resolved [`Clang`] (carrying zig
/// builtins and `--no-default-config` support) or with `clang = None` when
/// only `libclang` (for example via `LIBCLANG_PATH`) is present.
pub fn bindgen_args(
    target: &Target,
    clang: Option<&Clang>,
    sdkroot: Option<&Path>,
) -> Result<Vec<String>> {
    target_flags_for(target, clang, None, sdkroot, false)
}

pub(super) fn target_flags_for(
    target: &Target,
    clang: Option<&Clang>,
    libcxx: Option<(&Path, Pack)>,
    sdkroot: Option<&Path>,
    codegen: bool,
) -> Result<Vec<String>> {
    let libc = match target.libc {
        Libc::Android(api) if crate::android::portable_for(target)? => {
            let root = crate::android::portable_root(target, api)?;
            return Ok(crate::android::portable_flags(target, &root));
        }
        Libc::Android(api) => {
            let root = crate::android::locate(api)?;
            return Ok(vec![
                format!("--target={}", target.clang_triple()),
                format!("--sysroot={}", root.display()),
            ]);
        }
        Libc::Msvc => crate::msvc_sdk::locate(target)?,
        _ => data::part_for(target, target.pack_part())?,
    };
    let libc = if libc.is_absolute() {
        libc
    } else {
        std::path::absolute(&libc)?
    };
    // An old local pack would silently supply x86 register and context layouts.
    if target.arch() == "sparcv9" {
        anyhow::ensure!(
            libc.join("include/sparcv9-illumos/sys/mcontext.h")
                .is_file(),
            "missing SPARC headers for {target}; update the illumos header pack"
        );
    }
    let shims = match target.libc {
        Libc::Darwin => Some(darwin_shims()?),
        _ => None,
    };
    let vfs_overlay = match target.libc {
        Libc::Glibc(v) if !target.is_hurd() => glibc_vfs_overlay(&libc, v, target.arch())?,
        _ if cfg!(windows) => None,
        Libc::Mingw => windows_vfs_overlay(&libc)?,
        Libc::Msvc => {
            let dirs = crate::msvc_sdk::INCLUDE_DIRS.map(|d| libc.join(d));
            Some(msvc_vfs_overlay(&dirs)?)
        }
        _ => None,
    };
    let mut flags = build_target_flags(
        target,
        &TargetFlagOptions {
            libc: &libc,
            libcxx,
            builtins: clang.and_then(|c| c.zig_builtins.as_deref()),
            shims: shims.as_deref(),
            vfs_overlay: vfs_overlay.as_deref(),
            sdkroot,
            no_default_config: clang.is_some_and(Clang::supports_no_default_config),
            no_stack_protector: codegen
                && target.bsd() == Some(crate::Bsd::OpenBsd)
                && target.arch() == "aarch64"
                && clang.is_some_and(Clang::crashes_on_openbsd_stack_guard),
            codegen,
        },
    );
    if target.triple == "x86_64-unknown-linux-gnumsan" {
        // libc++ and user code need the public MSan interface even when
        // Clang ships without compiler-rt. Prefer the driver's own headers.
        let dir = cache::entry(&format!("glibc/msan-{}", crate::VERSION), |out| {
            let include = out.join("sanitizer");
            std::fs::create_dir(&include)?;
            static HEADERS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/sanitizer.rs"));
            for &(name, bytes) in HEADERS {
                std::fs::write(include.join(name), bytes)?;
            }
            Ok(())
        })?;
        flags.extend(["-idirafter".into(), dir.display().to_string()]);
    }
    Ok(flags)
}

fn glibc_arch(arch: &str) -> &str {
    match arch {
        "x86_64" | "i686" | "i586" => "x86",
        "aarch64_be" => "aarch64",
        a if a.starts_with("mips") => "mips",
        a if arm_or_thumb(a) => "arm",
        a if a.starts_with("riscv") => "riscv",
        "powerpc64le" | "powerpc64" | "powerpc" => "powerpc",
        "sparc64" => "sparc",
        "loongarch64" => "loongarch",
        a => a,
    }
}

/// zig's arch name in BSD header directories.
fn bsd_headers(os: Bsd, arch: &str) -> (&str, &'static str) {
    match (os, arch) {
        (_, "i686" | "i586") => ("x86", "none"),
        (_, "riscv64gc") => ("riscv64", "none"),
        (Bsd::FreeBsd, "powerpc" | "powerpc64le") => ("powerpc64", "none"),
        (Bsd::FreeBsd, "armv6" | "armv7") => ("arm", "eabihf"),
        (Bsd::NetBsd, "armv6" | "armv7") => ("arm", "eabi"),
        (Bsd::NetBsd, "mipsel") => ("mips", "eabi"),
        (Bsd::NetBsd, "aarch64_be") => ("aarch64", "none"),
        (Bsd::NetBsd, "powerpc") => ("powerpc", "eabi"),
        (Bsd::OpenBsd, "powerpc") => ("powerpc", "eabihf"),
        _ => (arch, "none"),
    }
}

/// The libc include directories for `target` in its OS's part of the
/// header pack, most specific first.
pub fn libc_include_dirs(libc: &Path, target: &Target) -> Vec<PathBuf> {
    // The MSVC SDK keeps them under its root, in `xwin splat`'s layout.
    let inc = match target.libc {
        Libc::Android(_) => libc.join("usr/include"),
        Libc::Msvc => libc.to_path_buf(),
        Libc::Ohos => libc.join("include/ohos"),
        _ => libc.join("include"),
    };
    let arch = target.arch();
    let names: Vec<String> = match target.libc {
        Libc::Android(_) => vec![
            crate::android::ndk_triple(target).replacen("armv7a-", "arm-", 1),
            String::new(),
        ],
        Libc::Glibc(_) if target.is_hurd() => vec![format!("{arch}-hurd-gnu")],
        Libc::Glibc(_) => {
            let a = glibc_arch(arch);
            vec![
                format!("{a}-linux-gnu"),
                "generic-glibc".into(),
                format!("{a}-linux-any"),
                "any-linux-any".into(),
            ]
        }
        Libc::Ohos => vec![
            target.arch_family().into(),
            "generic".into(),
            "public".into(),
            format!("{}-linux-any", glibc_arch(arch)),
            "any-linux-any".into(),
        ],
        Libc::Musl => vec![
            format!("{}-linux-musl", target.arch_family()),
            "generic-musl".into(),
            format!("{}-linux-any", glibc_arch(arch)),
            "any-linux-any".into(),
        ],
        Libc::Darwin => vec!["any-darwin-any".into()],
        Libc::Mingw => vec!["any-windows-any".into()],
        Libc::Msvc => crate::msvc_sdk::INCLUDE_DIRS.map(String::from).into(),
        Libc::Wasi => vec!["wasm-wasi-musl".into(), "generic-musl".into()],
        Libc::Bsd(Bsd::DragonFly, ..) => vec!["dragonfly".into()],
        Libc::Bsd(os, ..) => {
            let (machine, abi) = bsd_headers(os, arch);
            let os = target.pack_part();
            vec![format!("{machine}-{os}-{abi}"), format!("generic-{os}")]
        }
        // The compatibility headers use #include_next to reach POSIX.
        Libc::Haiku => [
            "compatibility/gnu",
            "compatibility/bsd",
            "posix",
            "os",
            "os/support",
            "os/kernel",
            "os/storage",
            "os/net",
            "config",
            "",
        ]
        .map(|dir| format!("haiku/{dir}"))
        .into(),
        // The headers of the illumos sysroot, for both illumos and Solaris.
        Libc::Solarish(_) if arch == "sparcv9" => vec!["sparcv9-illumos".into(), "illumos".into()],
        Libc::Solarish(_) => vec![target.pack_part().into()],
    };
    names
        .into_iter()
        .map(|n| inc.join(n))
        .filter(|d| d.is_dir())
        .collect()
}

/// Current libc++ configuration defines, shared by user code and the libc++ build.
pub fn libcxx_defines(target: &Target) -> Vec<String> {
    let wasi = target.libc == Libc::Wasi;
    let has_threads = !wasi || target.is_wasi_threads();
    let has_filesystem = !wasi;
    let mut d: Vec<String> = [
        "-D_LIBCPP_ABI_VERSION=1",
        "-D_LIBCPP_ABI_NAMESPACE=__1",
        "-D_LIBCPP_HAS_MONOTONIC_CLOCK",
        "-D_LIBCPP_HAS_TERMINAL",
        "-D_LIBCXXABI_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_HAS_VENDOR_AVAILABILITY_ANNOTATIONS=0",
        "-D_LIBCPP_HAS_RANDOM_DEVICE",
        "-D_LIBCPP_HAS_LOCALIZATION",
        "-D_LIBCPP_HAS_UNICODE",
        "-D_LIBCPP_HAS_WIDE_CHARACTERS",
        "-D_LIBCPP_HAS_NO_STD_MODULES",
        "-D_LIBCPP_PSTL_BACKEND_SERIAL",
        "-D_LIBCPP_HARDENING_MODE=_LIBCPP_HARDENING_MODE_NONE",
        "-D_LIBCPP_ASSERTION_SEMANTIC_DEFAULT=_LIBCPP_ASSERTION_SEMANTIC_IGNORE",
    ]
    .map(String::from)
    .into();
    d.push(format!("-D_LIBCPP_HAS_THREADS={}", u8::from(has_threads)));
    d.push(format!(
        "-D_LIBCPP_HAS_FILESYSTEM={}",
        u8::from(has_filesystem)
    ));
    d.push(format!(
        "-D_LIBCPP_HAS_MUSL_LIBC={}",
        u8::from(matches!(target.libc, Libc::Musl | Libc::Ohos | Libc::Wasi))
    ));
    if target.is_elf() {
        d.push("-D_LIBCPP_HAS_TIME_ZONE_DATABASE".into());
    }
    d
}

// libc++ 18 tests for the presence of these macros, not their numeric value.
fn libcxx18_defines(target: &Target) -> Vec<String> {
    let mut d: Vec<String> = [
        "-D_LIBCPP_ABI_VERSION=1",
        "-D_LIBCPP_ABI_NAMESPACE=__1",
        "-D_LIBCXXABI_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_HAS_NO_VENDOR_AVAILABILITY_ANNOTATIONS",
        "-D_LIBCPP_PSTL_CPU_BACKEND_SERIAL",
        "-D_LIBCPP_HARDENING_MODE=_LIBCPP_HARDENING_MODE_NONE",
    ]
    .map(String::from)
    .into();
    if matches!(target.libc, Libc::Musl | Libc::Ohos | Libc::Wasi) {
        d.push("-D_LIBCPP_HAS_MUSL_LIBC".into());
    }
    if target.libc == Libc::Mingw && !target.is_gnullvm() {
        // libc++ 18 includes ctype.h before sdkddkver.h. Make the SDK's
        // Vista constant available to its msvcrt declaration guards when
        // a caller passes -D_WIN32_WINNT=_WIN32_WINNT_VISTA (RocksDB).
        d.push("-D_WIN32_WINNT_VISTA=0x0600".into());
    }
    if target.libc == Libc::Wasi {
        d.push("-D_LIBCPP_HAS_NO_FILESYSTEM".into());
        if !target.is_wasi_threads() {
            d.push("-D_LIBCPP_HAS_NO_THREADS".into());
        }
    }
    d
}

/// macOS's math.h defines INFINITY and NAN through float.h's
/// `__need_infinity_nan` when modules are on (C++20 and later). clang before
/// 22 ignores it, and libc++'s guarded float.h skips it on a second include,
/// so this math.h, searched between libc++'s and the SDK's, fills them in
/// with clang's own definitions.
const DARWIN_MATH_H: &str = "\
#include_next <math.h>
#ifndef INFINITY
#define INFINITY (__builtin_inff())
#endif
#ifndef NAN
#define NAN (__builtin_nanf(\"\"))
#endif
";

fn darwin_shims() -> Result<PathBuf> {
    let key = format!("darwin/include-{}", cache::hash(DARWIN_MATH_H.as_bytes()));
    cache::entry(&key, |out| {
        Ok(std::fs::write(out.join("math.h"), DARWIN_MATH_H)?)
    })
}

pub(super) struct TargetFlagOptions<'a> {
    pub(super) libc: &'a Path,
    pub(super) libcxx: Option<(&'a Path, Pack)>,
    pub(super) builtins: Option<&'a Path>,
    pub(super) shims: Option<&'a Path>,
    pub(super) vfs_overlay: Option<&'a Path>,
    pub(super) sdkroot: Option<&'a Path>,
    pub(super) no_default_config: bool,
    /// Turn off OpenBSD's default stack protector, which Clang cannot
    /// compile for every target.
    pub(super) no_stack_protector: bool,
    pub(super) codegen: bool,
}

pub(crate) fn add_libcxx_flags(f: &mut Vec<String>, target: &Target, dir: &Path, pack: Pack) {
    let libcxx = pack.root(dir);
    // libc++'s headers wrap the libc ones, so they must come first.
    f.push("-nostdinc++".into());
    for d in ["libcxx/include", "libcxxabi/include"] {
        f.push("-isystem".into());
        f.push(libcxx.join(d).display().to_string());
    }
    f.extend(match pack {
        Pack::Current => libcxx_defines(target),
        Pack::V18 => libcxx18_defines(target),
    });
}

pub(super) fn build_target_flags(target: &Target, opts: &TargetFlagOptions<'_>) -> Vec<String> {
    let mut f = Vec::new();
    if opts.no_default_config {
        f.push("--no-default-config".into());
    }
    f.push(format!("--target={}", target.clang_triple()));
    f.push("-nostdlibinc".into());
    if let Some((dir, pack)) = opts.libcxx {
        add_libcxx_flags(&mut f, target, dir, pack);
    }
    // The builtin headers (stddef.h, stdarg.h, ...) go between libc++ and
    // libc: libc++'s stddef.h `#include_next`s the builtin one, and macOS's
    // own stddef.h, found first, would leave size_t undefined. Stock clang
    // searches its resource directory after every -isystem directory and
    // before -Xclang -internal-[externc-]isystem, while user -idirafter
    // (such as macOS SDKROOT/usr/include) comes after that. Glibc headers
    // need -internal-externc-isystem for implicit `extern "C"` in C++.
    for d in opts.builtins.into_iter().chain(opts.shims) {
        f.push("-isystem".into());
        f.push(d.display().to_string());
    }
    if let Some(vfs) = opts.vfs_overlay {
        f.push("-ivfsoverlay".into());
        f.push(vfs.display().to_string());
    }
    let libc_flag = match target.libc {
        Libc::Glibc(_) => "-internal-externc-isystem",
        _ => "-internal-isystem",
    };
    for d in libc_include_dirs(opts.libc, target) {
        f.extend([
            "-Xclang".into(),
            libc_flag.into(),
            "-Xclang".into(),
            d.display().to_string(),
        ]);
    }
    if target.libc == Libc::Darwin
        && let Some(sdk) = opts.sdkroot
    {
        f.extend([
            "-iframework".into(),
            sdk.join("System/Library/Frameworks").display().to_string(),
            "-idirafter".into(),
            sdk.join("usr/include").display().to_string(),
        ]);
    }
    add_abi_flags(&mut f, target, opts.codegen);
    // Rust's MSan target checks shadow memory even for bytes written by C.
    // Instrument native code (including libc++), not bindgen or the shared CRT.
    if opts.codegen && target.triple == "x86_64-unknown-linux-gnumsan" {
        f.push("-fsanitize=memory".into());
    }
    match target.libc {
        Libc::Glibc(_) if target.is_hurd() => f.push("-fPIE".into()),
        Libc::Glibc(v) => f.push(format!("-D__GLIBC_MINOR__={}", v.minor)),
        // zig's mingw headers default to UCRT, which gnullvm links; Rust's
        // windows-gnu links the system msvcrt.dll, which these headers call
        // version 0x600.
        Libc::Mingw if !target.is_gnullvm() => f.push("-D__MSVCRT_VERSION__=0x600".into()),
        // BSD executables link as PIE. Explicit -fPIC still wins.
        Libc::Bsd(..) => {
            f.push("-fPIE".into());
            if opts.no_stack_protector {
                f.push("-fno-stack-protector".into());
            }
        }
        // Haiku applications are shared ELF images, not PIEs.
        Libc::Haiku => f.push("-fPIC".into()),
        // GCC on illumos defines it; Clang knows illumos only as Solaris.
        Libc::Solarish(crate::Solarish::Illumos) => {
            f.push("-D__illumos__".into());
            // Clang's AArch64 backend lacks the Solaris OS predefines.
            if target.arch() == "aarch64" {
                f.extend(["-D__sun", "-D__unix", "-D__SVR4"].map(String::from));
            }
        }
        Libc::Wasi if opts.libcxx.is_some() => f.push("-fno-exceptions".into()),
        _ => {}
    }
    f
}

pub(crate) fn add_abi_flags(f: &mut Vec<String>, target: &Target, codegen: bool) {
    f.extend(linux_abi_flags(target).iter().map(|s| s.to_string()));
    if matches!(target.arch(), "riscv64" | "riscv64gc" | "riscv64a23") {
        let march = if target.arch() == "riscv64a23" {
            "rva23u64"
        } else {
            "rv64gc"
        };
        f.push(format!("-march={march}"));
        f.push("-mabi=lp64d".into());
        if codegen {
            f.push("-mllvm".into());
            f.push("-enable-machine-outliner=never".into());
        }
    }
    match target.libc {
        // OHOS Clang defaults to compiler-rt emulated TLS. The platform loader
        // supports ELF TLS, and LLVM's LoongArch backend requires it.
        Libc::Ohos => {
            f.push("-fno-emulated-tls".into());
            if target.arch() == "aarch64" {
                f.push("-mno-outline-atomics".into());
            } else if target.arch() == "loongarch64" {
                // Clang 20 uses its generic Linux predefines on LoongArch.
                f.extend(
                    ["-D__OHOS__=1", "-D__OHOS_FAMILY__=1", "-U__gnu_linux__"].map(String::from),
                );
            }
        }
        // GNU-driver equivalent of /Brepro: zero COFF timestamps.
        Libc::Mingw | Libc::Msvc if codegen => f.push("-mno-incremental-linker-compatible".into()),
        Libc::Wasi if target.is_wasi_threads() => {
            f.extend(["-pthread", "-matomics", "-mbulk-memory", "-D_REENTRANT"].map(String::from));
        }
        _ => {}
    }
}

pub(crate) fn linux_abi_flags(target: &Target) -> &'static [&'static str] {
    match target.arch() {
        // Rust's generic ARM baseline is v6. Clang defaults to v5 for
        // soft float (emitting legacy 64-bit sync calls) and v7 for hard float.
        // Android's ARM targets compile for the NDK's ARMv7 instead.
        "arm" if !matches!(target.libc, Libc::Android(_)) => &["-march=armv6"],
        "armv4t" => &["-march=armv4t"],
        "armeb" => &["-march=armv8-a+crc", "-mfloat-abi=soft"],
        "armv7" if target.triple == "armv7-vega-linux-gnueabihf" => {
            &["-mcpu=cortex-a7", "-mfpu=neon-vfpv4"]
        }
        "powerpc64" if target.triple.ends_with("-gnuelfv2") => &["-mabi=elfv2"],
        "thumbv7neon" if target.libc == Libc::Musl => &["-mthumb", "-mfpu=neon"],
        "armv6" if target.bsd().is_some() => &["-mfloat-abi=hard", "-mfpu=vfpv2"],
        "armv7" if target.bsd().is_some() => &["-mfloat-abi=hard", "-mfpu=vfpv3-d16"],
        "mipsel" if target.bsd() == Some(Bsd::NetBsd) => &["-march=mips32", "-msoft-float"],
        "mipsisa32r6" | "mipsisa32r6el" => &["-march=mips32r6", "-mnan=2008"],
        "mipsisa64r6" | "mipsisa64r6el" => &["-march=mips64r6", "-mnan=2008"],
        "mips" | "mipsel" if target.libc == Libc::Musl => &["-march=mips32r2", "-msoft-float"],
        "mips" | "mipsel" => &["-march=mips32r2", "-mfpxx"],
        "mips64" if target.triple == "mips64-openwrt-linux-musl" => {
            &["-march=mips64r2", "-msoft-float"]
        }
        "mips64" | "mips64el" => &["-march=mips64r2"],
        "riscv32gc" => &["-march=rv32gc", "-mabi=ilp32d"],
        // Rust uses the secure PLT, the only kind rust-lld links.
        "powerpc" if target.triple.ends_with("muslspe") => &["-msecure-plt", "-mspe"],
        "powerpc" => &["-msecure-plt"],
        // Rust's sparc-unknown-linux-gnu uses the V8+ ABI on V9 hardware.
        "sparc" => &["-mcpu=v9"],
        _ => &[],
    }
}
