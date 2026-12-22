//! FreeBSD, NetBSD and OpenBSD sysroots: stub shared libraries generated
//! from zig's `abilists` for each OS, plus `Scrt1.o` and `crtbeginS.o`.
//! The stubs follow zig's `src/libs/{freebsd,netbsd,openbsd}.zig`. Like the
//! glibc ones, everything is assembled by `rustc` and linked by `rust-lld`.

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::target::{Bsd, Target};
use crate::toolchain::{Toolchain, run};

mod freebsd;
mod openbsd;
mod start;

/// zig's `lib/libc/{freebsd,netbsd,openbsd}/abilists` (zig 0.17.1), vendored.
static FREEBSD_ABILISTS: &[u8] = include_bytes!("../data/freebsd.abilists");
static NETBSD_ABILISTS: &[u8] = include_bytes!("../data/netbsd.abilists");
static OPENBSD_ABILISTS: &[u8] = include_bytes!("../data/openbsd.abilists");

/// The `abilists` file of `os`.
pub fn abilists(os: Bsd) -> &'static [u8] {
    match os {
        Bsd::FreeBsd => FREEBSD_ABILISTS,
        Bsd::NetBsd => NETBSD_ABILISTS,
        Bsd::OpenBsd => OPENBSD_ABILISTS,
    }
}

/// The dynamic linker path executables for `os` request.
pub fn ldso(os: Bsd) -> &'static str {
    match os {
        Bsd::FreeBsd => "/libexec/ld-elf.so.1",
        Bsd::NetBsd => "/usr/libexec/ld.elf_so",
        Bsd::OpenBsd => "/usr/libexec/ld.so",
    }
}

/// A library of one OS: its name, its soname's version, and the OS major
/// version it first appeared in.
struct Lib {
    name: &'static str,
    sover: u8,
    added_in: u8,
}

const fn lib(name: &'static str, sover: u8) -> Lib {
    Lib {
        name,
        sover,
        added_in: 0,
    }
}

/// zig's `libs` for each OS, in `abilists` order. OpenBSD bumps its sonames'
/// minor versions often; the stubs use plain `lib<name>.so` names there
/// (zig does the same), which OpenBSD's ld.so resolves to the newest one.
fn libs(os: Bsd) -> &'static [Lib] {
    const FREEBSD: &[Lib] = &[
        lib("m", 5),
        lib("stdthreads", 0),
        lib("thr", 3),
        lib("c", 7),
        lib("dl", 1),
        lib("rt", 1),
        lib("ld", 1),
        lib("util", 9),
        lib("execinfo", 1),
        Lib {
            name: "sys",
            sover: 7,
            added_in: 15,
        },
    ];
    const NETBSD: &[Lib] = &[
        lib("m", 0),
        lib("pthread", 1),
        lib("c", 12),
        lib("rt", 1),
        lib("ld", 0),
        lib("util", 7),
        lib("execinfo", 0),
    ];
    const OPENBSD: &[Lib] = &[
        lib("m", 0),
        lib("pthread", 0),
        lib("c", 0),
        lib("ld", 0),
        lib("util", 0),
        lib("execinfo", 0),
    ];
    match os {
        Bsd::FreeBsd => FREEBSD,
        Bsd::NetBsd => NETBSD,
        Bsd::OpenBsd => OPENBSD,
    }
}

/// The parsed header of a BSD `abilists` file. Versions are the OS's
/// symbol versions (FreeBSD's `FBSD_1.x`) or, on NetBSD and OpenBSD, which
/// version symbols not at all, the OS releases zig took the lists from.
pub struct Abilists<'a> {
    pub versions: Vec<(u8, u8)>,
    pub targets: Vec<&'a str>,
    inclusions: &'a [u8],
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8> {
        let v = *self.b.get(self.i).context("abilists: unexpected end")?;
        self.i += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes([self.u8()?, self.u8()?]))
    }
    fn cstr(&mut self) -> Result<&'a str> {
        let rest = &self.b[self.i..];
        let end = rest
            .iter()
            .position(|&c| c == 0)
            .context("abilists: unterminated string")?;
        self.i += end + 1;
        Ok(std::str::from_utf8(&rest[..end])?)
    }
    fn leb(&mut self) -> Result<u64> {
        let (mut r, mut shift) = (0u64, 0);
        loop {
            let b = self.u8()?;
            r |= u64::from(b & 0x7f) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                return Ok(r);
            }
        }
    }
}

/// A symbol picked for one library: per version index, whether that
/// version exports it weakly and (for objects) its size; plus the newest
/// unversioned definition, if any.
#[derive(Default)]
struct Picked {
    versioned: Vec<(usize, bool, u64)>,
    unversioned: Option<(usize, bool, u64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Function,
    Object,
    Tls,
}

impl<'a> Abilists<'a> {
    pub fn parse(os: Bsd, b: &'a [u8]) -> Result<Self> {
        let mut r = Reader { b, i: 0 };
        let names = libs(os);
        for i in 0..r.u8()? as usize {
            let name = r.cstr()?;
            if names.get(i).map(|l| l.name) != Some(name) {
                bail!("abilists: unexpected library `{name}` at index {i}");
            }
        }
        let versions = (0..r.u8()?)
            .map(|_| {
                let v = (r.u8()?, r.u8()?);
                r.u8()?;
                Ok(v)
            })
            .collect::<Result<_>>()?;
        let targets = (0..r.u8()?).map(|_| r.cstr()).collect::<Result<_>>()?;
        Ok(Self {
            versions,
            targets,
            inclusions: &b[r.i..],
        })
    }

