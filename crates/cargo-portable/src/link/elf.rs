use std::path::Path;

use anyhow::{Context, Result};
use cross_sysroot::{Bsd, GlibcVersion, Libc};

use super::args::{driver_flags, linker_flags};
use super::{
    LinkEnv, Linker, compiler_builtins, defaults, gnu_common, has_dynamic_linker,
    is_compiler_builtins, is_relocatable, path, requested_libraries, takes_link_value,
};

// After GNU translation, driver and forwarded PIE options share one order.
fn pie_mode(user: &[String]) -> Option<bool> {
    linker_flags(user)
        .filter_map(|a| match a {
            "-pie" | "--pie" => Some(true),
            "-no-pie" | "--no-pie" => Some(false),
            _ => None,
        })
        .last()
}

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

/// A musl sysroot built from source has its own crt and links the system
/// libgcc_s dynamically.
pub(super) fn source_musl(sysroot: Option<&Path>) -> Option<&Path> {
    sysroot.filter(|sr| sr.join("libc.a").is_file())
}

/// `args` without the host's `/usr/lib`, which compiler_builtins names to find
/// OpenBSD's libcompiler_rt.a. The sysroot has one.
fn drop_host_libs(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let value = takes_link_value(arg).then(|| it.next()).flatten();
        let host = arg == "-L/usr/lib" || arg == "-L" && value.is_some_and(|v| v == "/usr/lib");
        if !host {
            out.extend([Some(arg), value].into_iter().flatten().cloned());
        }
    }
    out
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
        let (shared, is_static) = if env.target.bsd() == Some(Bsd::OpenBsd) {
            gnu_common(&drop_host_libs(args), &mut user)
        } else {
            gnu_common(args, &mut user)
        };
        // Use the exact archive rather than adding GCC's directory to -L, where
        // it could shadow the pinned sysroot's other libraries.
        let runtime = env
            .libstdcxx
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-lc++".into());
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
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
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
                    if pie_mode(user).is_none() {
                        out.push("-pie".into());
                    }
                }
            }
            // __dso_handle, needed by atexit and Rust's thread-local destructors.
            if self.start {
                // Direct __cxa_atexit calls do not pull in the atexit wrapper.
                // The weak finalizer needs no driver-side libc detection.
                if self.shared {
                    // Exported wrappers can still point to an older sysroot.
                    let fini = sr.join("dso_fini.o");
                    if fini.is_file() {
                        // Reverse fini order runs crtbegin's legacy .dtors first.
                        out.push(path(fini));
                    }
                }
                let crt = if lld { sr.join("lld") } else { sr.to_owned() };
                out.push(path(crt.join("crtbeginS.o")));
            }
            user.push(format!("-L{}", sr.display()));
        }
        if self.libs {
            // rustc supplies the MSan runtime with -nodefaultlibs. Only
            // standalone native executables need us to link it here.
            if env.target.triple == "x86_64-unknown-linux-gnumsan"
                && !linker_flags(user)
                    .any(|a| matches!(a, "-shared" | "--shared") || a.ends_with(".msan.a"))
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
            // compiler_builtins supplies some math symbols (ceil) but not
            // others (log). Keep configure probes and final C links consistent.
            tail.push("-lm".into());
            if env.cxx || driver_flags(self.args).any(|a| a == "-pthread") {
                tail.push("-lpthread".into());
            }
            // libc++'s chrono uses clock_gettime, moved into libc in 2.17.
            if env.cxx
                && env
                    .target
                    .glibc()
                    .is_some_and(|v| v < GlibcVersion::new(2, 17, 0))
            {
                tail.push("-lrt".into());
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

    pub(super) fn ohos(mut self) -> Result<Vec<String>> {
        let env = self.env;
        anyhow::ensure!(
            !self.is_static,
            "OpenHarmony has no static libc; link dynamically"
        );
        if self.relocatable && env.sysroot.is_none() {
            return Ok(self.finish());
        }
        let sr = env.sysroot.context("missing OpenHarmony sysroot")?;
        self.out.push(format!("-L{}", sr.display()));
        if self.relocatable {
            return Ok(self.finish());
        }
        if !self.shared {
            anyhow::ensure!(
                !linker_flags(&self.user).any(|a| matches!(a, "-no-pie" | "--no-pie")),
                "OpenHarmony requires PIE executables; remove -no-pie"
            );
            if !linker_flags(&self.user).any(|a| a == "-pie" || a == "--pie") {
                self.out.push("-pie".into());
            }
            if !has_dynamic_linker(&self.user) {
                let loader = cross_sysroot::musl::ldso(env.target)?;
                self.out.push(format!("--dynamic-linker={loader}"));
            }
            if self.start {
                self.out.push(path(sr.join("Scrt1.o")));
            }
        }
        if env.target.arch() == "loongarch64"
            && !linker_flags(&self.user).any(|a| a == "--no-rosegment")
        {
            self.out.push("--no-rosegment".into());
        }
        self.out.push("--exclude-libs=libunwind.a".into());
        if self.start {
            self.out
                .extend([path(sr.join("crti.o")), path(sr.join("crtbeginS.o"))]);
        }
        if self.libs {
            if env.cxx {
                self.tail.push(self.runtime.clone());
            }
            self.tail.extend(compiler_builtins(env));
            self.tail.extend(["-lunwind", "-lc"].map(String::from));
        }
        if self.libs || self.start {
            self.tail.push(path(sr.join("libc_nonshared.a")));
        }
        if self.start {
            self.tail.push(path(sr.join("crtn.o")));
        }
        Ok(self.finish())
    }

    fn hexagon(mut self, dir: &Path) -> Vec<String> {
        self.out.push(format!("-L{}", dir.display()));
        if !self.relocatable {
            self.out.push("-static".into());
        }
        if self.start {
            self.out.push(path(dir.join("crt1.o")));
        }
        if self.libs {
            self.tail.push("-lc".into());
            self.tail.push(path(dir.join("libcompiler_rt.a")));
        }
        self.finish()
    }

    pub(super) fn musl(mut self) -> Result<Vec<String>> {
        let env = self.env;
        if env.target.triple == cross_sysroot::musl::HEXAGON
            && let Some(dir) = env.sysroot
            && dir.join("libcompiler_rt.a").is_file()
        {
            return Ok(self.hexagon(dir));
        }
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
        let source = source_musl(env.sysroot);
        let sc = source
            .map(Path::to_owned)
            .unwrap_or_else(|| env.rust_libdir.join("self-contained"));
        let (mut gcc_s, mut unwind, mut cxx) = (false, false, env.cxx);
        for lib in requested_libraries(self.args) {
            gcc_s |= lib == "gcc_s";
            unwind |= lib == "unwind";
            cxx |= matches!(lib, "c++" | "stdc++");
        }
        // Link against the sysroot's stub libc.so for a shared object,
        // which must not carry its own libc.a, or when the shared unwinder
        // is asked for, as rustc does with `-C target-feature=-crt-static`.
        // Other links stay static.
        let dynamic =
            !self.is_static && !self.relocatable && (self.shared || source.is_some() || gcc_s);
        let requested_pie = pie_mode(user);
        let pie = requested_pie.unwrap_or(dynamic && !self.shared);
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
                if requested_pie.is_none() {
                    out.push("-pie".into());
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
            }
            // Dynamic source builds use the libgcc_s below. Static
            // links still require a caller-supplied static unwinder.
            if cxx && (source.is_none() || !dynamic) {
                tail.push("-lunwind".into());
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
            // rustc emits no IBT or BTI landing pads, which OpenBSD
            // enforces on CPUs that have them. SPARC64 has neither, and
            // mold warns on `-z nobtcfi`.
            if !self.relocatable && !matches!(linker, Linker::Mold(_)) {
                out.extend(["-z".to_string(), "nobtcfi".to_string()]);
            }
        }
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
                    if pie_mode(user).is_none() {
                        out.push("-pie".into());
                    }
                }
            }
            if self.start {
                if os == Bsd::DragonFly {
                    out.push(path(sr.join("crti.o")));
                    tail.push(path(sr.join("crtn.o")));
                }
                out.push(path(sr.join("crtbeginS.o")));
            }
            user.push(format!("-L{}", sr.display()));
        }
        if self.libs {
            tail.push("--as-needed".into());
            if env.cxx {
                tail.push("-lc++".into());
            }
            // Compiler-rt's complex division helpers call fmaxl, logbl and scalbnl.
            tail.push("-lm".into());
            if env.cxx || driver_flags(self.args).any(|a| a == "-pthread") {
                tail.push("-lpthread".into());
            }
            if os == Bsd::DragonFly {
                tail.push("-lgcc_pic".into());
            } else if os != Bsd::OpenBsd {
                tail.push("-lgcc_s".into());
            } else if env.cxx
                || requested_libraries(self.args).any(|lib| matches!(lib, "c++" | "stdc++"))
            {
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

    pub(super) fn haiku(mut self) -> Result<Vec<String>> {
        let env = self.env;
        if !self.relocatable {
            anyhow::ensure!(
                !self.is_static,
                "Haiku requires dynamic linking against libroot"
            );
            // runtime_loader calls the entry of an ET_DYN image, with no PT_INTERP.
            // rustc adds -pie on x86_64, which conflicts with -shared.
            self.tail.push("--no-pie".into());
            if !self.shared {
                self.out
                    .extend(["-shared", "--no-undefined"].map(String::from));
                if self.start {
                    self.out.extend(["-e", "_start"].map(String::from));
                }
            }
        }
        if let Some(sr) = env.sysroot {
            if self.start {
                self.out.push(path(sr.join("crtbeginS.o")));
                if !self.shared {
                    self.out.push(path(sr.join("start_dyn.o")));
                } else {
                    // rustc's cdylib script hides all but Rust exports. The
                    // loader still needs the two Haiku ABI marker symbols.
                    self.tail.push(format!(
                        "--version-script={}",
                        sr.join("haiku.map").display()
                    ));
                }
                self.out.push(path(sr.join("init_term_dyn.o")));
            }
            self.out.push(format!("-L{}", sr.display()));
        }
        if self.libs {
            self.tail.extend(compiler_builtins(env));
            self.tail
                .extend(["--as-needed", "-lgcc_s", "--no-as-needed", "-lroot"].map(String::from));
        }
        // rustc passes -nodefaultlibs but requests libroot explicitly. Keep
        // its atomic helpers lazy and after the caller's own libraries.
        if !self.relocatable
            && (self.libs || requested_libraries(self.args).any(|lib| lib == "root"))
            && let Some(sr) = env.sysroot
            // Older exported wrappers point to sysroots without these helpers.
            && sr.join("libc_nonshared.a").is_file()
        {
            self.tail.push(path(sr.join("libc_nonshared.a")));
        }
        if self.start
            && let Some(sr) = env.sysroot
        {
            self.tail.push(path(sr.join("crtendS.o")));
        }
        Ok(self.finish())
    }

    pub(super) fn solarish(mut self) -> Vec<String> {
        let env = self.env;
        let (out, user, tail) = (&mut self.out, &mut self.user, &mut self.tail);
        solaris_as_needed(user);
        if let Some(sr) = env.sysroot {
            if !self.shared && !self.relocatable {
                if self.start {
                    out.push(path(sr.join("crt1.o")));
                    if env.target.arch() == "aarch64" {
                        // crt1 registers the complete table with Braich's libgcc_s.
                        out.push("--defsym=__eh_start=ADDR(.eh_frame)".into());
                    }
                }
                if !self.is_static && !has_dynamic_linker(user) {
                    out.push(format!(
                        "--dynamic-linker={}",
                        cross_sysroot::solarish::ldso(env.target)
                    ));
                }
            }
            if self.start {
                out.push(path(sr.join("crtbegin.o")));
            }
            out.push(format!("-L{}", sr.display()));
        }
        // ld.so.1 reads only the SysV hash table.
        if !self.relocatable && !linker_flags(user).any(|a| a.starts_with("--hash-style")) {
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
        if matches!(env.target.libc, Libc::Glibc(_) | Libc::Musl | Libc::Ohos)
            && !relocatable
            && !linker_flags(&user).any(|a| a == "--build-id" || a.starts_with("--build-id="))
        {
            out.push("--build-id=sha1".into());
        }
        // gcc and clang always pass this for ELF; without PT_GNU_EH_FRAME the
        // unwinder cannot find .eh_frame and C++ throws terminate. rustc passes
        // it on its own links.
        if env.target.is_elf()
            && !relocatable
            && !linker_flags(&user).any(|a| a == "--eh-frame-hdr")
        {
            out.push("--eh-frame-hdr".into());
        }
        if env.target.arch() == "armeb" && !relocatable {
            out.push("--be8".into());
        }
        let riscv_abi = match env.target.arch_family() {
            "riscv32" => Some("ilp32d"),
            "riscv64" => Some("lp64d"),
            _ => None,
        };
        if let Some(abi) = riscv_abi
            && !relocatable
            && !super::args::linker_options(&user).any(|(flag, value)| {
                let (option, arg) = flag
                    .split_once('=')
                    .unwrap_or((flag, value.unwrap_or_default()));
                matches!(
                    option,
                    "-plugin-opt" | "--plugin-opt" | "-mllvm" | "--mllvm"
                ) && arg.trim_start_matches('-').starts_with("target-abi=")
            })
        {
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
        out.extend(
            env.late_lib_dirs
                .iter()
                .map(|d| format!("-L{}", d.display())),
        );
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
