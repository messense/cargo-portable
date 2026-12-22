use std::path::Path;

use anyhow::{Context, Result};
use cross_sysroot::{Bsd, GlibcVersion, Libc};

use super::{
    LinkEnv, Linker, compiler_builtins, defaults, filter_atomic, gnu_common, has_dynamic_linker,
    is_compiler_builtins, is_relocatable, path, rename_lib,
};

/// rustc passes Solaris ld's `-z ignore` and `-z record`, which are GNU
/// ld's `--as-needed` and `--no-as-needed`.
fn solaris_as_needed(user: &mut Vec<String>) {
    let mut i = 0;
    while i + 1 < user.len() {
        let flag = match (user[i].as_str(), user[i + 1].as_str()) {
            ("-z", "ignore") => "--as-needed",
            ("-z", "record") => "--no-as-needed",
            _ => {
                i += 1;
                continue;
            }
        };
        user.splice(i..i + 2, [flag.to_owned()]);
        i += 1;
    }
}

/// Resolve musl's libraries in link order, after expanding -Wl and -Xlinker.
/// Return whether the caller requested libgcc_s and libunwind, respectively.
fn musl_libraries(user: &mut Vec<String>, self_contained: Option<&Path>) -> (bool, bool) {
    let (mut gcc_s, mut unwind) = (false, false);
    let mut args = std::mem::take(user).into_iter();
    user.reserve(args.len());
    while let Some(arg) = args.next() {
        // Forwarded GNU ld operands can themselves look like library options.
        let value = if super::takes_link_value(&arg)
            || matches!(
                arg.as_str(),
                "--output"
                    | "--library-path"
                    | "--library"
                    | "--entry"
                    | "--undefined"
                    | "--script"
                    | "--rpath"
                    | "--soname"
                    | "-h"
                    | "-R"
                    | "-I"
                    | "--dynamic-linker"
                    | "-dynamic-linker"
                    | "-Map"
                    | "--Map"
                    | "--version-script"
            ) {
            args.next()
        } else {
            None
        };
        let name = if arg == "-l" {
            value.as_deref()
        } else {
            arg.strip_prefix("-l")
        };
        match name {
            // musl folds these into libc.a. Rustup ships no empty archives for them.
            Some("m" | "pthread" | "dl" | "rt" | "util" | "crypt" | "resolv" | "xnet") => continue,
            Some("gcc_s") => {
                gcc_s = true;
                // Only rustup ships a static LLVM unwinder in place of GCC's.
                user.push(match self_contained {
                    Some(sc) => path(sc.join("libunwind.a")),
                    None => "-lgcc_s".into(),
                });
            }
            Some("unwind") => {
                unwind = true;
                user.push("-lunwind".into());
            }
            _ => {
                user.push(arg);
                user.extend(value);
            }
        }
    }
    (gcc_s, unwind)
}

/// Keep startup objects, user inputs and trailing libraries in link order.
pub(super) struct Link<'a> {
    env: &'a LinkEnv<'a>,
    args: &'a [String],
    shared: bool,
    is_static: bool,
    relocatable: bool,
    start: bool,
    libs: bool,
    runtime: String,
    out: Vec<String>,
    user: Vec<String>,
    tail: Vec<String>,
}

impl<'a> Link<'a> {
    pub(super) fn new(env: &'a LinkEnv<'a>, args: &'a [String]) -> Self {
        let mut user = Vec::new();
        let (shared, is_static) = gnu_common(args, &mut user);
        // Use the exact archive rather than adding GCC's directory to -L, where
        // it could shadow the pinned sysroot's other libraries.
        let runtime = env
            .libstdcxx
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-lc++".into());
        rename_lib(&mut user, "stdc++", Some(&runtime));
        filter_atomic(env, &mut user);
        let relocatable = is_relocatable(&user);
        // A partial link leaves startup and runtime selection to the final link.
        let (start, libs) = if relocatable {
            (false, false)
        } else {
            defaults(args)
        };
        Self {
            env,
            args,
            shared,
            is_static,
            relocatable,
            start,
            libs,
            runtime,
            user,
            out: Vec::new(),
            tail: Vec::new(),
        }
    }