    /// Every function, object and (FreeBSD) TLS symbol of one library for
    /// one target, with the versions up to `max_ver`.
    fn symbols(
        &self,
        os: Bsd,
        lib: usize,
        target: usize,
        max_ver: usize,
    ) -> Result<Vec<(Kind, String, Picked)>> {
        let mut r = Reader {
            b: self.inclusions,
            i: 0,
        };
        let mut out = Vec::new();
        let kinds: &[Kind] = if os == Bsd::FreeBsd {
            &[Kind::Function, Kind::Object, Kind::Tls]
        } else {
            &[Kind::Function, Kind::Object]
        };
        for &kind in kinds {
            let n = r.u16()?;
            let mut name: Option<&str> = None;
            let mut picked = Picked::default();
            for _ in 0..n {
                let sym = match name {
                    Some(s) => s,
                    None => {
                        picked = Picked::default();
                        let s = r.cstr()?;
                        name = Some(s);
                        s
                    }
                };
                let targets = r.leb()?;
                let size = if kind == Kind::Function { 0 } else { r.leb()? };
                let lib_byte = r.u8()?;
                let unversioned = lib_byte & 0x20 != 0;
                let weak = lib_byte & 0x40 != 0;
                let terminal = lib_byte & 0x80 != 0;
                let ok = usize::from(lib_byte & 0x1f) == lib && targets & (1 << target) != 0;
                loop {
                    let b = r.u8()?;
                    let vi = usize::from(b & 0x7f);
                    if ok && vi <= max_ver {
                        if unversioned || os != Bsd::FreeBsd {
                            // NetBSD and OpenBSD export everything
                            // unversioned; the newest release's entry wins.
                            if picked.unversioned.is_none_or(|u| vi > u.0) {
                                picked.unversioned = Some((vi, weak, size));
                            }
                        } else {
                            match picked.versioned.iter_mut().find(|p| p.0 == vi) {
                                Some(p) => *p = (vi, weak, size),
                                None => picked.versioned.push((vi, weak, size)),
                            }
                        }
                    }
                    if b & 0x80 != 0 {
                        break;
                    }
                }
                if terminal {
                    name = None;
                    if !picked.versioned.is_empty() || picked.unversioned.is_some() {
                        out.push((kind, sym.to_string(), std::mem::take(&mut picked)));
                    }
                }
            }
        }
        Ok(out)
    }
}

/// The stub assembly for one library.
fn stub_asm(
    abi: &Abilists,
    syms: &[(Kind, String, Picked)],
    is_libc: bool,
    os: Bsd,
    ptr64: bool,
) -> String {
    let word = if ptr64 { ".quad" } else { ".long" };
    let align = if ptr64 { 8 } else { 4 };
    let mut s = String::new();
    for kind in [Kind::Function, Kind::Object, Kind::Tls] {
        s.push_str(match kind {
            Kind::Function => ".text\n",
            Kind::Object => ".data\n",
            Kind::Tls => ".section .tdata,\"awT\",%progbits\n",
        });
        if kind == Kind::Object && is_libc && os == Bsd::FreeBsd {
            // libc.so.7 refers to these, which Scrt1.o defines; referring to
            // them here puts the executable's in its dynamic symbol table.
            let _ = writeln!(
                s,
                ".balign {align}\n.globl __progname\n.globl environ\n{word} __progname\n{word} environ"
            );
        }
        if kind == Kind::Function && is_libc && os == Bsd::FreeBsd {
            // snmalloc uses the non-interposed syscalls. FreeBSD 14's
            // libc/sys/Symbol.map and 15's libsys/syscalls.map (also used
            // by libc) export these outside Zig's public version series.
            for sym in ["__sys_writev", "__sys_fsync"] {
                let _ = writeln!(
                    s,
                    ".globl {sym}\n.type {sym}, %function\n.symver {sym}, {sym}@@FBSDprivate_1.0, remove\n{sym}: {word} 0"
                );
            }
        }
        let (ty, def) = match kind {
            Kind::Function => ("%function", None),
            Kind::Object => ("%object", Some(())),
            Kind::Tls => ("%tls_object", Some(())),
        };
        for (_, sym, p) in syms.iter().filter(|x| x.0 == kind) {
            let body = |size: u64| match def {
                None => format!("{word} 0"),
                Some(()) => format!(".fill {}, 1, 0", size.max(1)),
            };
            if let Some((_, weak, size)) = p.unversioned {
                let bind = if weak { "weak" } else { "globl" };
                let _ = writeln!(s, ".balign {align}\n.{bind} {sym}\n.type {sym}, {ty}");
                if def.is_some() {
                    let _ = writeln!(s, ".size {sym}, {size}");
                }
                let _ = writeln!(s, "{sym}: {}", body(size));
            }
            let default = p.versioned.iter().map(|v| v.0).max();
            for &(vi, weak, size) in &p.versioned {
                let (major, minor) = abi.versions[vi];
                let alias = format!("{sym}_FBSD_{major}_{minor}");
                let bind = if weak { "weak" } else { "globl" };
                let at = if Some(vi) == default { "@@" } else { "@" };
                let _ = writeln!(s, ".balign {align}\n.{bind} {alias}\n.type {alias}, {ty}");
                if def.is_some() {
                    let _ = writeln!(s, ".size {alias}, {size}");
                }
                let _ = writeln!(
                    s,
                    ".symver {alias}, {sym}{at}FBSD_{major}.{minor}, remove\n{alias}: {}",
                    body(size)
                );
            }
        }
    }
    s
}

/// The `abilists` target name for `target`.
fn abilists_target(target: &Target, os: Bsd) -> String {
    let arch = match target.arch() {
        "i686" | "i586" => "x86",
        "riscv64gc" => "riscv64",
        "armv6" | "armv7" => "arm",
        a => a,
    };
    let os_name = match os {
        Bsd::FreeBsd => "freebsd",
        Bsd::NetBsd => "netbsd",
        Bsd::OpenBsd => "openbsd",
    };
    let abi = match arch {
        "arm" | "powerpc" => "eabihf",
        "mipsel" => "eabi",
        _ => "none",
    };
    format!("{arch}-{os_name}-{abi}")
}

/// The version index in `abilists` for the target's OS release: FreeBSD N
/// has symbol versions up to `FBSD_1.(N-7)`; NetBSD and OpenBSD list
/// releases.
fn version_index(abi: &Abilists, target: &Target, os: Bsd) -> Result<usize> {
    let (major, minor) = target.bsd_version().context("not a BSD target")?;
    let want = match os {
        Bsd::FreeBsd if major < 14 => {
            bail!("{target} requires FreeBSD 14 or newer for __libc_start1 (FBSD_1.7)")
        }
        Bsd::FreeBsd => (1, major - 7),
        _ => (major, minor),
    };
    // The newest listed version not newer than the target's.
    abi.versions
        .iter()
        .rposition(|&v| v <= want)
        .with_context(|| {
            let list: Vec<_> = abi
                .versions
                .iter()
                .map(|v| match os {
                    Bsd::FreeBsd => format!("{}", v.1 + 7),
                    _ => format!("{}.{}", v.0, v.1),
                })
                .collect();
            format!(
                "{target} is older than every release zig's {} list covers ({})",
                target.triple,
                list.join(", ")
            )
        })
}

fn target_indices(abi: &Abilists, target: &Target, os: Bsd) -> Result<(usize, usize)> {
    let tname = abilists_target(target, os);
    let ti = abi
        .targets
        .iter()
        .position(|t| *t == tname)
        .with_context(|| format!("`{tname}` is not in zig's abilists"))?;
    Ok((ti, version_index(abi, target, os)?))
}

/// Validate the architecture and release without building linker stubs.
pub fn check_target(target: &Target) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    target_indices(&Abilists::parse(os, abilists(os))?, target, os).map(|_| ())
}

