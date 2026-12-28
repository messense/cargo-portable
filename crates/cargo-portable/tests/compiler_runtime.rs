//! Exercise the libcalls emitted by clang, not just their symbol names.
use cross_sysroot::{Target, Toolchain, clang};
use std::fs;
use std::process::{Command, Stdio};

fn supports_target(cc: &clang::Clang, target: &Target) -> bool {
    let dir = tempfile::tempdir().unwrap();
    cc.command()
        .arg(format!("--target={}", target.clang_triple()))
        .args(["-x", "c", "-c", "-", "-o"])
        .arg(dir.path().join("probe.o"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn check_c(label: &str, targets: &[&str], source: &str, flags: &[&str]) {
    let tc = Toolchain::detect().unwrap();
    for spec in targets {
        let target = Target::parse(spec).unwrap();
        if tc.needs_build_std(&target).is_err() {
            eprintln!("skipping {spec}: missing target");
            continue;
        }
        let Ok(cc) = clang::find(&target) else {
            eprintln!("skipping {spec}: missing C compiler");
            continue;
        };
        if !supports_target(&cc, &target) {
            eprintln!(
                "skipping {spec}: C compiler {} does not support target {}",
                cc.exe.display(),
                target.clang_triple()
            );
            continue;
        }
        let temp = tempfile::Builder::new().prefix(label).tempdir().unwrap();
        let dir = temp.path();
        fs::write(dir.join("main.c"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
            .current_dir(dir)
            .args(["cc", "--target", spec, "main.c", "-o", "check.exe"])
            .args(flags)
            .output()
            .unwrap();
        assert!(output.status.success(), "{spec}: {output:?}");
        // Static musl executables also run on the corresponding glibc host.
        if tc.host == target.triple || tc.host.replace("-linux-gnu", "-linux-musl") == target.triple
        {
            let status = Command::new(dir.join("check.exe")).status().unwrap();
            assert!(status.success(), "{spec}: {status}");
        } else if target.triple == "armv5te-unknown-linux-gnueabi"
            && std::path::Path::new("/usr/arm-linux-gnueabi/lib/ld-linux.so.3").exists()
            && let Ok(status) = Command::new("qemu-arm")
                .args(["-L", "/usr/arm-linux-gnueabi"])
                .arg(dir.join("check.exe"))
                .status()
        {
            assert!(status.success(), "{spec}: {status}");
        }
    }
}

#[test]
fn solaris_sparcv9_context_and_quad_arithmetic() {
    if Command::new("mold").arg("--version").output().is_err() {
        eprintln!("skipping sparcv9-sun-solaris: mold is not on PATH");
        return;
    }
    check_c(
        "solarish-sparc",
        &["sparcv9-sun-solaris"],
        r#"
#include <ucontext.h>
#include <sys/regset.h>
#include <sys/stack.h>
_Static_assert(REG_PC == 1 && REG_nPC == 2 && REG_SP == 17, "V9 registers");
_Static_assert(sizeof(((ucontext_t *)0)->uc_mcontext.gregs) == 21 * 8, "V9 gregs");
_Static_assert(STACK_BIAS == 2047 && MINFRAME == 176, "V9 stack");
int main(void) {
    volatile long double x = 3.0L, y = 7.0L;
    volatile long double _Complex z = x + 2i;
    char code[64];
    __builtin___clear_cache(code, code + sizeof(code));
    return x * y != 21.0L || z * z != 5 + 12i || z / z != 1;
}
"#,
        &[],
    );
}

#[test]
fn jit_clear_cache() {
    check_c(
        "clear-cache",
        &[
            "aarch64-unknown-freebsd",
            "aarch64-unknown-openbsd",
            "riscv64gc-unknown-freebsd",
            "riscv64gc-unknown-openbsd",
            "mipsel-unknown-linux-gnu.2.17",
            "aarch64-unknown-linux-musl",
            "armv7-unknown-linux-musleabihf",
            "loongarch64-unknown-linux-gnu",
            "s390x-unknown-linux-gnu",
        ],
        r#"
int main(void) {
    char code[64];
    __builtin___clear_cache(code, code + sizeof(code));
    return 0;
}
"#,
        &[],
    );
}

#[test]
fn x87_int128_conversions() {
    check_c(
        "x87-int128",
        &[
            "x86_64-unknown-illumos",
            "x86_64-pc-solaris",
            "x86_64-unknown-openbsd",
            "x86_64-unknown-hurd-gnu",
            "x86_64-unknown-haiku",
            "x86_64-unknown-dragonfly",
        ],
        r#"
int main(void) {
    volatile unsigned __int128 u = (unsigned __int128)1 << 127;
    volatile __int128 i = -((__int128)1 << 100);
    volatile long double x = u, y = i;
    return (unsigned __int128)x != u || (__int128)y != i;
}
"#,
        &[],
    );
}

#[test]
fn x87_to_half_rounds_once() {
    check_c(
        "half",
        &[
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-hurd-gnu",
        ],
        r#"
int main(void) {
#if defined(__FLT16_MANT_DIG__) && __clang_major__ >= 15
    volatile long double above = 1.0L + 0x1p-11L + 0x1p-30L;
    volatile long double tie = 1.0L + 0x1p-11L;
    volatile _Float16 a = above, b = tie;
    if (a != 1.0L + 0x1p-10L || b != 1.0L) return 1;
#endif
    return 0;
}
"#,
        &[],
    );
}

#[test]
fn wide_c11_atomics() {
    check_c(
        "atomics",
        &[
            "x86_64-unknown-linux-gnu",
            "x86_64-unknown-linux-musl",
            "powerpc64le-unknown-linux-gnu",
            "powerpc64le-unknown-linux-musl",
            "riscv64gc-unknown-linux-gnu",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-netbsd",
            "x86_64-unknown-haiku",
            "i686-unknown-haiku",
            "x86_64-pc-windows-gnu",
            "i686-pc-windows-gnu",
        ],
        r#"
typedef struct { unsigned long long a, b; } frame;
static _Atomic(frame) last;
int main(void) {
    frame x = { 123, 456 }, y = { 789, 987 };
    __c11_atomic_store(&last, x, 5);
    frame old = __c11_atomic_load(&last, 5);
    if (old.a != 123 || old.b != 456) return 1;
    old = __c11_atomic_exchange(&last, y, 5);
    if (old.a != 123 || old.b != 456) return 2;
    if (__c11_atomic_compare_exchange_strong(&last, &old, x, 5, 5)) return 3;
    if (old.a != 789 || old.b != 987) return 4;
    if (!__c11_atomic_compare_exchange_strong(&last, &old, x, 5, 5)) return 5;
#ifdef __SIZEOF_INT128__
    static _Atomic(unsigned __int128) counter;
    unsigned __int128 high = (unsigned __int128)1 << 64;
    __c11_atomic_store(&counter, high - 1, 5);
    if (__c11_atomic_fetch_add(&counter, 1, 5) != high - 1) return 6;
    if (__c11_atomic_load(&counter, 5) != high) return 7;
#endif
    return 0;
}
"#,
        &["-latomic"],
    );
}

#[test]
fn haiku_atomics_with_rustc_library_flags() {
    check_c(
        "haiku-root",
        &["x86_64-unknown-haiku", "i686-unknown-haiku"],
        r#"
typedef struct { unsigned long long a, b; } frame;
static _Atomic(frame) last;
int main(void) {
    frame x = { 123, 456 };
    __c11_atomic_store(&last, x, 5);
    frame old = __c11_atomic_load(&last, 5);
    return old.a != 123 || old.b != 456;
}
"#,
        &["-nodefaultlibs", "-lroot", "-lgcc_s"],
    );
}

#[test]
fn generic_arm_uses_rusts_v6_baseline() {
    check_c(
        "armv6",
        &[
            "arm-unknown-linux-gnueabi",
            "arm-unknown-linux-musleabi",
            "arm-unknown-linux-gnueabihf",
            "arm-unknown-linux-musleabihf",
        ],
        r#"
#if __ARM_ARCH != 6
#error expected ARMv6
#endif
static unsigned long long count;
int main(void) {
    if (__atomic_fetch_xor(&count, 1ULL << 41, 5) != 0) return 1;
    return __sync_val_compare_and_swap(&count, 0, 1) != 1ULL << 41;
}
"#,
        &[],
    );
}

#[test]
fn gnu_linux_entry_runs_preinit_once_before_init() {
    check_c(
        "gnu-init",
        &[
            "armv5te-unknown-linux-gnueabi",
            "armv7-unknown-linux-gnueabihf",
            "i686-unknown-linux-gnu",
            "powerpc64le-unknown-linux-gnu",
            "riscv64gc-unknown-linux-gnu",
            "s390x-unknown-linux-gnu",
            "loongarch64-unknown-linux-gnu",
        ],
        r#"
static int sequence;
static void early(void) { sequence = 10 * sequence + 1; }
__attribute__((used,section(".preinit_array"))) static void (*const p)(void) = early;
void selected(void) { sequence = 10 * sequence + 2; }
__attribute__((constructor)) static void init(void) { sequence = 10 * sequence + 3; }
int main(void) { return sequence != 123; }
"#,
        &["-Wl,-init,selected"],
    );
}

#[test]
fn armv5_legacy_atomics() {
    check_c(
        "armv5-sync",
        &[
            "armv5te-unknown-linux-gnueabi",
            "armv5te-unknown-linux-musleabi",
        ],
        r#"
typedef unsigned long long U;
static _Atomic(U) count;
static U word = 0x8000000000000001ULL;
// Call the ABI directly so Clang cannot fold a const atomic load to zero.
extern unsigned load4(const void *, int) __asm__("__atomic_load_4");
extern void load(unsigned, const void *, void *, int) __asm__("__atomic_load");
static const unsigned ro[] = {0, 0x12345678};
static const _Atomic(unsigned) zero = 0;
int main(void) {
    // Newer Clang may bypass __atomic_load_4 and emit CAS(0, 0) directly.
    if (__c11_atomic_load(&zero, 2)) return 19;
    if (load4(ro, 0) || load4(ro + 1, 5) != ro[1]) return 17;
    for (unsigned n = 1; n <= 4; n *= 2) {
        unsigned out = ~0u;
        load(n, ro, &out, 5);
        if (out != (unsigned)(0xffffffffULL << (8 * n))) return 18;
    }
    if (__c11_atomic_fetch_add(&count, 0xffffffffffffffffULL, 5) != 0) return 1;
    if (__c11_atomic_fetch_add(&count, 10, 5) != 0xffffffffffffffffULL) return 2;
    if (__c11_atomic_fetch_add(&count, 7, 5) != 9) return 3;
    if (__atomic_fetch_min(&word, 5, 5) != 0x8000000000000001ULL) return 4;
    if (__atomic_fetch_max(&word, 1ULL << 63, 5) != 5) return 5;
    if (__atomic_fetch_xor(&word, 3, 5) != 1ULL << 63) return 6;
    if (__atomic_exchange_n(&word, 5, 5) != 0x8000000000000003ULL) return 7;
    if (__sync_fetch_and_or(&word, 8) != 5) return 8;
    if (__sync_fetch_and_and(&word, 7) != 13) return 9;
    if (__sync_fetch_and_sub(&word, 4) != 5) return 10;
    if (__sync_fetch_and_nand(&word, 3) != 1) return 11;
    if (__sync_val_compare_and_swap(&word, 0, 1) != ~1ULL) return 12;
    if (!__sync_bool_compare_and_swap(&word, ~1ULL, 42)) return 13;
    if (word != 42) return 14;
    static long long signed_word = 7;
    if (__atomic_fetch_min(&signed_word, -(1LL << 40), 5) != 7) return 15;
    if (__atomic_fetch_max(&signed_word, 5, 5) != -(1LL << 40)) return 16;
    return signed_word != 5;
}
"#,
        &[],
    );
}

#[test]
fn soft_float_builtins_link_without_libm() {
    check_c(
        "soft-float",
        &["armv4t-unknown-linux-gnueabi"],
        r#"
int main(void) {
    volatile double x = 3;
    return (int)(x * x) != 9;
}
"#,
        &[],
    );
}

#[test]
fn powerpc_double_double_arithmetic() {
    check_c(
        "long-double",
        &["powerpc64le-unknown-linux-gnu.2.17"],
        r#"
int main(void) {
    volatile long double x = 9, y = 3;
    volatile long double result = (x + y) * (x - y) / y;
    if ((double)result != 24) return 1;
    volatile long long a = -9007199254740993LL;
    volatile unsigned long long b = 0xfffffffffffffffdULL;
    x = a;
    y = b;
    if ((long long)x != a) return 2;
    return (unsigned long long)y != b;
}
"#,
        &[],
    );
}

#[test]
fn darwin_complex_division() {
    check_c(
        "complex-division",
        &["aarch64-apple-darwin"],
        r#"
int main(void) {
    volatile _Complex double a = 9 + 7i, b = 1 + 1i;
    volatile _Complex float c = 9 + 7i, d = 1 + 1i;
    if (a / b != 8 - 1i) return 1;
    return c / d != 8 - 1i;
}
"#,
        &[],
    );
}

#[test]
fn long_double_complex_and_integer_powers() {
    check_c(
        "complex-powi",
        &[
            "x86_64-unknown-illumos",
            "x86_64-pc-solaris",
            "x86_64-unknown-dragonfly",
            "x86_64-unknown-haiku",
            "i686-unknown-haiku",
            "x86_64-unknown-linux-ohos",
            "i686-unknown-freebsd",
            "x86_64-unknown-freebsd",
            "riscv64gc-unknown-freebsd",
            "riscv64gc-unknown-openbsd",
            "i686-unknown-openbsd",
            "aarch64-unknown-openbsd",
            "x86_64-unknown-openbsd",
            "x86_64-unknown-linux-gnu.2.17",
            "x86_64-unknown-linux-musl",
            "i686-unknown-linux-gnu",
            "i686-unknown-linux-musl",
            "aarch64-unknown-linux-gnu",
            "aarch64-unknown-linux-musl",
            "powerpc-unknown-linux-gnu.2.17",
            "powerpc64le-unknown-linux-gnu",
            "loongarch64-unknown-linux-gnu",
            "riscv32gc-unknown-linux-musl",
            "riscv64gc-unknown-linux-gnu",
            "s390x-unknown-linux-gnu",
        ],
        r#"
typedef long double real;
typedef _Complex long double pair;
// Clang can inline the finite fast path. Also exercise the helper directly.
extern pair multiply(real, real, real, real)
#if __LDBL_MANT_DIG__ == 64
    __asm__("__mulxc3");
#else
    __asm__("__multc3");
#endif
int main(void) {
    volatile pair a = 9 + 7i, b = 7 + 9i;
    pair product = a * b;
    if (__real__ product != 0 || __imag__ product != 130) return 1;
    volatile pair divisor = 2i;
    if (a / divisor != 3.5L - 4.5Li) return 8;
    product = multiply(2, 3, 5, 7);
    if (__real__ product != -11 || __imag__ product != 29) return 2;
    product = multiply(__builtin_infl(), __builtin_nanl(""), 1, 2);
    if (__real__ product != __builtin_infl() || __imag__ product != __builtin_infl()) return 3;
    product = multiply(1 + 0x1p-60L, 1, 1, 1);
    if (__real__ product != 0x1p-60L) return 7;
    volatile int n = 7, zero = 0, min = -2147483647 - 1;
    if (__builtin_powil(9, n) != 4782969) return 4;
    if (__builtin_powil(-2, -n) != -0.0078125L) return 5;
    if (__builtin_powil(0, zero) != 1) return 6;
    return __builtin_powil(-1, min) != 1;
}
"#,
        &[],
    );
}

#[test]
fn standalone_int128_division() {
    check_c(
        "division",
        &[
            "x86_64-unknown-linux-gnu.2.17",
            "x86_64-unknown-linux-musl",
            "x86_64-unknown-freebsd",
            "x86_64-unknown-netbsd",
            "aarch64-pc-windows-gnullvm",
        ],
        r#"
int main(int argc, char **argv) {
    volatile __int128 n = (__int128)argc << 70;
    return n / (argc + 2) <= 0;
}
"#,
        &[],
    );
}

#[test]
fn linker_nostdlib_keeps_the_compiler_runtime() {
    for flags in [&["-Wl,-nostdlib"][..], &["-Xlinker", "-nostdlib"]] {
        check_c(
            "linker-nostdlib",
            &["x86_64-unknown-linux-musl"],
            r#"
int main(void) {
    volatile _Complex long double a = 9 + 7i, b = 2i;
    return a / b != 3.5L - 4.5Li;
}
"#,
            flags,
        );
    }
}