    pub(super) fn glibc(mut self, linker: &Linker) -> Result<Vec<String>> {
        let env = self.env;
        let (out, user, tail) = (&mut self.out, &self.user, &mut self.tail);
        // rust-lld, unlike GNU ld, mold and wild, leaves .ctors and .dtors
        // out of .init_array and .fini_array, so its crtbeginS.o runs them.
        let lld = matches!(linker, Linker::RustLld);
        if let Some(sr) = env.sysroot {
            if !self.shared && !self.relocatable {
                if self.start {
                    out.push(path(sr.join("Scrt1.o")));
                }
                if !self.is_static {
                    if !has_dynamic_linker(user) {
                        let ldso = cross_sysroot::glibc::ldso(env.target)?;
                        out.push(format!("--dynamic-linker={ldso}"));
                    }
                    // Like clang and gcc today, link PIE unless told
                    // otherwise; rustc always says.
                    if !self.args.iter().any(|a| a == "-pie" || a == "-no-pie") {
                        out.push("-pie".into());
                    }
                }
            }
            // __dso_handle, needed by atexit and Rust's thread-local destructors.
            if self.start {
                let crt = if lld { sr.join("lld") } else { sr.to_owned() };
                out.push(path(crt.join("crtbeginS.o")));
            }
            out.push(format!("-L{}", sr.display()));
        }
        if self.libs {
            // rustc supplies the MSan runtime with -nodefaultlibs. Only
            // standalone native executables need us to link it here.
            if env.target.triple == "x86_64-unknown-linux-gnumsan"
                && !user
                    .iter()
                    .any(|a| matches!(a.as_str(), "-shared" | "--shared") || a.ends_with(".msan.a"))
            {
                let archive = std::fs::read_dir(env.rust_libdir)?
                    .flatten()
                    .find(|entry| {
                        entry
                            .file_name()
                            .to_str()
                            .is_some_and(|n| n.starts_with("librustc") && n.ends_with("_rt.msan.a"))
                    })
                    .with_context(|| {
                        format!("missing Rust MSan runtime in {}", env.rust_libdir.display())
                    })?;
                tail.push("--whole-archive".into());
                tail.push(path(archive.path()));
                tail.extend(
                    ["--no-whole-archive", "-lrt", "-lpthread", "-lm", "-ldl"].map(String::from),
                );
            }
            tail.push("--as-needed".into());
            if env.cxx {
                tail.push(std::mem::take(&mut self.runtime));
            }
            // GNU ld resolves libraries strictly left-to-right, so scan
            // compiler_builtins before -lm/-lgcc_s/-lc as well as after
            // libc_nonshared.a.
            let bfd = matches!(linker, Linker::Bfd(..));
            if bfd {
                tail.extend(compiler_builtins(env));
            }
            if env.cxx || bfd {
                tail.push("-lm".into());
            }
            if env.cxx || self.args.iter().any(|a| a == "-pthread") {
                tail.push("-lpthread".into());
            }
            let unwind = if env.target.triple.contains("-vega-") {
                "-lunwind"
            } else {
                "-lgcc_s"
            };
            tail.extend([unwind, "--no-as-needed", "-lc"].map(String::from));
            tail.extend(compiler_builtins(env));
        }
        if let Some(sr) = env.sysroot
            && lld
            && self.start
        {
            tail.push(path(sr.join("lld").join("crtendS.o")));
        }
        Ok(self.finish())
    }

    pub(super) fn musl(mut self) -> Result<Vec<String>> {
        let env = self.env;
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
        // Source-built musl has its own crt and links the system libgcc_s
        // dynamically. Only rustup ships a static LLVM unwinder.
        let source = env.sysroot.filter(|sr| sr.join("libc.a").is_file());
        let sc = source
            .map(Path::to_owned)
            .unwrap_or_else(|| env.rust_libdir.join("self-contained"));
        let (gcc_s, unwind) = musl_libraries(user, source.is_none().then_some(&sc));
        // Link against the sysroot's stub libc.so for a shared object,
        // which must not carry its own libc.a, or when the shared unwinder
        // is asked for, as rustc does with `-C target-feature=-crt-static`.
        // Other links stay static.
        let dynamic =
            !self.is_static && !self.relocatable && (self.shared || source.is_some() || gcc_s);
        let mut pie = self.args.iter().any(|a| a == "-pie" || a == "-static-pie");
        if dynamic {
            let sr = env
                .sysroot
                .context("dynamic musl links need the musl sysroot")?;
            // Ahead of the self-contained directory, whose libc.a would win.
            out.push(format!("-L{}", sr.display()));
            if !self.shared {
                if !has_dynamic_linker(user) {
                    let ldso = cross_sysroot::musl::ldso(env.target)?;
                    out.push(format!("--dynamic-linker={ldso}"));
                }
                if !self.args.iter().any(|a| a == "-pie" || a == "-no-pie") {
                    out.push("-pie".into());
                    pie = true;
                }
            }
        }
        // A native -L directory can shadow rustc's -lunwind with an
        // archive that lacks the _Unwind_* ABI. Keep the requested
        // library first and resolve any remaining symbols from rustup.
        if source.is_none() && self.is_static && unwind {
            tail.push(path(sc.join("libunwind.a")));
        }
        if self.start || self.libs {
            out.push(format!("-L{}", sc.display()));
        }
        if self.libs {
            if env.cxx {
                tail.push("-lc++".into());
                // Dynamic source builds use the libgcc_s below. Static
                // links still require a caller-supplied static unwinder.
                if source.is_none() || !dynamic {
                    tail.push("-lunwind".into());
                }
            }
            tail.push("-lc".into());
        }
        // Append libc_nonshared.a even with -nodefaultlibs or -shared so rustc links
        // resolve __atomic_* while std's personality still wins.
        if !self.relocatable
            && let Some(nonshared) = env.sysroot.map(|sr| sr.join("libc_nonshared.a"))
        {
            tail.push(path(nonshared));
        }
        if self.libs {
            tail.extend(compiler_builtins(env));
            // Source-built compiler_builtins can reference _Unwind_Resume.
            // Unlike rustup's self-contained targets, these use libgcc_s.
            if dynamic && source.is_some() && !gcc_s {
                tail.extend(["--as-needed", "-lgcc_s", "--no-as-needed"].map(String::from));
            }
        }
        if self.start {
            let s = if self.shared || pie { "S" } else { "" };
            if !self.shared {
                out.push(path(sc.join(match (pie, dynamic) {
                    (true, true) => "Scrt1.o",
                    (true, false) => "rcrt1.o",
                    (false, _) => "crt1.o",
                })));
            }
            out.push(path(sc.join("crti.o")));
            if source.is_some() {
                out.push(path(sc.join("crtbeginS.o")));
            } else {
                out.push(path(sc.join(format!("crtbegin{s}.o"))));
                tail.push(path(sc.join(format!("crtend{s}.o"))));
            }
            tail.push(path(sc.join("crtn.o")));
        }
        Ok(self.finish())
    }