fn stub_linker(tc: &Toolchain, target: &Target) -> std::process::Command {
    if target.requires_mold() {
        std::process::Command::new("mold")
    } else {
        tc.lld("gnu")
    }
}

/// Build a complete sysroot for a BSD `target` into `out`.
pub fn build(tc: &Toolchain, target: &Target, out: &Path) -> Result<()> {
    let os = target.bsd().context("not a BSD target")?;
    let abi = Abilists::parse(os, abilists(os))?;
    let (ti, tv) = target_indices(&abi, target, os)?;
    if target.requires_mold() && crate::toolchain::which("mold").is_none() {
        bail!("{target} requires mold; install mold on PATH");
    }
    let (os_major, _) = target.bsd_version().unwrap();
    let ptr64 = matches!(
        target.arch(),
        "x86_64" | "aarch64" | "aarch64_be" | "riscv64gc" | "powerpc64" | "powerpc64le" | "sparc64"
    );

    let work_dir = out.join("work");
    let work = work_dir.as_path();
    fs::create_dir_all(work)?;
    if os == Bsd::FreeBsd {
        let map: String = abi.versions[..=tv]
            .iter()
            .map(|(a, b)| format!("FBSD_{a}.{b} {{ }};\n"))
            .collect();
        fs::write(
            work.join("libc.map"),
            format!("{map}FBSDprivate_1.0 {{ }};\n"),
        )?;
        fs::write(work.join("all.map"), map)?;
    }

    let mut jobs: Vec<Box<dyn FnOnce() -> Result<()> + Send + '_>> = vec![];
    let extra = if os == Bsd::FreeBsd {
        freebsd::EXTRA
    } else {
        &[]
    };
    for (li, l) in libs(os).iter().chain(extra).enumerate() {
        if os_major < l.added_in {
            continue;
        }
        let mut syms = if li < libs(os).len() {
            abi.symbols(os, li, ti, tv)?
        } else {
            freebsd::symbols(l.name, &abi, tv)
        };
        if os == Bsd::OpenBsd && l.name == "c" {
            openbsd::update_libc(&mut syms, target.bsd_version().unwrap());
        }
        let asm = stub_asm(&abi, &syms, l.name == "c", os, ptr64);
        let sover = if os == Bsd::FreeBsd && l.name == "util" && os_major >= 15 {
            10
        } else {
            l.sover
        };
        let soname = match (os, l.name) {
            (Bsd::FreeBsd, "ld") => "ld-elf.so.1".to_string(),
            (Bsd::NetBsd, "ld") => "ld.elf_so".to_string(),
            (Bsd::OpenBsd, "ld") => "ld.so".to_string(),
            (Bsd::OpenBsd, n) => format!("lib{n}.so"),
            (_, n) => format!("lib{n}.so.{sover}"),
        };
        if soname != format!("lib{}.so", l.name) && l.name != "ld" {
            let script = if l.name == "c" {
                format!("GROUP ( {soname} libc_nonshared.a )\n")
            } else {
                format!("INPUT ( {soname} )\n")
            };
            fs::write(out.join(format!("lib{}.so", l.name)), script)?;
        }
        let name = l.name;
        jobs.push(Box::new(move || {
            let obj = tc.assemble(&target.triple, &asm, work, &format!("stub_{name}"))?;
            let mut cmd = stub_linker(tc, target);
            cmd.args(["-shared", "-z", "noexecstack"]);
            if os == Bsd::FreeBsd {
                let map = if name == "c" { "libc.map" } else { "all.map" };
                cmd.arg("--version-script").arg(work.join(map));
            }
            run(cmd
                .args(["-soname", &soname, "-o"])
                .arg(out.join(&soname))
                .arg(obj))
        }));
    }
    match os {
        // FreeBSD's libpthread is libthr.
        Bsd::FreeBsd => fs::write(out.join("libpthread.so"), "INPUT ( libthr.so.3 )\n")?,
        // OpenBSD has no librt or libdl: both are in libc.
        Bsd::OpenBsd => {
            for l in ["rt", "dl"] {
                crate::ar::write(&out.join(format!("lib{l}.a")), &[], crate::ar::Kind::Gnu)?;
            }
        }
        Bsd::NetBsd => {
            crate::ar::write(&out.join("libdl.a"), &[], crate::ar::Kind::Gnu)?;
        }
    }
    jobs.push(Box::new(|| {
        let mut members = vec![("atomic", crate::ATOMIC_RT)];
        if os == Bsd::FreeBsd && target.arch() == "aarch64" {
            members.push(("clear_cache", include_str!("rt/clear_cache.rs")));
        }
        // OpenBSD's cc links these from libcompiler_rt.a, as does rustc's
        // compiler_builtins, and its libc.so has no linker script to group
        // a libc_nonshared.a.
        let name = if os == Bsd::OpenBsd {
            members.push(("emutls", crate::EMUTLS_RT));
            "libcompiler_rt.a"
        } else {
            "libc_nonshared.a"
        };
        let mut members = members
            .into_iter()
            .map(|(m, src)| {
                let obj = tc.compile_obj(&target.triple, src, work, m)?;
                Ok((format!("{m}.o"), fs::read(obj)?))
            })
            .collect::<Result<Vec<_>>>()?;
        // FreeBSD ARM uses the same TPIDRURO helper as Linux ARMv6+.
        if os == Bsd::FreeBsd && matches!(target.arch(), "armv6" | "armv7") {
            for (m, asm) in crate::gnu_arch::ARM_NONSHARED {
                let obj = tc.assemble(&target.triple, asm, work, m)?;
                members.push((format!("{m}.o"), fs::read(obj)?));
            }
        }
        crate::ar::write(&out.join(name), &members, crate::ar::Kind::Gnu)
    }));
    jobs.push(Box::new(|| build_unwinder(tc, target, os, work, out)));
    jobs.push(Box::new(|| build_crt(tc, target, os, ptr64, work, out)));
    std::thread::scope(|s| {
        let handles: Vec<_> = jobs.into_iter().map(|j| s.spawn(j)).collect();
        handles.into_iter().try_for_each(|h| h.join().unwrap())
    })?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// The unwinder library rustc links: `libgcc_s.so.1` on FreeBSD and NetBSD,
/// with GCC's symbol versions (FreeBSD's is LLVM libunwind with the same
/// ABI). OpenBSD's is `libc++abi.so`, which holds LLVM libunwind's
/// unversioned `_Unwind_*` functions but not `__gcc_personality_v0`.
fn build_unwinder(tc: &Toolchain, target: &Target, os: Bsd, work: &Path, out: &Path) -> Result<()> {
    let gcc_s = match target.arch() {
        "armv6" | "armv7" => crate::gnu_arch::GCC_S_ARM,
        _ => crate::target::GCC_S,
    };
    let mut s = String::from(".text\n");
    if os == Bsd::OpenBsd {
        for (n, _) in gcc_s.iter().filter(|(n, _)| n.starts_with("_Unwind_")) {
            let _ = writeln!(s, ".globl {n}\n.type {n}, %function\n{n}: .long 0");
        }
        let obj = tc.assemble(&target.triple, &s, work, "cxxabi")?;
        return run(stub_linker(tc, target)
            .args([
                "-shared",
                "-z",
                "noexecstack",
                "-soname",
                "libc++abi.so",
                "-o",
            ])
            .arg(out.join("libc++abi.so"))
            .arg(obj));
    }
    let mut symbols = gcc_s.to_vec();
    if os == Bsd::NetBsd && target.requires_mold() {
        // mold resolves weak references absent from the stub to zero instead
        // of leaving them for ld.elf_so. NetBSD's libgcc-std.ver.in puts
        // both hooks used by NETBSD_CRTBEGIN in GCC_3.0.
        symbols.extend([
            ("__register_frame_info", "GCC_3.0"),
            ("__deregister_frame_info", "GCC_3.0"),
        ]);
    }
    crate::glibc::gcc_stub(tc, target, work, out, &symbols)
}

/// `Scrt1.o`: the OS's `_start` for PIE executables, `environ` and
/// `__progname`, and the ELF note the kernel and ld.so identify the OS by.
/// `crtbeginS.o`: a hidden `__dso_handle`.
fn build_crt(
    tc: &Toolchain,
    target: &Target,
    os: Bsd,
    ptr64: bool,
    work: &Path,
    out: &Path,
) -> Result<()> {
    let (word, size) = if ptr64 { (".quad", 8) } else { (".long", 4) };
    let start = start_asm(target, os)?;
    let (major, minor) = target.bsd_version().unwrap();
    let note = match os {
        // NT_FREEBSD_ABI_TAG with __FreeBSD_version, as crtbrand.S, and
        // NT_FREEBSD_NOINIT_TAG: _start does not run the init arrays,
        // ld-elf.so.1 does.
        Bsd::FreeBsd => format!(
            ".section .note.tag,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"FreeBSD\"\n.long {}\n\
             .long 8, 4, 2\n.asciz \"FreeBSD\"\n.long 0\n",
            u32::from(major) * 100_000 + 500
        ),
        // NetBSD's sysident.S: the OS version and the PaX notes.
        Bsd::NetBsd => format!(
            ".section .note.netbsd.ident,\"a\",%note\n.p2align 2\n.long 7, 4, 1\n.asciz \"NetBSD\"\n.p2align 2\n.long {}\n\
             .section .note.netbsd.pax,\"a\",%note\n.p2align 2\n.long 4, 4, 3\n.asciz \"PaX\"\n.long 0\n",
            u32::from(major) * 100_000_000 + u32::from(minor) * 1_000_000
        ),
        // OpenBSD's crt0: the ident note.
        Bsd::OpenBsd => ".section .note.openbsd.ident,\"a\",%note\n.p2align 2\n.long 8, 4, 1\n.asciz \"OpenBSD\"\n.long 0\n"
            .to_string(),
    };
    let data = if os != Bsd::FreeBsd {
        // NETBSD_START defines them. On OpenBSD, ld.so and libc do, and
        // _csu_finish sets them.
        String::new()
    } else {
        format!(
            ".data\n.balign {size}\n.globl environ\n.type environ, %object\n.size environ, {size}\nenviron: {word} 0\n\
         .globl __progname\n.type __progname, %object\n.size __progname, {size}\n__progname: {word} .Lempty\n\
         .section .rodata\n.Lempty: .byte 0\n"
        )
    };
    let asm = format!(
        "core::arch::global_asm!({:?}, options(raw));\n",
        format!("{start}\n{data}{note}.section .note.GNU-stack,\"\",%progbits\n")
    );
    let src = match (os, target.arch()) {
        (Bsd::NetBsd, _) => format!("{NETBSD_START}{asm}"),
        (Bsd::OpenBsd, _) => format!("{OPENBSD_START}{asm}"),
        (Bsd::FreeBsd, "powerpc" | "powerpc64" | "powerpc64le" | "armv6" | "armv7") => {
            format!("{FREEBSD_REGISTER_START}{asm}")
        }
        (Bsd::FreeBsd, _) => format!("#![no_std]\n{asm}"),
    };
    let obj = tc.compile_obj(&target.triple, &src, work, "Scrt1")?;
    fs::copy(obj, out.join("Scrt1.o"))?;

    let mut dso = format!(
        ".data\n.balign {size}\n.globl __dso_handle\n.hidden __dso_handle\n.type __dso_handle, %object\n.size __dso_handle, {size}\n__dso_handle: {word} __dso_handle\n.section .note.GNU-stack,\"\",%progbits\n"
    );
    if os == Bsd::OpenBsd {
        // The stack protector's canary on OpenBSD, which ld.so fills with
        // random data (crtbeginS.c).
        let _ = write!(
            dso,
            ".section .openbsd.randomdata,\"aw\",%progbits\n.balign {size}\n.globl __guard_local\n.hidden __guard_local\n.type __guard_local, %object\n.size __guard_local, {size}\n__guard_local: {word} 0\n"
        );
    }
    if os == Bsd::NetBsd {
        // NetBSD's libgcc_s finds unwind tables only through
        // __register_frame_info, which crtbegin calls from a constructor,
        // with every object's .eh_frame between it and crtend's terminator
        // (lib/csu/common/crtbegin.c).
        let src = format!(
            "{}core::arch::global_asm!({dso:?}, options(raw));\n",
            NETBSD_CRTBEGIN.replace(".quad", word)
        );
        let obj = tc.compile_obj(&target.triple, &src, work, "crtbeginS")?;
        fs::copy(obj, out.join("crtbeginS.o"))?;
        let end = ".section .eh_frame,\"a\",%progbits\n.balign 4\n.long 0\n.section .note.GNU-stack,\"\",%progbits\n";
        let obj = tc.assemble(&target.triple, end, work, "crtendS")?;
        fs::copy(obj, out.join("crtendS.o"))?;
    } else {
        let obj = tc.assemble(&target.triple, &dso, work, "crtbeginS")?;
        fs::copy(obj, out.join("crtbeginS.o"))?;
    }
    Ok(())
}

/// FreeBSD's lib/csu/powerpc{,64}/crt1_c.c. ARM's entry shim arranges
/// the same arguments, while Rust supplies the ELFv2 TOC setup on PPC64.
const FREEBSD_REGISTER_START: &str = r#"#![no_std]
type F = unsafe extern "C" fn();
type Main = unsafe extern "C" fn(i32, *mut *mut u8, *mut *mut u8) -> i32;
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, env: *mut *mut u8) -> i32;
    fn __libc_start1(argc: i32, argv: *mut *mut u8, env: *mut *mut u8, cleanup: Option<F>, main: Main) -> !;
}
#[unsafe(no_mangle)] pub static mut __ps_strings: *mut u8 = core::ptr::null_mut();
#[cfg_attr(target_arch = "arm", unsafe(export_name = "__start"))]
#[cfg_attr(not(target_arch = "arm"), unsafe(no_mangle))]
pub unsafe extern "C" fn _start(argc: i32, argv: *mut *mut u8, env: *mut *mut u8, _obj: *const u8, cleanup: Option<F>, ps_strings: *mut u8) -> ! {
    unsafe {
        if !ps_strings.is_null() {
            __ps_strings = ps_strings;
        }
        __libc_start1(argc, argv, env, cleanup, main)
    }
}
"#;

