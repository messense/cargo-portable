//! Cross-compilation sysroots for Rust, generated from `rustc` and `rust-lld`
//! alone: versioned glibc stubs and startup objects, macOS `.tbd` files, and
//! the mingw import libraries. C and C++ support adds a header pack, a stock
//! clang, and a libc++ built and cached per target.

#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout))]

mod abilists;
pub mod android;
pub mod ar;
pub mod bsd;
pub mod cache;
pub mod clang;
pub mod compiler_rt;
pub mod darwin;
pub mod data;
pub mod download;
mod elf;
pub mod env_vars;
pub mod glibc;
mod gnu_arch;
pub mod libcxx;
pub mod macos_sdk;
pub mod mingw;
pub mod msvc_sdk;
pub mod musl;
pub mod profiler;
pub mod reporter;
pub mod solarish;
pub mod target;
pub mod toolchain;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

pub use darwin::{DARWIN_WEAK_UTI, MACOS_ADDITIONS, darwin_sdk_version};
pub use mingw::{mingw_dxguid, mingw_import_lib};
pub use target::{Bsd, GlibcVersion, Libc, Solarish, Target};
pub use toolchain::Toolchain;

/// Third-party notices for the ABI data and compiler-rt ports embedded in the CLI.
pub const VENDORED_LICENSES: &str = concat!(
    include_str!("../data/LICENSES"),
    "\n",
    include_str!("rt/LICENSE.TXT"),
);

/// The cache layout version: the crate version and a hash of its sources,
/// so changed generators never reuse stale cache entries.
pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CROSS_SYSROOT_SRC_HASH")
);

pub(crate) const ATOMIC_RT: &str = include_str!("rt/atomic.rs");
pub(crate) const ARM_SYNC_RT: &str = include_str!("rt/arm_sync.rs");
pub(crate) const EMUTLS_RT: &str = include_str!("rt/emutls.rs");

/// A prepared sysroot for one target.
#[derive(Clone, Debug)]
pub struct Sysroot {
    pub target: Target,
    pub portable_android: bool,
    /// Root containing the target Rust libraries, including source builds.
    pub rust_sysroot: PathBuf,
    /// Directory the linker searches (`-L`), or the SDK root on macOS.
    /// `None` for WASI. On musl it holds only what rustup's self-contained
    /// files lack (see [`musl`]).
    pub dir: Option<PathBuf>,
}

/// Prepare (or reuse from the cache) the sysroot for `target`.
pub fn prepare(tc: &Toolchain, target: &Target) -> Result<Sysroot> {
    prepare_for_targets(tc, target, &[])
}

fn rust_version(tc: &Toolchain) -> String {
    match &tc.commit_date {
        Some(date) => format!("{}-{date}", tc.release),
        None => tc.release.clone(),
    }
}