    pub(super) fn bsd(mut self, os: Bsd, linker: &Linker) -> Vec<String> {
        let env = self.env;
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
        let executable = !self.shared && !self.relocatable;
        if os == Bsd::OpenBsd {
            // compiler_builtins names the host's /usr/lib to find
            // OpenBSD's libcompiler_rt.a; the sysroot has one.
            drop_lib_dir(user, "/usr/lib");
            // rustc emits no IBT or BTI landing pads, which OpenBSD
            // enforces on CPUs that have them. SPARC64 has neither, and
            // mold warns on `-z nobtcfi`.
            if !self.relocatable && !matches!(linker, Linker::Mold(_)) {
                out.extend(["-z".to_string(), "nobtcfi".to_string()]);
            }
        }
        // compiler_builtins stands in for the libgcc.a that rustc names
        // on powerpc64le FreeBSD.
        rename_lib(user, "gcc", None);
        // NetBSD's RISC-V ld.elf_so fails to bind a PLT slot to an
        // undefined weak function at startup, as rustc's `-z now` asks;
        // its other ports leave the slot zero. Bound lazily, the slot is
        // only resolved if called, which code checking the weak
        // function's address never does.
        if os == Bsd::NetBsd && env.target.arch() == "riscv64gc" && !self.relocatable {
            tail.extend(["-z".to_string(), "lazy".to_string()]);
        }
        if let Some(sr) = env.sysroot {
            if executable {
                if self.start {
                    out.push(path(sr.join("Scrt1.o")));
                }
                if !self.is_static {
                    if !has_dynamic_linker(user) {
                        let ldso = cross_sysroot::bsd::ldso(os);
                        out.push(format!("--dynamic-linker={ldso}"));
                    }
                    if !self.args.iter().any(|a| a == "-pie" || a == "-no-pie") {
                        out.push("-pie".into());
                    }
                }
            }
            if self.start {
                out.push(path(sr.join("crtbeginS.o")));
            }
            out.push(format!("-L{}", sr.display()));
        }
        if self.libs {
            tail.push("--as-needed".into());
            if env.cxx {
                tail.extend(["-lc++", "-lm"].map(String::from));
            }
            if env.cxx || self.args.iter().any(|a| a == "-pthread") {
                tail.push("-lpthread".into());
            }
            if os != Bsd::OpenBsd {
                tail.push("-lgcc_s".into());
            } else if env.cxx {
                tail.push("-lc++abi".into());
            }
            tail.extend(["--no-as-needed", "-lc"].map(String::from));
            if os == Bsd::OpenBsd {
                tail.push("-lcompiler_rt".into());
            }
            tail.extend(compiler_builtins(env));
        }
        // NetBSD's crtendS.o ends the .eh_frame crtbeginS.o registers.
        if let Some(end) = env
            .sysroot
            .map(|sr| sr.join("crtendS.o"))
            .filter(|p| p.is_file())
            && self.start
        {
            tail.push(path(end));
        }
        self.finish()
    }