/// NetBSD's crtbegin.c: register the executable's or library's unwind tables
/// with libgcc_s from an init_array constructor, and deregister them at
/// exit. `__EH_FRAME_LIST__` starts its .eh_frame; crtendS.o ends it.
const NETBSD_CRTBEGIN: &str = r#"#![no_std]
// The weak references (null when libgcc_s is not linked) go through
// pointers in .data, since `#[linkage]` is unstable.
core::arch::global_asm!(
    ".section .eh_frame,\"a\",%progbits\n.globl __EH_FRAME_LIST__\n.hidden __EH_FRAME_LIST__\n__EH_FRAME_LIST__:\n\
     .weak __register_frame_info\n.weak __deregister_frame_info\n\
     .section .data.rel,\"aw\",%progbits\n.balign 8\n\
     .globl REGISTER, DEREGISTER\n.hidden REGISTER, DEREGISTER\n\
     REGISTER: .quad __register_frame_info\nDEREGISTER: .quad __deregister_frame_info\n.text",
    options(raw)
);
unsafe extern "C" {
    static __EH_FRAME_LIST__: u8;
    #[link_name = "REGISTER"] static __register_frame_info: Option<unsafe extern "C" fn(*const u8, *mut u8)>;
    #[link_name = "DEREGISTER"] static __deregister_frame_info: Option<unsafe extern "C" fn(*const u8) -> *mut u8>;
    fn atexit(f: unsafe extern "C" fn()) -> i32;
}
static mut OBJECT: [usize; 8] = [0; 8];
unsafe extern "C" fn deregister() {
    unsafe { if let Some(f) = __deregister_frame_info { f(&raw const __EH_FRAME_LIST__); } }
}
unsafe extern "C" fn register() {
    unsafe {
        if let Some(f) = __register_frame_info {
            f(&raw const __EH_FRAME_LIST__, &raw mut OBJECT as *mut u8);
            atexit(deregister);
        }
    }
}
#[unsafe(link_section = ".init_array.00000")]
#[used]
static INIT: unsafe extern "C" fn() = register;
"#;

