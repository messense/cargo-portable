//! `__cpu_model`, `__cpu_features2` and `__cpu_indicator_init`, which clang's
//! `__builtin_cpu_supports`, `__builtin_cpu_is("intel")` and function
//! multiversioning read. A port of the feature detection in LLVM 19's
//! compiler-rt `cpu_model/x86.c` (Apache-2.0 WITH LLVM-exception); rustc's
//! compiler_builtins lacks it. The CPU type and subtype stay 0, so
//! `__builtin_cpu_is` with a CPU name such as "haswell" is always false.
#![no_std]

#[cfg(target_arch = "x86")]
use core::arch::x86::__cpuid_count;
#[cfg(target_arch = "x86_64")]
use core::arch::x86_64::__cpuid_count;

core::arch::global_asm!(
    ".hidden __cpu_model",
    ".hidden __cpu_features2",
    ".hidden __cpu_indicator_init"
);

#[repr(C)]
pub struct ProcessorModel {
    vendor: u32,
    cpu_type: u32,
    subtype: u32,
    features: [u32; 1],
}

#[unsafe(no_mangle)]
pub static mut __cpu_model: ProcessorModel = ProcessorModel {
    vendor: 0,
    cpu_type: 0,
    subtype: 0,
    features: [0],
};

#[unsafe(no_mangle)]
pub static mut __cpu_features2: [u32; 3] = [0; 3];

// compiler-rt runs it as a constructor with priority 101.
#[used]
#[unsafe(link_section = ".init_array.00101")]
static INIT: extern "C" fn() -> i32 = __cpu_indicator_init;

// What a feature needs the OS to save besides its CPUID bit.
const NONE: u8 = 0;
const AVX: u8 = 1;
const AVX512: u8 = 2;
const AMX: u8 = 3;