    pub(super) fn solarish(mut self) -> Vec<String> {
        let env = self.env;
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
        solaris_as_needed(user);
        if let Some(sr) = env.sysroot {
            if !self.shared && !self.relocatable {
                if self.start {
                    out.push(path(sr.join("crt1.o")));
                }
                if !self.is_static && !has_dynamic_linker(user) {
                    out.push(format!(
                        "--dynamic-linker={}",
                        cross_sysroot::solarish::LDSO
                    ));
                }
            }
            if self.start {
                out.push(path(sr.join("crtbegin.o")));
            }
            out.push(format!("-L{}", sr.display()));
        }
        // ld.so.1 reads only the SysV hash table.
        if !self.relocatable && !user.iter().any(|a| a.starts_with("--hash-style")) {
            out.push("--hash-style=sysv".into());
        }
        if self.libs {
            tail.push("--as-needed".into());
            if env.cxx {
                tail.push(std::mem::take(&mut self.runtime));
            }
            // compiler-rt's __divxc3 calls fmaxl, logbl and scalbnl.
            tail.extend(["-lm", "-lgcc_s", "--no-as-needed", "-lc"].map(String::from));
            tail.extend(compiler_builtins(env));
        }
        self.finish()
    }

    fn finish(self) -> Vec<String> {
        let Self {
            env,
            mut out,
            mut user,
            tail,
            relocatable,
            is_static,
            ..
        } = self;
        if matches!(env.target.libc, Libc::Glibc(_) | Libc::Musl)
            && !relocatable
            && !user
                .iter()
                .any(|a| a == "--build-id" || a.starts_with("--build-id="))
        {
            out.push("--build-id=sha1".into());
        }
        // gcc and clang always pass this for ELF; without PT_GNU_EH_FRAME the
        // unwinder cannot find .eh_frame and C++ throws terminate. rustc passes
        // it on its own links.
        if env.target.is_elf() && !relocatable && !user.iter().any(|a| a == "--eh-frame-hdr") {
            out.push("--eh-frame-hdr".into());
        }
        if env.target.arch() == "armeb" && !relocatable {
            out.push("--be8".into());
        }
        if matches!(
            env.target.arch(),
            "riscv32gc" | "riscv64" | "riscv64gc" | "riscv64a23"
        ) && !relocatable
            && !user.iter().any(|a| a.contains("target-abi"))
        {
            let abi = if env.target.arch() == "riscv32gc" {
                "ilp32d"
            } else {
                "lp64d"
            };
            out.push(format!("--plugin-opt=-target-abi={abi}"));
        }
        out.extend(
            env.extra_lib_dirs
                .iter()
                .map(|d| format!("-L{}", d.display())),
        );
        // Rust's compiler_builtins also defines the ARMv4T/ARMv5 __sync helpers, but
        // its CAS(0, 0) writes to read-only storage for LLVM atomic loads.
        if matches!(env.target.arch(), "armv4t" | "armv5te")
            && !relocatable
            && let Some(sr) = env.sysroot
            && let Some(i) = user.iter().position(|a| is_compiler_builtins(Path::new(a)))
        {
            user.insert(i, path(sr.join("libc_nonshared.a")));
        }
        out.extend(user);
        out.extend(tail);
        // rust-lld puts .ARM.exidx between .rel.dyn and .rel.plt. With BIND_NOW,
        // ld.so before glibc 2.23 (bug 14341) reads them as one table and treats
        // unwind entries as relocations, so fall back to lazy binding there.
        if let Libc::Glibc(v) = env.target.libc {
            let arch = env.target.arch();
            if !is_static
                && !relocatable
                && v < GlibcVersion::new(2, 23, 0)
                && (arch.starts_with("arm") || arch.starts_with("thumb"))
            {
                // Only the last binding option takes effect, including -Wl,-znow.
                let now = out
                    .iter()
                    .enumerate()
                    .rev()
                    .find_map(|(i, arg)| match arg.as_str() {
                        "-znow" => Some(true),
                        "-zlazy" => Some(false),
                        "now" | "lazy" if i > 0 && out[i - 1] == "-z" => Some(arg == "now"),
                        _ => None,
                    });
                if now == Some(true) {
                    eprintln!(
                        "cargo-portable: warning: overriding `-z now` with `-z lazy` for {} to avoid an ARM loader bug in glibc before 2.23 (bug 14341)",
                        env.target
                    );
                }
                out.extend(["-z".to_string(), "lazy".to_string()]);
            }
        }
        out
    }
}
/// Drop `-L<dir>` and `-L <dir>`.
fn drop_lib_dir(user: &mut Vec<String>, dir: &str) {
    let joined = format!("-L{dir}");
    let mut i = 0;
    while i < user.len() {
        if user[i] == joined {
            user.remove(i);
        } else if user[i] == "-L" && user.get(i + 1).is_some_and(|d| d == dir) {
            user.drain(i..i + 2);
        } else {
            i += 1;
        }
    }
}