/// `_start` for PIE executables, ported from each OS's csu.
fn start_asm(target: &Target, os: Bsd) -> Result<&'static str> {
    Ok(match (os, target.arch()) {
        // FreeBSD lib/csu/amd64/crt1_s.S: _start(char **ap, cleanup).
        (Bsd::FreeBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.align 8
.globl _start
.type _start, @function
_start:
    pushq %rbp
    movq %rsp, %rbp
    movq %rsi, %rcx
    movslq (%rdi), %rax
    leaq 0x8(%rdi), %rsi
    leaq 0x10(%rdi,%rax,8), %rdx
    movl %eax, %edi
    leaq main@plt(%rip), %r8
    callq __libc_start1@plt
    int3
.size _start, . - _start
"#
        }
        // lib/csu/aarch64/crt1_s.S.
        (Bsd::FreeBsd, "aarch64") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mov x3, x2
    add x1, x0, #8
    ldr x0, [x0]
    add x2, x1, x0, lsl #3
    add x2, x2, #8
    adrp x4, :got:main
    ldr x4, [x4, :got_lo12:main]
    bl __libc_start1
.size _start, . - _start
"#
        }
        // lib/csu/i386/crt1_s.S, PIC.
        (Bsd::FreeBsd, "i686" | "i586") => {
            r#"
.att_syntax prefix
.text
.align 4
.globl _start
.type _start, @function
_start:
    popl %esi
    movl %esp, %edi
    xorl %ebp, %ebp
    pushl %ebp
    movl %esp, %ebp
    andl $0xfffffff0, %esp
    subl $12, %esp
    calll 1f
1:  popl %ebx
    addl $_GLOBAL_OFFSET_TABLE_+[.-1b], %ebx
    leal main@GOTOFF(%ebx), %eax
    pushl %eax
    pushl %edx
    movl %edi, %eax
    movl %esi, %ecx
    shll $2, %ecx
    addl %ecx, %eax
    addl $4, %eax
    pushl %eax
    pushl %edi
    pushl %esi
    calll __libc_start1@PLT
    int3
.size _start, . - _start
"#
        }
        // lib/csu/riscv/crt1_s.S and crt1_c.c, with __start's call to
        // __libc_start1 inlined.
        (Bsd::FreeBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mv a3, a2
    addi a1, a0, 8
    ld a0, 0(a0)
    slli t0, a0, 3
    add a2, a1, t0
    addi a2, a2, 8
    .option push
    .option norelax
    lla gp, __global_pointer$
    .option pop
    lla a4, main
    call __libc_start1
.size _start, . - _start
"#
        }
        // FREEBSD_REGISTER_START.
        (Bsd::FreeBsd, "powerpc" | "powerpc64" | "powerpc64le") => "",
        (Bsd::FreeBsd, "armv6" | "armv7") => start::FREEBSD_ARM,
        (Bsd::NetBsd, "armv6" | "armv7") => start::NETBSD_ARM,
        (Bsd::NetBsd, "mipsel") => start::NETBSD_MIPS,
        (Bsd::NetBsd, "powerpc") => start::NETBSD_PPC,
        (Bsd::NetBsd, "sparc64") => start::NETBSD_SPARC64,
        (Bsd::OpenBsd, "powerpc") => start::OPENBSD_PPC,
        (Bsd::OpenBsd, "powerpc64") => start::OPENBSD_PPC64,
        (Bsd::OpenBsd, "sparc64") => start::OPENBSD_SPARC64,
        // NetBSD lib/csu/arch/x86_64/crt0.S: ld.elf_so passes the cleanup
        // function in %rdx and ps_strings in %rbx.
        (Bsd::NetBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.globl _start
.type _start, @function
_start:
    andq $~15, %rsp
    subq $8, %rsp
    movq %rdx, %rdi
    movq %rbx, %rsi
    jmp ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/aarch64/crt0.S: cleanup in x0, ps_strings in x2.
        (Bsd::NetBsd, "aarch64" | "aarch64_be") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    mov x1, x2
    b ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/i386/crt0.S: cleanup in %edx, ps_strings in %ebx.
        // Realign the stack for the Rust ___start.
        (Bsd::NetBsd, "i686" | "i586") => {
            r#"
.att_syntax prefix
.text
.globl _start
.type _start, @function
_start:
    andl $-16, %esp
    subl $8, %esp
    pushl %ebx
    pushl %edx
    calll ___start
.size _start, . - _start
"#
        }
        // lib/csu/arch/riscv/crt0.S: cleanup in a0, ps_strings in a1.
        (Bsd::NetBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
.option push
.option norelax
    lla gp, __global_pointer$
.option pop
    j ___start
.size _start, . - _start
"#
        }
        // OpenBSD lib/csu/i386/md_init.h: save the initial stack before
        // alignment and pass ld.so's cleanup from %edx as argument four.
        (Bsd::OpenBsd, "i686") => {
            r#"
.att_syntax prefix
.text
.align 4
.globl _start
.type _start, @function
_start:
    movl %esp, %ecx
    andl $-16, %esp
    pushl %edx
    movl (%ecx), %eax
    leal 8(%ecx,%eax,4), %edx
    pushl %edx
    addl $4, %ecx
    pushl %ecx
    pushl %eax
    xorl %ebp, %ebp
    calll ___start
.size _start, . - _start
"#
        }
        // OpenBSD lib/csu/amd64/md_init.h: ld.so passes the cleanup
        // function in %rdx.
        (Bsd::OpenBsd, "x86_64") => {
            r#"
.att_syntax prefix
.text
.align 8
.globl _start
.type _start, @function
_start:
    endbr64
    movq %rdx, %rcx
    movq (%rsp), %rdi
    leaq 16(%rsp,%rdi,8), %rdx
    leaq 8(%rsp), %rsi
    subq $8, %rsp
    andq $~15, %rsp
    addq $8, %rsp
    jmp ___start
.size _start, . - _start
"#
        }
        // lib/csu/aarch64/md_init.h, cleanup in x2; hint #34 is bti c.
        (Bsd::OpenBsd, "aarch64") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    hint #34
    mov x3, x2
    ldr x0, [sp]
    add x1, sp, #8
    add x2, x1, x0, lsl #3
    add x2, x2, #8
    b ___start
.size _start, . - _start
"#
        }
        // lib/csu/riscv64/md_init.h, cleanup in a3.
        (Bsd::OpenBsd, "riscv64gc") => {
            r#"
.text
.globl _start
.type _start, %function
_start:
    ld a0, 0(sp)
    addi a1, sp, 8
    slli t0, a0, 3
    add a2, a1, t0
    addi a2, a2, 8
    addi sp, sp, -16
    sd zero, 0(sp)
    j ___start
.size _start, . - _start
"#
        }
        (os, a) => bail!("{os:?} on {a} is not supported yet"),
    })
}