// (leaf, subleaf, register: eax ebx ecx edx, bit, feature number, OS state)
#[rustfmt::skip]
const FEATURES: &[(u32, u32, u8, u8, u8, u8)] = &[
    (0x1, 0, 3, 15, 0, NONE), // CMOV
    (0x1, 0, 3, 23, 1, NONE), // MMX
    (0x1, 0, 3, 25, 3, NONE), // SSE
    (0x1, 0, 3, 26, 4, NONE), // SSE2
    (0x1, 0, 2, 0, 5, NONE), // SSE3
    (0x1, 0, 2, 1, 19, NONE), // PCLMUL
    (0x1, 0, 2, 9, 6, NONE), // SSSE3
    (0x1, 0, 2, 12, 14, NONE), // FMA
    (0x1, 0, 2, 13, 46, NONE), // CMPXCHG16B
    (0x1, 0, 2, 19, 7, NONE), // SSE4_1
    (0x1, 0, 2, 20, 8, NONE), // SSE4_2
    (0x1, 0, 2, 22, 58, NONE), // MOVBE
    (0x1, 0, 2, 23, 2, NONE), // POPCNT
    (0x1, 0, 2, 25, 18, NONE), // AES
    (0x1, 0, 2, 29, 49, NONE), // F16C
    (0x1, 0, 2, 30, 69, NONE), // RDRND
    (0x1, 0, 2, 26, 81, AVX), // XSAVE
    (0x7, 0, 1, 0, 50, NONE), // FSGSBASE
    (0x7, 0, 1, 2, 73, NONE), // SGX
    (0x7, 0, 1, 3, 16, NONE), // BMI
    (0x7, 0, 1, 5, 10, AVX), // AVX2
    (0x7, 0, 1, 8, 17, NONE), // BMI2
    (0x7, 0, 1, 11, 71, NONE), // RTM
    (0x7, 0, 1, 16, 15, AVX512), // AVX512F
    (0x7, 0, 1, 17, 22, AVX512), // AVX512DQ
    (0x7, 0, 1, 18, 70, NONE), // RDSEED
    (0x7, 0, 1, 19, 40, NONE), // ADX
    (0x7, 0, 1, 21, 27, AVX512), // AVX512IFMA
    (0x7, 0, 1, 24, 44, NONE), // CLWB
    (0x7, 0, 1, 26, 25, AVX512), // AVX512PF
    (0x7, 0, 1, 27, 24, AVX512), // AVX512ER
    (0x7, 0, 1, 28, 23, AVX512), // AVX512CD
    (0x7, 0, 1, 29, 74, NONE), // SHA
    (0x7, 0, 1, 30, 21, AVX512), // AVX512BW
    (0x7, 0, 1, 31, 20, AVX512), // AVX512VL
    (0x7, 0, 2, 0, 65, NONE), // PREFETCHWT1
    (0x7, 0, 2, 1, 26, AVX512), // AVX512VBMI
    (0x7, 0, 2, 4, 64, NONE), // PKU
    (0x7, 0, 2, 5, 79, NONE), // WAITPKG
    (0x7, 0, 2, 6, 31, AVX512), // AVX512VBMI2
    (0x7, 0, 2, 7, 75, NONE), // SHSTK
    (0x7, 0, 2, 8, 32, NONE), // GFNI
    (0x7, 0, 2, 9, 78, AVX), // VAES
    (0x7, 0, 2, 10, 33, AVX), // VPCLMULQDQ
    (0x7, 0, 2, 11, 34, AVX512), // AVX512VNNI
    (0x7, 0, 2, 12, 35, AVX512), // AVX512BITALG
    (0x7, 0, 2, 14, 30, AVX512), // AVX512VPOPCNTDQ
    (0x7, 0, 2, 22, 68, NONE), // RDPID
    (0x7, 0, 2, 23, 90, NONE), // KL
    (0x7, 0, 2, 25, 42, NONE), // CLDEMOTE
    (0x7, 0, 2, 27, 60, NONE), // MOVDIRI
    (0x7, 0, 2, 28, 59, NONE), // MOVDIR64B
    (0x7, 0, 2, 29, 48, NONE), // ENQCMD
    (0x7, 0, 3, 2, 28, AVX512), // AVX5124VNNIW
    (0x7, 0, 3, 3, 29, AVX512), // AVX5124FMAPS
    (0x7, 0, 3, 5, 88, NONE), // UINTR
    (0x7, 0, 3, 8, 37, AVX512), // AVX512VP2INTERSECT
    (0x7, 0, 3, 14, 72, NONE), // SERIALIZE
    (0x7, 0, 3, 16, 77, NONE), // TSXLDTRK
    (0x7, 0, 3, 18, 63, NONE), // PCONFIG
    (0x7, 0, 3, 22, 87, AMX), // AMX_BF16
    (0x7, 0, 3, 23, 94, AVX512), // AVX512FP16
    (0x7, 0, 3, 24, 85, AMX), // AMX_TILE
    (0x7, 0, 3, 25, 86, AMX), // AMX_INT8
    (0x7, 1, 0, 0, 109, NONE), // SHA512
    (0x7, 1, 0, 1, 108, NONE), // SM3
    (0x7, 1, 0, 2, 110, NONE), // SM4
    (0x7, 1, 0, 3, 105, NONE), // RAOINT
    (0x7, 1, 0, 4, 93, AVX), // AVXVNNI
    (0x7, 1, 0, 5, 36, AVX512), // AVX512BF16
    (0x7, 1, 0, 7, 102, NONE), // CMPCCXADD
    (0x7, 1, 0, 21, 103, AMX), // AMX_FP16
    (0x7, 1, 0, 22, 89, NONE), // HRESET
    (0x7, 1, 0, 23, 99, AVX), // AVXIFMA
    (0x7, 1, 3, 4, 100, AVX), // AVXVNNIINT8
    (0x7, 1, 3, 5, 101, AVX), // AVXNECONVERT
    (0x7, 1, 3, 8, 106, AMX), // AMX_COMPLEX
    (0x7, 1, 3, 10, 107, AVX), // AVXVNNIINT16
    (0x7, 1, 3, 14, 104, NONE), // PREFETCHI
    (0x7, 1, 3, 15, 112, NONE), // USERMSR
    (0x7, 1, 3, 19, 113, NONE), // AVX10_1_256
    (0x7, 1, 3, 21, 111, NONE), // APXF
    (0xd, 1, 0, 0, 83, AVX), // XSAVEOPT
    (0xd, 1, 0, 1, 82, AVX), // XSAVEC
    (0xd, 1, 0, 3, 84, AVX), // XSAVES
    (0x80000001, 0, 2, 0, 54, NONE), // LAHF_LM
    (0x80000001, 0, 2, 5, 57, NONE), // LZCNT
    (0x80000001, 0, 2, 6, 11, NONE), // SSE4_A
    (0x80000001, 0, 2, 8, 66, NONE), // PRFCHW
    (0x80000001, 0, 2, 11, 13, NONE), // XOP
    (0x80000001, 0, 2, 15, 56, NONE), // LWP
    (0x80000001, 0, 2, 16, 12, NONE), // FMA4
    (0x80000001, 0, 2, 21, 76, NONE), // TBM
    (0x80000001, 0, 2, 29, 61, NONE), // MWAITX
    (0x80000001, 0, 3, 29, 55, NONE), // LM
    (0x80000008, 0, 1, 0, 45, NONE), // CLZERO
    (0x80000008, 0, 1, 9, 80, NONE), // WBNOINVD
    (0x14, 0, 1, 4, 67, NONE), // PTWRITE
    (0x19, 0, 1, 2, 92, NONE), // WIDEKL
];

