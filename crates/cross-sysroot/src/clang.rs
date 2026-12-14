//! Clang discovery and the compile command line. The include directories
//! follow zig's `LibCDirs.detectFromBuilding`, and the libc++ defines its
//! `libcxx.zig` (`addCxxArgs`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{Result, bail};

use crate::{Libc, Target, cache, data};

/// A clang driver: a stock clang, or zig's bundled one run as `zig clang`.
pub struct Clang {
    pub exe: PathBuf,
    /// For zig, `<zig lib dir>/include`: clang's builtin headers
    /// (`stddef.h`, `stdarg.h`, the intrinsics), which `zig clang` cannot
    /// find on its own because zig has no clang resource directory.
    pub zig_builtins: Option<PathBuf>,
    version: OnceLock<String>,
}

impl Clang {
    /// A clang driver at `exe`; runs `zig env` when it is zig.
    pub fn new(exe: PathBuf) -> Result<Self> {
        let is_zig = exe
            .file_stem()
            .is_some_and(|s| s.eq_ignore_ascii_case("zig"));
        let zig_builtins = if is_zig {
            Some(zig_lib_dir(&exe)?.join("include"))
        } else {
            None
        };
        Ok(Self::from_parts(exe, zig_builtins, None))
    }

    /// A clang driver already resolved, with its `version()` line if known,
    /// so using it runs nothing but clang itself.
    pub fn from_parts(
        exe: PathBuf,
        zig_builtins: Option<PathBuf>,
        version: Option<String>,
    ) -> Self {
        Self {
            exe,
            zig_builtins,
            version: version.map(OnceLock::from).unwrap_or_default(),
        }
    }

    /// A command running the clang driver, with no arguments yet.
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.exe);
        if self.zig_builtins.is_some() {
            cmd.arg("clang");
        }
        cmd
    }

    /// The flags that point clang at the target and the pack's headers:
    /// the target OS's part, and for C++ the libcxx part.
    pub fn target_flags(&self, target: &Target, libcxx: Option<&Path>) -> Result<Vec<String>> {
        let shims = match target.libc {
            Libc::Darwin => Some(darwin_shims()?),
            _ => None,
        };
        Ok(target_flags(
            &data::part(target.pack_part())?,
            libcxx,
            target,
            self.zig_builtins.as_deref(),
            shims.as_deref(),
        ))
    }

    /// `clang --version`'s first line, for cache keys.
    pub fn version(&self) -> Result<String> {
        if let Some(v) = self.version.get() {
            return Ok(v.clone());
        }
        let out = crate::toolchain::output(self.command().arg("--version"))?;
        let line = out.lines().next().unwrap_or_default().to_string();
        Ok(self.version.get_or_init(|| line).clone())
    }

    /// A clang command for `target` with the header pack's include
    /// directories, ready to receive the user's compile arguments.
    pub fn compile_command(&self, target: &Target, cxx: bool) -> Result<Command> {
        if cxx {
            self.check_cxx_version(target)?;
        }
        let libcxx = if cxx {
            Some(data::part("libcxx")?)
        } else {
            None
        };
        let mut cmd = self.command();
        cmd.args(self.target_flags(target, libcxx.as_deref())?);
        Ok(cmd)
    }

    /// The header pack's libc++ supports clang 20 and Apple clang 17 (Xcode 26)
    /// or newer, and warns on every C++ compile with older ones.
    pub fn check_cxx_version(&self, target: &Target) -> Result<()> {
        if target.libc == Libc::Wasi {
            bail!("C++ for {target} is not supported yet; only C is");
        }
        let line = self.version()?;
        if let Some((apple, major)) = parse_version(&line) {
            let min = if apple { 17 } else { 20 };
            if major < min {
                let kind = if apple { "Apple clang" } else { "clang" };
                bail!(
                    "compiling C++ for {target} needs {kind} {min} or newer for libc++, but {} is `{line}`; \
                     install a newer clang (or zig 0.15 or newer) or set CLANG to one",
                    self.exe.display()
                );
            }
        }
        Ok(())
    }
}

/// zig's lib directory, from `zig env` (JSON before zig 0.14, ZON since).
fn zig_lib_dir(zig: &Path) -> Result<PathBuf> {
    let out = crate::toolchain::output(Command::new(zig).arg("env"))?;
    match parse_zig_lib_dir(&out) {
        Some(dir) => Ok(dir),
        None => bail!("`{} env` printed no lib_dir:\n{out}", zig.display()),
    }
}

fn parse_zig_lib_dir(env: &str) -> Option<PathBuf> {
    let line = env.lines().find(|l| l.contains("lib_dir"))?;
    let (_, rest) = line.split_once(['=', ':'])?;
    let value = rest
        .trim()
        .trim_end_matches(',')
        .strip_prefix('"')?
        .strip_suffix('"')?;
    Some(PathBuf::from(value.replace("\\\\", "\\")))
}