/// Prepare one sysroot with the shared macOS minimum of a multi-target build.
pub fn prepare_for_targets(tc: &Toolchain, target: &Target, targets: &[Target]) -> Result<Sysroot> {
    let musl_key = |source: bool| {
        let provider = if source { "source" } else { "rustup" };
        format!(
            "musl/{}-{provider}-{}-{VERSION}",
            target.triple,
            rust_version(tc)
        )
    };
    if target.libc == Libc::Musl
        && (download::offline() || std::env::var_os(env_vars::CARGO_PORTABLE_MUSL_SOURCE).is_some())
        && tc.needs_build_std(target)?
    {
        musl::preflight_source(target, &musl_key(true))?;
    }
    let rust_sysroot = tc.prepare_std(&target.triple)?;
    let local;
    let tc = if rust_sysroot != tc.sysroot {
        local = Toolchain {
            target_root: Some(rust_sysroot.clone()),
            ..tc.clone()
        };
        &local
    } else {
        tc
    };
    let personality = |out: &Path| {
        runtime_archive(
            tc,
            target,
            out,
            "personality",
            include_str!("rt/personality.rs"),
        )
    };
    let portable_android = matches!(target.libc, Libc::Android(_)) && android::portable()?;
    let dir = match target.libc {
        Libc::Glibc(v) => {
            let mut key = format!(
                "glibc/{}-{v}-{VERSION}-{}",
                target.native_triple(),
                cache::hash(glibc::abilists(target)?)
            );
            // Vega's static unwinder comes from this toolchain's rust-src.
            if target.triple.contains("-vega-") {
                key.push_str(&format!("-{}", rust_version(tc)));
            }
            Some(cache::entry(&key, |out| {
                glibc::build(tc, target, out)?;
                personality(out)
            })?)
        }
        // The stub libc.so comes from rustup's libc.a, which a toolchain
        // update can change.
        Libc::Musl => {
            let key = musl_key(tc.target_root.is_some());
            Some(cache::entry(&key, |out| {
                musl::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Wasi => None,
        Libc::Android(api) if portable_android => Some(android::portable_root(target, api)?),
        Libc::Android(api) => Some(android::locate(api)?),
        // Microsoft's libraries, which cargo-portable never ships.
        Libc::Msvc => Some(msvc_sdk::locate(target)?),
        Libc::Bsd(os, ..) => {
            let key = format!(
                "{}/{}-{VERSION}-{}",
                target.pack_part(),
                target.spec(),
                cache::hash(bsd::abilists(os))
            );
            Some(cache::entry(&key, |out| {
                bsd::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Solarish(_) => {
            let key = format!(
                "illumos/{}-{VERSION}-{}",
                target.triple,
                cache::hash(solarish::SYMBOLS.as_bytes())
            );
            Some(cache::entry(&key, |out| {
                solarish::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Darwin => Some(darwin::darwin_sdk(target, targets)?),
        Libc::Mingw => {
            let key = mingw::cache_key(tc, target);
            Some(cache::entry(&key, |out| {
                mingw::build(tc, target, out, personality)
            })?)
        }
    };
    Ok(Sysroot {
        target: target.clone(),
        portable_android,
        rust_sysroot,
        dir,
    })
}

/// Keep fallback helpers in lazy archives, separate from user libraries.
pub(crate) fn runtime_archive(
    tc: &Toolchain,
    target: &Target,
    out: &Path,
    name: &str,
    src: &str,
) -> Result<()> {
    let work = out.join("work");
    fs::create_dir_all(&work)?;
    let obj = tc.compile_obj(target.native_triple(), src, &work, name)?;
    ar::write(
        &out.join(format!("libportable_{name}.a")),
        &[(format!("{name}.o"), fs::read(obj)?)],
        ar::Kind::Gnu,
    )?;
    fs::remove_dir_all(work)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::{Object as _, ObjectSymbol as _, SymbolFlags};
    use std::process::Command;

    const EXPECTED_ATOMIC_SYMS: &[&str] = &[
        "__atomic_is_lock_free",
        "__atomic_load",
        "__atomic_store",
        "__atomic_exchange",
        "__atomic_compare_exchange",
        "__atomic_load_1",
        "__atomic_load_2",
        "__atomic_load_4",
        "__atomic_load_8",
        "__atomic_store_1",
        "__atomic_store_2",
        "__atomic_store_4",
        "__atomic_store_8",
        "__atomic_exchange_1",
        "__atomic_exchange_2",
        "__atomic_exchange_4",
        "__atomic_exchange_8",
        "__atomic_compare_exchange_1",
        "__atomic_compare_exchange_2",
        "__atomic_compare_exchange_4",
        "__atomic_compare_exchange_8",
        "__atomic_fetch_add_1",
        "__atomic_fetch_add_2",
        "__atomic_fetch_add_4",
        "__atomic_fetch_add_8",
        "__atomic_fetch_sub_1",
        "__atomic_fetch_sub_2",
        "__atomic_fetch_sub_4",
        "__atomic_fetch_sub_8",
        "__atomic_fetch_and_1",
        "__atomic_fetch_and_2",
        "__atomic_fetch_and_4",
        "__atomic_fetch_and_8",
        "__atomic_fetch_or_1",
        "__atomic_fetch_or_2",
        "__atomic_fetch_or_4",
        "__atomic_fetch_or_8",
        "__atomic_fetch_xor_1",
        "__atomic_fetch_xor_2",
        "__atomic_fetch_xor_4",
        "__atomic_fetch_xor_8",
        "__atomic_fetch_nand_1",
        "__atomic_fetch_nand_2",
        "__atomic_fetch_nand_4",
        "__atomic_fetch_nand_8",
        "__atomic_load_16",
        "__atomic_store_16",
        "__atomic_exchange_16",
        "__atomic_compare_exchange_16",
        "__atomic_fetch_add_16",
        "__atomic_fetch_sub_16",
        "__atomic_fetch_and_16",
        "__atomic_fetch_or_16",
        "__atomic_fetch_xor_16",
        "__atomic_fetch_nand_16",
    ];

    fn temp_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_rt_compiles_with_hidden_elf_symbols_and_no_libc_deps() {
        let tc = Toolchain::detect().unwrap();
        let dir = temp_test_dir("atomic-elf");
        for triple in [
            "x86_64-unknown-linux-gnu",
            "i686-unknown-linux-gnu",
            "armv5te-unknown-linux-gnueabi",
        ] {
            if tc.check_target_installed(triple).is_err() {
                continue;
            }
            let sub = dir.join(triple);
            fs::create_dir_all(&sub).unwrap();
            let obj_path = tc.compile_obj(triple, ATOMIC_RT, &sub, "atomic").unwrap();
            let bytes = fs::read(&obj_path).unwrap();
            let obj = object::File::parse(bytes.as_slice()).unwrap();

            let mut defined = std::collections::BTreeMap::new();
            let mut undefined = std::collections::BTreeSet::new();
            for sym in obj.symbols() {
                let Ok(name) = sym.name() else { continue };
                if sym.is_definition() && sym.is_global() {
                    let st_other = match sym.flags() {
                        SymbolFlags::Elf { st_other, .. } => st_other,
                        _ => 0,
                    };
                    defined.insert(name.to_string(), st_other);
                } else if sym.is_undefined() && !name.is_empty() {
                    undefined.insert(name.to_string());
                }
            }

            for &expected in EXPECTED_ATOMIC_SYMS {
                let st_other = defined
                    .get(expected)
                    .unwrap_or_else(|| panic!("{triple}: missing symbol {expected}"));
                assert_eq!(
                    st_other & 0x3,
                    object::elf::STV_HIDDEN,
                    "{triple}: {expected} should have STV_HIDDEN visibility"
                );
            }
            for forbidden in ["memcpy", "memcmp", "bcmp", "memset", "memmove"] {
                assert!(
                    !undefined.contains(forbidden),
                    "{triple}: atomic.o should not depend on {forbidden} (undefs: {undefined:?})"
                );
            }
            assert!(
                !undefined.iter().any(|s| s.starts_with("__atomic_")),
                "{triple}: atomic.o must not recurse into __atomic_* (undefs: {undefined:?})"
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn emutls_shares_state_across_elf_objects() -> Result<()> {
        let clang = std::env::var_os(env_vars::CLANG).unwrap_or_else(|| "clang".into());
        if Command::new(&clang).arg("--version").output().is_err() {
            return Ok(());
        }
        let tc = Toolchain::detect()?;
        let dir = temp_test_dir("emutls");
        let runtime = tc.compile_obj(&tc.host, EMUTLS_RT, &dir, "emutls")?;
        ar::write(
            &dir.join("libcompiler_rt.a"),
            &[("emutls.o".into(), fs::read(runtime)?)],
            ar::Kind::Gnu,
        )?;
        fs::write(
            dir.join("lib.c"),
            "__thread int x = 42; int *address(void) { return &x; }",
        )?;
        fs::write(
            dir.join("main.c"),
            r#"
extern __thread int x;
int *address(void);
int main(void) {
    if (x != 42) return 1;
    x = 77;
    return address() != &x || *address() != 77;
}
"#,
        )?;
        // Both links pull in their own copy of the runtime from libcompiler_rt.a.
        for args in [
            ["-shared", "lib.c", "libcompiler_rt.a", "-o", "libtest.so"],
            ["main.c", "libcompiler_rt.a", "./libtest.so", "-o", "main"],
        ] {
            toolchain::run(
                Command::new(&clang)
                    .current_dir(&dir)
                    .args(["-fPIC", "-femulated-tls", "-pthread"])
                    .args(args),
            )?;
        }
        toolchain::run(Command::new(dir.join("main")).current_dir(&dir))?;
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn atomic_rt_host_behavior_aligned_misaligned_16byte_and_concurrent() {
        let tc = Toolchain::detect().unwrap();
        let dir = temp_test_dir("atomic-host");
        let atomic_obj = tc.compile_obj(&tc.host, ATOMIC_RT, &dir, "atomic").unwrap();
        let harness = dir.join("harness.rs");
        let exe = dir.join(if cfg!(windows) {
            "harness.exe"
        } else {
            "harness"
        });
        fs::write(
            &harness,
            r#"
use std::sync::Arc;
use std::thread;

unsafe extern "C" {
    fn __atomic_is_lock_free(size: usize, ptr: *const u8) -> bool;
    fn __atomic_load(size: usize, src: *const u8, dest: *mut u8, model: i32);
    fn __atomic_store(size: usize, dest: *mut u8, src: *const u8, model: i32);
    fn __atomic_exchange(size: usize, ptr: *mut u8, val: *const u8, ret: *mut u8, model: i32);
    fn __atomic_compare_exchange(
        size: usize,
        ptr: *mut u8,
        expected: *mut u8,
        desired: *const u8,
        success: i32,
        failure: i32,
    ) -> bool;

    fn __atomic_load_8(src: *const u64, model: i32) -> u64;
    fn __atomic_store_8(dest: *mut u64, val: u64, model: i32);
    fn __atomic_exchange_8(dest: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_compare_exchange_8(
        ptr: *mut u64,
        expected: *mut u64,
        desired: u64,
        success: i32,
        failure: i32,
    ) -> bool;
    fn __atomic_fetch_add_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_sub_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_and_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_or_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_xor_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_nand_8(ptr: *mut u64, val: u64, model: i32) -> u64;
    fn __atomic_fetch_add_4(ptr: *mut u32, val: u32, model: i32) -> u32;
    fn __atomic_fetch_nand_2(ptr: *mut u16, val: u16, model: i32) -> u16;
    fn __atomic_fetch_xor_1(ptr: *mut u8, val: u8, model: i32) -> u8;
}

#[repr(align(16))]
struct Buf([u8; 32]);

fn exercise_u64(ptr: *mut u8) {
    unsafe {
        let init = 0x1122_3344_5566_7788u64.to_ne_bytes();
        __atomic_store(8, ptr, init.as_ptr(), 5);

        // Unaligned destination buffer (offset +1).
        let mut out_buf = [0u8; 16];
        __atomic_load(8, ptr, out_buf.as_mut_ptr().add(1), 5);
        assert_eq!(&out_buf[1..9], &init);

        // Exchange with aliasing val == ret.
        let mut xchg = 0xAABB_CCDD_EEFF_0011u64.to_ne_bytes();
        __atomic_exchange(8, ptr, xchg.as_ptr(), xchg.as_mut_ptr(), 5);
        assert_eq!(xchg, init);

        let mut loaded = [0u8; 8];
        __atomic_load(8, ptr, loaded.as_mut_ptr(), 5);
        assert_eq!(u64::from_ne_bytes(loaded), 0xAABB_CCDD_EEFF_0011);

        // CAS failure writes current value into expected.
        let mut wrong = 0xDEAD_BEEFu64.to_ne_bytes();
        let desired = 0xCAFE_BABE_1234_5678u64.to_ne_bytes();
        assert!(!__atomic_compare_exchange(8, ptr, wrong.as_mut_ptr(), desired.as_ptr(), 5, 5));
        assert_eq!(u64::from_ne_bytes(wrong), 0xAABB_CCDD_EEFF_0011);

        // CAS success updates ptr and leaves expected untouched.
        assert!(__atomic_compare_exchange(8, ptr, wrong.as_mut_ptr(), desired.as_ptr(), 5, 5));
        assert_eq!(__atomic_load_8(ptr.cast(), 5), 0xCAFE_BABE_1234_5678);

        // Sized helpers on the same (possibly misaligned) address.
        __atomic_store_8(ptr.cast(), 100, 5);
        assert_eq!(__atomic_exchange_8(ptr.cast(), 200, 5), 100);
        let mut exp = 199u64;
        assert!(!__atomic_compare_exchange_8(ptr.cast(), &mut exp, 300, 5, 5));
        assert_eq!(exp, 200);
        assert!(__atomic_compare_exchange_8(ptr.cast(), &mut exp, 300, 5, 5));
        assert_eq!(__atomic_fetch_add_8(ptr.cast(), 50, 5), 300);
        assert_eq!(__atomic_fetch_sub_8(ptr.cast(), 10, 5), 350);
        assert_eq!(__atomic_fetch_and_8(ptr.cast(), 0xFF, 5), 340);
        assert_eq!(__atomic_fetch_or_8(ptr.cast(), 0x100, 5), 340 & 0xFF);
        assert_eq!(__atomic_fetch_xor_8(ptr.cast(), 0x0F, 5), (340 & 0xFF) | 0x100);
        let before_nand = __atomic_load_8(ptr.cast(), 5);
        assert_eq!(__atomic_fetch_nand_8(ptr.cast(), 0x0FF, 5), before_nand);
        assert_eq!(__atomic_load_8(ptr.cast(), 5), !(before_nand & 0x0FF));
    }
}

fn main() {
    let mut buf = Buf([0u8; 32]);
    let base = buf.0.as_mut_ptr();
    unsafe {
        // Lock-free checks.
        assert!(__atomic_is_lock_free(1, base));
        assert!(__atomic_is_lock_free(2, base));
        assert!(!__atomic_is_lock_free(2, base.add(1)));
        assert!(__atomic_is_lock_free(4, base));
        assert!(!__atomic_is_lock_free(4, base.add(2)));
        assert_eq!(__atomic_is_lock_free(8, base), cfg!(target_has_atomic = "64"));
        assert!(!__atomic_is_lock_free(8, base.add(4)));
        assert!(!__atomic_is_lock_free(0, base));
        assert!(!__atomic_is_lock_free(3, base));
        assert!(!__atomic_is_lock_free(16, base));
        assert!(__atomic_is_lock_free(4, std::ptr::null()));
        assert!(!__atomic_is_lock_free(16, std::ptr::null()));

        // Aligned 8-byte (lock-free path) and misaligned 8-byte (spinlock path).
        exercise_u64(base);
        exercise_u64(base.add(4));

        // 1/2/4-byte sized fetch ops.
        let mut v4 = 10u32;
        assert_eq!(__atomic_fetch_add_4(&mut v4, 5, 5), 10);
        assert_eq!(v4, 15);
        let mut v2 = 0x00F0u16;
        assert_eq!(__atomic_fetch_nand_2(&mut v2, 0x0030, 5), 0x00F0);
        assert_eq!(v2, !(0x00F0u16 & 0x0030));
        let mut v1 = 0xAAu8;
        assert_eq!(__atomic_fetch_xor_1(&mut v1, 0x55, 5), 0xAA);
        assert_eq!(v1, 0xFF);

        // 16-byte generic CAS/load/store/exchange.
        let a = 0x0123_4567_89AB_CDEF_FEDC_BA98_7654_3210u128.to_ne_bytes();
        let b = 0x1111_2222_3333_4444_5555_6666_7777_8888u128.to_ne_bytes();
        let c = 0x9999_AAAA_BBBB_CCCC_DDDD_EEEE_FFFF_0000u128.to_ne_bytes();
        __atomic_store(16, base, a.as_ptr(), 5);
        let mut out = [0u8; 16];
        __atomic_load(16, base, out.as_mut_ptr(), 5);
        assert_eq!(out, a);
        let mut old = [0u8; 16];
        __atomic_exchange(16, base, b.as_ptr(), old.as_mut_ptr(), 5);
        assert_eq!(old, a);
        let mut wrong = a;
        assert!(!__atomic_compare_exchange(16, base, wrong.as_mut_ptr(), c.as_ptr(), 5, 5));
        assert_eq!(wrong, b);
        assert!(__atomic_compare_exchange(16, base, wrong.as_mut_ptr(), c.as_ptr(), 5, 5));
        __atomic_load(16, base, out.as_mut_ptr(), 5);
        assert_eq!(out, c);
    }

    // Multi-threaded contention on misaligned 8-byte and 16-byte CAS.
    struct Shared {
        raw: std::cell::UnsafeCell<Buf>,
    }
    unsafe impl Sync for Shared {}
    let shared = Arc::new(Shared {
        raw: std::cell::UnsafeCell::new(Buf([0u8; 32])),
    });
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let shared = Arc::clone(&shared);
            thread::spawn(move || unsafe {
                let p8 = (*shared.raw.get()).0.as_mut_ptr().add(4);
                let p16 = (*shared.raw.get()).0.as_mut_ptr().add(16);
                for _ in 0..2000 {
                    let mut cur = [0u8; 8];
                    __atomic_load(8, p8, cur.as_mut_ptr(), 5);
                    loop {
                        let next = (u64::from_ne_bytes(cur) + 1).to_ne_bytes();
                        if __atomic_compare_exchange(8, p8, cur.as_mut_ptr(), next.as_ptr(), 5, 5) {
                            break;
                        }
                    }
                    let mut cur16 = [0u8; 16];
                    __atomic_load(16, p16, cur16.as_mut_ptr(), 5);
                    loop {
                        let next16 = (u128::from_ne_bytes(cur16) + 1).to_ne_bytes();
                        if __atomic_compare_exchange(
                            16,
                            p16,
                            cur16.as_mut_ptr(),
                            next16.as_ptr(),
                            5,
                            5,
                        ) {
                            break;
                        }
                    }
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    unsafe {
        let p8 = (*shared.raw.get()).0.as_mut_ptr().add(4);
        let p16 = (*shared.raw.get()).0.as_mut_ptr().add(16);
        let mut r8 = [0u8; 8];
        let mut r16 = [0u8; 16];
        __atomic_load(8, p8, r8.as_mut_ptr(), 5);
        __atomic_load(16, p16, r16.as_mut_ptr(), 5);
        assert_eq!(u64::from_ne_bytes(r8), 8000);
        assert_eq!(u128::from_ne_bytes(r16), 8000);
    }
}
"#,
        )
        .unwrap();

        toolchain::run(
            Command::new(&tc.rustc)
                .args(["--edition=2024", "-Copt-level=2", "-o"])
                .arg(&exe)
                .arg(format!("-Clink-arg={}", atomic_obj.display()))
                .arg(&harness),
        )
        .unwrap();
        toolchain::run(&mut Command::new(&exe)).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn i686_glibc_sysroot_links_misaligned_64bit_c_atomics() {
        let tc = Toolchain::detect().unwrap();
        let target = Target::parse("i686-unknown-linux-gnu.2.17").unwrap();
        if tc.check_target_installed(&target.triple).is_err() {
            return;
        }
        let Ok(clang) = clang::find(&target) else {
            return;
        };

        let sysroot = prepare(&tc, &target).unwrap();
        let sr = sysroot.dir.expect("glibc target has a sysroot dir");
        let dir = temp_test_dir("i686-c-atomic");
        let c_src = dir.join("probe.c");
        let c_obj = dir.join("probe.o");
        let out_bin = dir.join("probe");

        // Mirrors OpenSSL's threads_pthread.c: on i686 System V ABI,
        // alignof(unsigned long long) == 4, so Clang lowers __atomic_* on a
        // uint64_t* to generic runtime helpers.
        fs::write(
            &c_src,
            r#"
struct S {
    unsigned int pad;
    unsigned long long val;
};

int exercise(struct S *s) {
    unsigned long long out = 0;
    unsigned long long want = 42;
    unsigned long long next = 99;
    if (__atomic_is_lock_free(sizeof(s->val), &s->val)) {
        __atomic_store(&s->val, &want, __ATOMIC_SEQ_CST);
    } else {
        __atomic_store(&s->val, &want, __ATOMIC_SEQ_CST);
    }
    __atomic_load(&s->val, &out, __ATOMIC_SEQ_CST);
    _Bool ok = __atomic_compare_exchange(&s->val, &out, &next, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    unsigned long long prev = 0;
    __atomic_exchange(&s->val, &want, &prev, __ATOMIC_SEQ_CST);
    return (int)(ok ? prev : out);
}

int main(void) {
    struct S s = { 0, 1 };
    return exercise(&s) == 99 ? 0 : 1;
}
"#,
        )
        .unwrap();

        toolchain::run(
            clang
                .command()
                .args([
                    "--target=i686-unknown-linux-gnu",
                    "-O2",
                    "-fPIE",
                    "-c",
                    "-o",
                ])
                .arg(&c_obj)
                .arg(&c_src),
        )
        .unwrap();

        // Confirm Clang genuinely emitted the undefined __atomic_* libcalls
        // that broke openssl-sys on i686.
        let obj_bytes = fs::read(&c_obj).unwrap();
        let obj = object::File::parse(obj_bytes.as_slice()).unwrap();
        let undefs: std::collections::BTreeSet<_> = obj
            .symbols()
            .filter(|s| s.is_undefined())
            .filter_map(|s| s.name().ok().map(str::to_string))
            .collect();
        for sym in [
            "__atomic_is_lock_free",
            "__atomic_load",
            "__atomic_store",
            "__atomic_compare_exchange",
            "__atomic_exchange",
        ] {
            assert!(
                undefs.contains(sym),
                "expected clang to emit undefined {sym} on i686 (got {undefs:?})"
            );
        }

        // Link with rust-lld against the generated glibc 2.17 sysroot.
        let libdir = tc.target_libdir(&target.triple);
        let cb = fs::read_dir(&libdir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("libcompiler_builtins-") && n.ends_with(".rlib"))
            })
            .expect("compiler_builtins rlib");
        toolchain::run(
            tc.lld("gnu")
                .arg(sr.join("Scrt1.o"))
                .arg(sr.join("crtbeginS.o"))
                .arg(format!("-L{}", sr.display()))
                .args(["--dynamic-linker=/lib/ld-linux.so.2", "-pie"])
                .arg(&c_obj)
                .args(["-lc"])
                .arg(&cb)
                .args(["-o"])
                .arg(&out_bin),
        )
        .unwrap();
        assert!(out_bin.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumb_glibc_sysroot_builds_arm_helpers() {
        use object::ObjectSection as _;
        let tc = Toolchain::detect().unwrap();
        let target = Target::parse("thumbv7neon-unknown-linux-gnueabihf.2.17").unwrap();
        if tc.check_target_installed(&target.triple).is_err() {
            return;
        }
        let dir = prepare(&tc, &target).unwrap().dir.unwrap();
        let members = ar::read(&dir.join("libc_nonshared.a")).unwrap();
        assert!(members.iter().any(|(n, _)| n == "ns_clear_cache.o"));
        // __aeabi_read_tp's symbol is ARM, so its `bx lr` must be ARM too.
        let (_, tp) = members
            .iter()
            .find(|(n, _)| n == "ns___aeabi_read_tp.o")
            .unwrap();
        let obj = object::File::parse(tp.as_slice()).unwrap();
        let text = obj.section_by_name(".text").unwrap().data().unwrap();
        assert_eq!(text[4..8], 0xe12f_ff1e_u32.to_le_bytes());
    }

    #[test]
    fn armv6_glibc_sysroot_links_c_sync_atomics() {
        let tc = Toolchain::detect().unwrap();
        let target = Target::parse("arm-unknown-linux-gnueabi.2.17").unwrap();
        if tc.check_target_installed(&target.triple).is_err() {
            return;
        }
        let sr = prepare(&tc, &target).unwrap().dir.unwrap();
        let members = ar::read(&sr.join("libc_nonshared.a")).unwrap();
        let (_, sync) = members.iter().find(|(n, _)| n == "ns_arm_sync.o").unwrap();
        let obj = object::File::parse(sync.as_slice()).unwrap();
        for name in [
            "__sync_val_compare_and_swap_1",
            "__sync_fetch_and_add_4",
            "__sync_synchronize",
        ] {
            let sym = obj.symbol_by_name(name).unwrap();
            let SymbolFlags::Elf { st_other, .. } = sym.flags() else {
                unreachable!()
            };
            assert_eq!(st_other & 0x3, object::elf::STV_HIDDEN, "{name}");
        }
        // A failed compare-and-swap skips `__kuser_cmpxchg`, so it has to run
        // the barrier itself to keep its acquire ordering.
        for name in [
            "__sync_val_compare_and_swap_1",
            "__sync_val_compare_and_swap_2",
            "__sync_val_compare_and_swap_4",
        ] {
            use object::{ObjectSection as _, RelocationTarget};
            let sym = obj.symbol_by_name(name).unwrap();
            let section = obj.section_by_index(sym.section_index().unwrap()).unwrap();
            let range = sym.address()..sym.address() + sym.size();
            assert!(
                section.relocations().any(|(offset, reloc)| {
                    range.contains(&offset)
                        && matches!(reloc.target(), RelocationTarget::Symbol(i)
                            if obj.symbol_by_index(i).and_then(|s| s.name()) == Ok("__sync_synchronize"))
                }),
                "{name} should call __sync_synchronize when the comparison fails"
            );
        }
        let Ok(clang) = clang::find(&target) else {
            return;
        };

        // Clang targets a pre-ARMv6 core for arm-*-gnueabi, which has no
        // ldrex/strex, so these become __sync_* libcalls. Clang 20 and 23 emit
        // the same calls for C11 atomics, as in aws-lc's refcount_c11.c.
        let dir = temp_test_dir("armv6-c-sync");
        let c_src = dir.join("probe.c");
        let c_obj = dir.join("probe.o");
        fs::write(
            &c_src,
            r#"
int main(void) {
    static unsigned char b;
    static unsigned short h;
    static unsigned int w;
    __sync_val_compare_and_swap(&b, 0, 1);
    __sync_val_compare_and_swap(&h, 0, 2);
    __sync_val_compare_and_swap(&w, 0, 3);
    __sync_fetch_and_add(&w, 4);
    __sync_synchronize();
    return __sync_lock_test_and_set(&w, 0) == 7 ? 0 : 1;
}
"#,
        )
        .unwrap();
        toolchain::run(
            clang
                .command()
                .args([
                    "--target=arm-unknown-linux-gnueabi",
                    "-O2",
                    "-fPIE",
                    "-c",
                    "-o",
                ])
                .arg(&c_obj)
                .arg(&c_src),
        )
        .unwrap();
        let obj_bytes = fs::read(&c_obj).unwrap();
        let obj = object::File::parse(obj_bytes.as_slice()).unwrap();
        let undefs: std::collections::BTreeSet<_> = obj
            .symbols()
            .filter(|s| s.is_undefined())
            .filter_map(|s| s.name().ok().map(str::to_string))
            .collect();
        assert!(
            undefs.contains("__sync_val_compare_and_swap_4"),
            "expected clang to emit __sync_* libcalls (got {undefs:?})"
        );

        let libdir = tc.target_libdir(&target.triple);
        let cb = fs::read_dir(&libdir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("libcompiler_builtins-") && n.ends_with(".rlib"))
            })
            .expect("compiler_builtins rlib");
        let out_bin = dir.join("probe");
        toolchain::run(
            tc.lld("gnu")
                .arg(sr.join("Scrt1.o"))
                .arg(sr.join("crtbeginS.o"))
                .arg(format!("-L{}", sr.display()))
                .args(["--dynamic-linker=/lib/ld-linux.so.3", "-pie"])
                .arg(&c_obj)
                .args(["-lc"])
                .arg(&cb)
                .args(["-o"])
                .arg(&out_bin),
        )
        .unwrap();
        assert!(out_bin.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn musl_nonshared_has_atomic_helpers_on_both_pointer_widths() {
        let tc = Toolchain::detect().unwrap();
        let t32 = Target::parse("i686-unknown-linux-musl").unwrap();
        if tc.check_target_installed(&t32.triple).is_ok() {
            let sr = prepare(&tc, &t32).unwrap();
            let dir = sr.dir.expect("i686 musl should build libc_nonshared.a");
            let members = ar::read(&dir.join("libc_nonshared.a")).unwrap();
            assert!(
                members.iter().any(|(n, _)| n == "atomic.o"),
                "i686 musl libc_nonshared.a should contain atomic.o"
            );
        }
        let tarm = Target::parse("armv7-unknown-linux-musleabihf").unwrap();
        if tc.check_target_installed(&tarm.triple).is_ok() {
            let sr = prepare(&tc, &tarm).unwrap();
            let dir = sr.dir.expect("armv7 musl should build libc_nonshared.a");
            let members = ar::read(&dir.join("libc_nonshared.a")).unwrap();
            let names: Vec<_> = members.iter().map(|(n, _)| n.as_str()).collect();
            assert!(
                names.contains(&"atomic.o")
                    && names.contains(&"eh_personality.o")
                    && names.contains(&"arm_sync.o"),
                "armv7 musl libc_nonshared.a should contain atomic.o, eh_personality.o and arm_sync.o, got {names:?}"
            );
        }
        let t64 = Target::parse("aarch64-unknown-linux-musl").unwrap();
        if tc.check_target_installed(&t64.triple).is_ok() {
            let dir = prepare(&tc, &t64).unwrap().dir.unwrap();
            let members = ar::read(&dir.join("libc_nonshared.a")).unwrap();
            assert!(members.iter().any(|(name, _)| name == "atomic.o"));
        }
    }

    #[test]
    fn musl_stub_libc_has_alpine_soname_and_only_public_symbols() {
        use object::{Object as _, ObjectSymbol as _};
        let tc = Toolchain::detect().unwrap();
        for (spec, soname) in [
            ("x86_64-unknown-linux-musl", "libc.musl-x86_64.so.1"),
            ("i686-unknown-linux-musl", "libc.musl-x86.so.1"),
            ("armv7-unknown-linux-musleabihf", "libc.musl-armv7.so.1"),
        ] {
            let t = Target::parse(spec).unwrap();
            if tc.check_target_installed(&t.triple).is_err() {
                continue;
            }
            let dir = prepare(&tc, &t).unwrap().dir.unwrap();
            let data = fs::read(dir.join(soname)).unwrap();
            let elf = object::File::parse(data.as_slice()).unwrap();
            let syms: Vec<_> = elf
                .dynamic_symbols()
                .map(|s| s.name().unwrap().to_string())
                .collect();
            // environ is data, which a function stub would break.
            for public in ["malloc", "memcpy", "dlopen", "pthread_create", "environ"] {
                assert!(syms.iter().any(|s| s == public), "{spec}: no {public}");
            }
            // musl's hidden internals are not part of libc.so.
            assert!(
                !syms.iter().any(|s| s == "__libc"),
                "{spec}: exports __libc"
            );
            let environ = elf
                .dynamic_symbols()
                .find(|s| s.name() == Ok("environ"))
                .unwrap();
            assert_eq!(environ.kind(), object::SymbolKind::Data, "{spec}");
            assert_eq!(
                environ.size(),
                if spec.starts_with("x86_64") { 8 } else { 4 }
            );
        }
    }
}