/// OpenBSD's `___start` (lib/csu/crt0.c) for dynamically linked
/// executables, whose init arrays ld.so runs: `_csu_finish` sets `environ`
/// and `__progname` and registers ld.so's cleanup.
const OPENBSD_START: &str = r#"
#![no_std]
type F = unsafe extern "C" fn();
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8) -> i32;
    fn exit(code: i32) -> !;
    fn _csu_finish(argv: *mut *mut u8, envp: *mut *mut u8, cleanup: Option<F>) -> *mut *mut *mut u8;
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ___start(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8, cleanup: Option<F>) -> ! {
    unsafe {
        let environ = _csu_finish(argv, envp, cleanup);
        exit(main(argc, argv, *environ))
    }
}
"#;

/// NetBSD's `___start` (lib/csu/common/crt0-common.c) for dynamically
/// linked executables, where ld.elf_so has relocated everything: set
/// `environ` and `__progname`, run the init arrays, register the fini array
/// and ld.elf_so's cleanup, and exit with main's result. The executable
/// defines `environ`, `__progname` and `__ps_strings`, which libc refers to.
const NETBSD_START: &str = r#"
#![no_std]
type F = unsafe extern "C" fn();
#[repr(C)]
pub struct PsStrings { argv: *mut *mut u8, argc: i32, envp: *mut *mut u8, nenv: i32 }
unsafe extern "C" {
    fn main(argc: i32, argv: *mut *mut u8, envp: *mut *mut u8) -> i32;
    fn exit(code: i32) -> !;
    fn atexit(f: F) -> i32;
    fn _libc_init();
    static __preinit_array_start: F; static __preinit_array_end: F;
    static __init_array_start: F; static __init_array_end: F;
    static __fini_array_start: F; static __fini_array_end: F;
}
static mut EMPTY: [u8; 1] = [0];
#[unsafe(no_mangle)] pub static mut environ: *mut *mut u8 = core::ptr::null_mut();
#[unsafe(no_mangle)] pub static mut __progname: *mut u8 = &raw mut EMPTY as *mut u8;
#[unsafe(no_mangle)] pub static mut __ps_strings: *mut PsStrings = core::ptr::null_mut();
unsafe fn run(start: *const F, end: *const F) {
    let mut p = start;
    while p < end { unsafe { (*p)(); p = p.add(1); } }
}
unsafe extern "C" fn finiarray() {
    unsafe { run(&raw const __fini_array_start, &raw const __fini_array_end) }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ___start(cleanup: Option<F>, ps: *mut PsStrings) -> ! {
    unsafe {
        __ps_strings = ps;
        environ = (*ps).envp;
        let arg0 = *(*ps).argv;
        if !arg0.is_null() {
            __progname = arg0;
            let mut c = arg0;
            while *c != 0 { if *c == b'/' { __progname = c.add(1); } c = c.add(1); }
        }
        _libc_init();
        run(&raw const __preinit_array_start, &raw const __preinit_array_end);
        if let Some(f) = cleanup { atexit(f); }
        atexit(finiarray);
        run(&raw const __init_array_start, &raw const __init_array_end);
        exit(main((*ps).argc, (*ps).argv, environ))
    }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn libc_asm(spec: &str) -> String {
        let t = Target::parse(spec).unwrap();
        let os = t.bsd().unwrap();
        let abi = Abilists::parse(os, abilists(os)).unwrap();
        let ti = abi
            .targets
            .iter()
            .position(|x| *x == abilists_target(&t, os))
            .unwrap();
        let tv = version_index(&abi, &t, os).unwrap();
        let li = libs(os).iter().position(|l| l.name == "c").unwrap();
        let mut syms = abi.symbols(os, li, ti, tv).unwrap();
        if os == Bsd::OpenBsd {
            openbsd::update_libc(&mut syms, t.bsd_version().unwrap());
        }
        stub_asm(&abi, &syms, true, os, true)
    }

    #[test]
    fn freebsd_release_picks_symbol_versions() {
        // FreeBSD 12 changed stat for 64-bit inodes: FBSD_1.5 is the
        // default from then on, and FBSD_1.0's stays as a compat symbol.
        let asm = libc_asm("x86_64-unknown-freebsd.14");
        assert!(asm.contains("stat@@FBSD_1.5"));
        assert!(asm.contains("stat@FBSD_1.0,"));
        // FreeBSD 14 is FBSD_1.7: nothing from 15's FBSD_1.8.
        assert!(!asm.contains("FBSD_1.8"));
        assert!(libc_asm("x86_64-unknown-freebsd.15").contains("FBSD_1.8"));
    }

    #[test]
    fn freebsd_private_syscalls() {
        for release in [14, 15] {
            let asm = libc_asm(&format!("x86_64-unknown-freebsd.{release}"));
            assert!(asm.contains("__sys_writev@@FBSDprivate_1.0"));
            assert!(asm.contains("__sys_fsync@@FBSDprivate_1.0"));
        }
    }

    #[test]
    fn openbsd_libc_follows_releases_after_zig_lists() {
        let old = libc_asm("x86_64-unknown-openbsd.7.9");
        assert!(old.contains(".weak SHA256Transform\n") && !old.contains("getexecpath"));
        let new = libc_asm("x86_64-unknown-openbsd");
        assert!(new.contains(".globl getexecpath\n") && !new.contains("SHA256Transform"));
    }

    #[test]
    fn netbsd_exports_unversioned() {
        for spec in ["x86_64-unknown-netbsd", "sparc64-unknown-netbsd"] {
            let asm = libc_asm(spec);
            assert!(asm.contains(".globl malloc\n") && !asm.contains(".symver"));
        }
        let openbsd = libc_asm("sparc64-unknown-openbsd");
        assert!(openbsd.contains(".globl getexecpath\n") && !openbsd.contains(".symver"));
    }
}