/// The `zig` executable of the `ziglang` Python package, if `python3` has it.
fn python_ziglang() -> Option<PathBuf> {
    let python = ["python3", "python"]
        .into_iter()
        .find_map(crate::toolchain::which)?;
    let dir = crate::toolchain::output(Command::new(python).args([
        "-c",
        "import os, ziglang; print(os.path.dirname(ziglang.__file__))",
    ]))
    .ok()?;
    let dir = PathBuf::from(dir.trim());
    ["zig", "zig.exe"]
        .into_iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
}

/// Find clang: `$CLANG` (a clang, or a `zig` to run as `zig clang`), then the
/// newest `clang-NN` on `PATH`, then `clang`, then `zig`, then the `ziglang`
/// Python package's zig.
pub fn find(target: &Target) -> Result<Clang> {
    Clang::new(find_exe(target)?)
}

fn find_exe(target: &Target) -> Result<PathBuf> {
    if let Some(c) = std::env::var_os("CLANG").filter(|c| !c.is_empty()) {
        return Ok(PathBuf::from(c));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut best: Option<(u32, PathBuf)> = None;
    for dir in std::env::split_paths(&path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let stem = name.strip_suffix(".exe").unwrap_or(&name);
            if let Some(v) = stem
                .strip_prefix("clang-")
                .and_then(|v| v.parse::<u32>().ok())
                && best.as_ref().is_none_or(|b| v > b.0)
            {
                best = Some((v, e.path()));
            }
        }
    }
    if let Some((_, p)) = best {
        return Ok(p);
    }
    if let Some(p) = crate::toolchain::which("clang") {
        return Ok(p);
    }
    if let Some(p) = crate::toolchain::which("zig").or_else(python_ziglang) {
        return Ok(p);
    }
    bail!(
        "compiling C or C++ for {target} needs clang, which was not found; install clang \
         (any version, for example `apt install clang` or `brew install llvm`) or zig \
         (for example `pip install ziglang`), or set CLANG to its path"
    )
}

fn glibc_arch(arch: &str) -> &str {
    match arch {
        "x86_64" | "i686" | "i586" => "x86",
        a if a.starts_with("arm") || a.starts_with("thumb") => "arm",
        a if a.starts_with("riscv") => "riscv",
        "powerpc64le" | "powerpc64" | "powerpc" => "powerpc",
        "loongarch64" => "loongarch",
        a => a,
    }
}

fn musl_arch(arch: &str) -> &str {
    match arch {
        "i686" | "i586" => "x86",
        a if a.starts_with("arm") || a.starts_with("thumb") => "arm",
        "powerpc64le" => "powerpc64",
        "riscv64gc" => "riscv64",
        a => a,
    }
}

/// zig's arch name in BSD header directories.
fn bsd_arch(arch: &str) -> &str {
    match arch {
        "i686" | "i586" => "x86",
        "riscv64gc" => "riscv64",
        a if a.starts_with("arm") => "arm",
        a => a,
    }
}

/// zig's ABI in BSD header directories: `none`, except on 32-bit ARM and
/// powerpc, whose directories differ per OS; `generic-*` covers them.
fn bsd_abi(arch: &str) -> &str {
    if arch.starts_with("arm") {
        "eabihf"
    } else {
        "none"
    }
}

/// The libc include directories for `target` in its OS's part of the
/// header pack, most specific first.
pub fn libc_include_dirs(libc: &Path, target: &Target) -> Vec<PathBuf> {
    let inc = libc.join("include");
    let arch = target.arch();
    let names: Vec<String> = match target.libc {
        Libc::Glibc(_) => {
            let a = glibc_arch(arch);
            vec![
                format!("{a}-linux-gnu"),
                "generic-glibc".into(),
                format!("{a}-linux-any"),
                "any-linux-any".into(),
            ]
        }
        Libc::Musl => vec![
            format!("{}-linux-musl", musl_arch(arch)),
            "generic-musl".into(),
            format!("{}-linux-any", glibc_arch(arch)),
            "any-linux-any".into(),
        ],
        Libc::Darwin => vec!["any-darwin-any".into()],
        Libc::Mingw => vec!["any-windows-any".into()],
        Libc::Wasi => vec!["wasm-wasi-musl".into(), "generic-musl".into()],
        Libc::Bsd(os, ..) => {
            let os = match os {
                crate::Bsd::FreeBsd => "freebsd",
                crate::Bsd::NetBsd => "netbsd",
                crate::Bsd::OpenBsd => "openbsd",
            };
            vec![
                format!("{}-{os}-{}", bsd_arch(arch), bsd_abi(arch)),
                format!("generic-{os}"),
            ]
        }
    };
    names
        .into_iter()
        .map(|n| inc.join(n))
        .filter(|d| d.is_dir())
        .collect()
}