// Feature numbers the rules below use, from compiler-rt's ProcessorFeatures.
const F_AVX: u32 = 9;
const F_AVX10_1_512: u32 = 114;
const X86_64_LEVELS: [(u32, &[u32]); 4] = [
    (95, &[55, 4]),                      // baseline: lm, sse2
    (96, &[46, 2, 54, 8]),               // v2: cx16, popcnt, lahf_lm, sse4.2
    (97, &[10, 16, 17, 49, 14, 57, 58]), // v3: avx2, bmi, bmi2, f16c, fma, lzcnt, movbe
    (98, &[21, 23, 22, 20]),             // v4: avx512bw, avx512cd, avx512dq, avx512vl
];

fn cpuid(leaf: u32, sub: u32) -> [u32; 4] {
    #[allow(unused_unsafe)]
    let r = unsafe { __cpuid_count(leaf, sub) };
    [r.eax, r.ebx, r.ecx, r.edx]
}

fn xgetbv() -> u32 {
    let eax: u32;
    unsafe {
        core::arch::asm!("xgetbv", in("ecx") 0, out("eax") eax, out("edx") _, options(nomem, nostack));
    }
    eax
}

fn set(f: &mut [u32; 4], n: u32) {
    if let Some(w) = f.get_mut((n / 32) as usize) {
        *w |= 1 << (n % 32);
    }
}

fn has(f: &[u32; 4], n: u32) -> bool {
    f.get((n / 32) as usize)
        .is_some_and(|w| w >> (n % 32) & 1 != 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn __cpu_indicator_init() -> i32 {
    let model = &raw mut __cpu_model;
    if unsafe { (*model).vendor } != 0 {
        return 0;
    }
    let [max, vendor, ..] = cpuid(0, 0);
    if max < 1 {
        unsafe { (*model).vendor = 3 };
        return -1;
    }
    let ecx1 = cpuid(1, 0)[2];
    let osxsave = ecx1 >> 27 & 1 != 0;
    let xcr0 = if osxsave { xgetbv() } else { 0 };
    let avx = ecx1 & (3 << 27) == 3 << 27 && xcr0 & 6 == 6;
    let os_saves = [
        true,
        avx,
        avx && xcr0 & 0xe0 == 0xe0,
        osxsave && xcr0 & (3 << 17) == 3 << 17,
    ];
    let max_ext = cpuid(0x8000_0000, 0)[0];
    let max_sub7 = if max >= 7 { cpuid(7, 0)[0] } else { 0 };

    let mut f = [0u32; 4];
    let mut last = (u32::MAX, u32::MAX, [0u32; 4]);
    for &(leaf, sub, reg, bit, feature, os) in FEATURES {
        let present = if leaf >= 0x8000_0000 {
            max_ext >= leaf
        } else {
            max >= leaf && (leaf != 7 || sub <= max_sub7)
        };
        if !present || !os_saves.get(os as usize).copied().unwrap_or(false) {
            continue;
        }
        if (last.0, last.1) != (leaf, sub) {
            last = (leaf, sub, cpuid(leaf, sub));
        }
        if last.2.get(reg as usize).is_some_and(|r| r >> bit & 1 != 0) {
            set(&mut f, feature as u32);
        }
    }
    if avx {
        set(&mut f, F_AVX);
    }
    if max >= 7
        && max_sub7 >= 1
        && cpuid(7, 1)[3] >> 19 & 1 != 0
        && max >= 0x24
        && cpuid(0x24, 0)[1] >> 18 & 1 != 0
    {
        set(&mut f, F_AVX10_1_512);
    }
    for (level, needs) in X86_64_LEVELS {
        if !needs.iter().all(|&n| has(&f, n)) {
            break;
        }
        set(&mut f, level);
    }

    unsafe {
        (*model).features[0] = f[0];
        *(&raw mut __cpu_features2) = [f[1], f[2], f[3]];
        (*model).vendor = match vendor {
            0x756e_6547 => 1, // GenuineIntel
            0x6874_7541 => 2, // AuthenticAMD
            _ => 3,
        };
    }
    0
}