/// libc++ configuration defines, shared by user code and the libc++ build.
pub fn libcxx_defines(target: &Target) -> Vec<String> {
    let mut d: Vec<String> = [
        "-D_LIBCPP_ABI_VERSION=1",
        "-D_LIBCPP_ABI_NAMESPACE=__1",
        "-D_LIBCPP_HAS_THREADS=1",
        "-D_LIBCPP_HAS_MONOTONIC_CLOCK",
        "-D_LIBCPP_HAS_TERMINAL",
        "-D_LIBCXXABI_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_DISABLE_VISIBILITY_ANNOTATIONS",
        "-D_LIBCPP_HAS_VENDOR_AVAILABILITY_ANNOTATIONS=0",
        "-D_LIBCPP_HAS_FILESYSTEM=1",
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
    d.push(format!(
        "-D_LIBCPP_HAS_MUSL_LIBC={}",
        u8::from(target.libc == Libc::Musl)
    ));
    if target.is_elf() {
        d.push("-D_LIBCPP_HAS_TIME_ZONE_DATABASE".into());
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

fn target_flags(
    libc: &Path,
    libcxx: Option<&Path>,
    target: &Target,
    builtins: Option<&Path>,
    shims: Option<&Path>,
) -> Vec<String> {
    let mut f = vec![
        format!("--target={}", target.clang_triple()),
        "-nostdlibinc".to_string(),
    ];
    if let Some(libcxx) = libcxx {
        // libc++'s headers wrap the libc ones, so they must come first.
        f.push("-nostdinc++".into());
        for d in ["libcxx/include", "libcxxabi/include"] {
            f.push("-isystem".into());
            f.push(libcxx.join(d).display().to_string());
        }
        f.extend(libcxx_defines(target));
    }
    // The builtin headers (stddef.h, stdarg.h, ...) go between libc++ and
    // libc: libc++'s stddef.h `#include_next`s the builtin one, and macOS's
    // own stddef.h, found first, would leave size_t undefined. A stock clang
    // searches its resource directory after every -isystem directory, so the
    // libc ones go after it with -idirafter; zig's come from `builtins`.
    for d in builtins.into_iter().chain(shims) {
        f.push("-isystem".into());
        f.push(d.display().to_string());
    }
    for d in libc_include_dirs(libc, target) {
        f.push("-idirafter".into());
        f.push(d.display().to_string());
    }
    match target.libc {
        Libc::Glibc(v) => f.push(format!("-D__GLIBC_MINOR__={}", v.minor)),
        // zig's mingw headers default to UCRT, which gnullvm links; Rust's
        // windows-gnu links the system msvcrt.dll, which these headers call
        // version 0x600.
        Libc::Mingw if !target.is_gnullvm() => f.push("-D__MSVCRT_VERSION__=0x600".into()),
        // clang compiles for the BSDs without PIC unless told, but their
        // executables link as PIE, as rustc's do. -fPIC, which shared
        // libraries need, still wins when given.
        Libc::Bsd(..) => f.push("-fPIE".into()),
        _ => {}
    }
    f
}

/// `(is Apple clang, major version)` from `clang --version`'s first line.
fn parse_version(line: &str) -> Option<(bool, u32)> {
    let rest = line.split("clang version ").nth(1)?;
    let major = rest.split(['.', ' ']).next()?.parse().ok()?;
    Some((line.contains("Apple"), major))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clang_versions() {
        assert_eq!(
            parse_version("Ubuntu clang version 18.1.3 (1ubuntu1)"),
            Some((false, 18))
        );
        assert_eq!(
            parse_version("Debian clang version 19.1.7 (3+b1)"),
            Some((false, 19))
        );
        assert_eq!(
            parse_version("Apple clang version 17.0.0 (clang-1700.0.13.5)"),
            Some((true, 17))
        );
        assert_eq!(parse_version("clang version 20.1.8"), Some((false, 20)));
        assert_eq!(parse_version("something else"), None);
    }

    #[test]
    fn parses_zig_env() {
        let zon = ".{\n    .zig_exe = \"/z/bin/zig\",\n    .lib_dir = \"/z/lib/zig\",\n}";
        assert_eq!(parse_zig_lib_dir(zon), Some(PathBuf::from("/z/lib/zig")));
        let json = "{\n \"zig_exe\": \"C:\\\\z\\\\zig.exe\",\n \"lib_dir\": \"C:\\\\z\\\\lib\",\n}";
        assert_eq!(parse_zig_lib_dir(json), Some(PathBuf::from("C:\\z\\lib")));
    }

    #[test]
    fn libcxx_headers_come_before_libc_headers() {
        let pack = std::env::temp_dir().join("cross-sysroot-test-pack");
        for d in [
            "include/aarch64-linux-gnu",
            "include/generic-glibc",
            "include/any-linux-any",
        ] {
            std::fs::create_dir_all(pack.join(d)).unwrap();
        }
        let t = Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
        let f = target_flags(
            &pack,
            Some(Path::new("/libcxx")),
            &t,
            Some(Path::new("/zig/lib/include")),
            None,
        );
        let pos = |s: &str| f.iter().position(|a| a.ends_with(s)).unwrap();
        assert!(pos("libcxx/include") < pos("/zig/lib/include"));
        assert!(pos("/zig/lib/include") < pos("aarch64-linux-gnu"));
        assert!(pos("aarch64-linux-gnu") < pos("generic-glibc"));
        assert!(f.contains(&"-D__GLIBC_MINOR__=28".to_string()));
        assert!(
            !target_flags(&pack, None, &t, None, None)
                .iter()
                .any(|a| a.contains("libcxx"))
        );
    }
}
