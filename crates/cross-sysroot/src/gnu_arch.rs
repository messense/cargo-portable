//! Per-architecture glibc facts and `libgcc_s` unwinder tables.

use anyhow::{Context, Result};

use crate::target::GlibcVersion;

pub(crate) struct GnuArch {
    /// Rust target triples that map to this entry.
    pub rust: &'static [&'static str],
    /// Target key in the GNU CABI snapshot.
    pub abilists: &'static str,
    pub ldso: &'static str,
    pub ptr64: bool,
    pub stat_ver: i32,
    pub mknod_ver: i32,
    pub gcc_s: &'static [(&'static str, &'static str)],
    /// Extra assembly for `libc_nonshared.a` (helpers libgcc.a would provide).
    pub nonshared_asm: &'static [(&'static str, &'static str)],
    /// The oldest glibc Rust's standard library supports on this arch.
    pub min_glibc: GlibcVersion,
}

// libgcc_s unwinder ABI, checked against real libgcc_s.so.1 files (CentOS 7
// x86_64 gcc 4.8.5; Debian arm64, i386, powerpc, ppc64el, s390x, riscv64,
// loong64).
pub(crate) const GCC_S: &[(&str, &str)] = &[
    ("_Unwind_Backtrace", "GCC_3.3"),
    ("_Unwind_DeleteException", "GCC_3.0"),
    ("_Unwind_FindEnclosingFunction", "GCC_3.3"),
    ("_Unwind_Find_FDE", "GCC_3.0"),
    ("_Unwind_ForcedUnwind", "GCC_3.0"),
    ("_Unwind_GetCFA", "GCC_3.3"),
    ("_Unwind_GetDataRelBase", "GCC_3.0"),
    ("_Unwind_GetGR", "GCC_3.0"),
    ("_Unwind_GetIP", "GCC_3.0"),
    ("_Unwind_GetIPInfo", "GCC_4.2.0"),
    ("_Unwind_GetLanguageSpecificData", "GCC_3.0"),
    ("_Unwind_GetRegionStart", "GCC_3.0"),
    ("_Unwind_GetTextRelBase", "GCC_3.0"),
    ("_Unwind_RaiseException", "GCC_3.0"),
    ("_Unwind_Resume", "GCC_3.0"),
    ("_Unwind_Resume_or_Rethrow", "GCC_3.3"),
    ("_Unwind_SetGR", "GCC_3.0"),
    ("_Unwind_SetIP", "GCC_3.0"),
    ("__gcc_personality_v0", "GCC_3.3.1"),
];

// ARM EHABI: most symbols are GCC_3.0, the EHABI-specific ones GCC_3.5.
pub(crate) const GCC_S_ARM: &[(&str, &str)] = &[
    ("_Unwind_Backtrace", "GCC_4.3.0"),
    ("_Unwind_Complete", "GCC_3.5"),
    ("_Unwind_DeleteException", "GCC_3.0"),
    ("_Unwind_ForcedUnwind", "GCC_3.0"),
    ("_Unwind_GetCFA", "GCC_3.3"),
    ("_Unwind_GetDataRelBase", "GCC_3.0"),
    ("_Unwind_GetLanguageSpecificData", "GCC_3.0"),
    ("_Unwind_GetRegionStart", "GCC_3.0"),
    ("_Unwind_GetTextRelBase", "GCC_3.0"),
    ("_Unwind_RaiseException", "GCC_3.0"),
    ("_Unwind_Resume", "GCC_3.0"),
    ("_Unwind_Resume_or_Rethrow", "GCC_3.3"),
    ("_Unwind_VRS_Get", "GCC_3.5"),
    ("_Unwind_VRS_Pop", "GCC_3.5"),
    ("_Unwind_VRS_Set", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr0", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr1", "GCC_3.5"),
    ("__aeabi_unwind_cpp_pr2", "GCC_3.5"),
    ("__gnu_unwind_frame", "GCC_3.5"),
    ("__gcc_personality_v0", "GCC_3.3.1"),
];

// __aeabi_read_tp normally comes from libgcc.a; compiler_builtins lacks it.
// `.arm` because Thumb targets otherwise assemble Thumb code under a symbol
// marked as ARM, which callers enter in the wrong state.
pub(crate) const ARM_NONSHARED: &[(&str, &str)] = &[(
    "__aeabi_read_tp",
    ".arm\n.text\n.globl __aeabi_read_tp\n.hidden __aeabi_read_tp\n.type __aeabi_read_tp,%function\n__aeabi_read_tp:\n    mrc p15, 0, r0, c13, c0, 3\n    bx lr\n",
)];

// ARMv4T and ARMv5TE have no TPIDRURO; ask the kernel helper at 0xffff0fe0.
const ARM_LEGACY_NONSHARED: &[(&str, &str)] = &[(
    "__aeabi_read_tp",
    ".text\n.globl __aeabi_read_tp\n.hidden __aeabi_read_tp\n.type __aeabi_read_tp,%function\n__aeabi_read_tp:\n    mvn r0, #0xf000\n    sub pc, r0, #31\n",
)];

// Both RISC-V profiles use LP64D, but Rust sets different glibc floors.
const RISCV64GC: GnuArch = GnuArch {
    rust: &["riscv64gc-unknown-linux-gnu"],
    abilists: "riscv64-linux-gnu",
    ldso: "/lib/ld-linux-riscv64-lp64d.so.1",
    ptr64: true,
    stat_ver: 0,
    mknod_ver: 0,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 29, 0),
};

const MIPS: GnuArch = GnuArch {
    rust: &["mips-unknown-linux-gnu"],
    abilists: "mips-linux-gnueabihf",
    ldso: "/lib/ld.so.1",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};
const MIPS64: GnuArch = GnuArch {
    rust: &["mips64-unknown-linux-gnuabi64"],
    abilists: "mips64-linux-gnuabi64",
    ldso: "/lib64/ld.so.1",
    ptr64: true,
    ..MIPS
};
const MIPS_R6: GnuArch = GnuArch {
    rust: &["mipsisa32r6-unknown-linux-gnu"],
    ldso: "/lib/ld-linux-mipsn8.so.1",
    min_glibc: GlibcVersion::new(2, 23, 0),
    ..MIPS
};
const MIPS64_R6: GnuArch = GnuArch {
    rust: &["mipsisa64r6-unknown-linux-gnuabi64"],
    ldso: "/lib64/ld-linux-mipsn8.so.1",
    min_glibc: GlibcVersion::new(2, 23, 0),
    ..MIPS64
};
pub(crate) const X86_64: GnuArch = GnuArch {
    rust: &[
        "x86_64-unknown-linux-gnu",
        "x86_64-unknown-linux-gnuasan",
        "x86_64-unknown-linux-gnumsan",
        "x86_64-unknown-linux-gnutsan",
    ],
    abilists: "x86_64-linux-gnu",
    ldso: "/lib64/ld-linux-x86-64.so.2",
    ptr64: true,
    stat_ver: 1,
    mknod_ver: 0,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};
const AARCH64: GnuArch = GnuArch {
    rust: &["aarch64-unknown-linux-gnu"],
    abilists: "aarch64-linux-gnu",
    ldso: "/lib/ld-linux-aarch64.so.1",
    ptr64: true,
    stat_ver: 0,
    mknod_ver: 0,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const PPC64: GnuArch = GnuArch {
    rust: &["powerpc64-unknown-linux-gnu"],
    abilists: "powerpc64-linux-gnu",
    ldso: "/lib64/ld64.so.1",
    ptr64: true,
    stat_ver: 1,
    mknod_ver: 1,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const ARM_EABI: GnuArch = GnuArch {
    rust: &["armv7-unknown-linux-gnueabi", "arm-unknown-linux-gnueabi"],
    abilists: "arm-linux-gnueabi",
    ldso: "/lib/ld-linux.so.3",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    gcc_s: GCC_S_ARM,
    nonshared_asm: ARM_NONSHARED,
    min_glibc: GlibcVersion::new(2, 17, 0),
};

const I686: GnuArch = GnuArch {
    rust: &["i686-unknown-linux-gnu", "i586-unknown-linux-gnu"],
    abilists: "x86-linux-gnu",
    ldso: "/lib/ld-linux.so.2",
    ptr64: false,
    stat_ver: 3,
    mknod_ver: 1,
    gcc_s: GCC_S,
    nonshared_asm: &[],
    min_glibc: GlibcVersion::new(2, 17, 0),
};

pub(crate) const GNU_ARCHES: &[GnuArch] = &[
    X86_64,
    GnuArch {
        rust: &["x86_64-unknown-hurd-gnu"],
        abilists: "x86_64-hurd-gnu",
        ldso: "/lib/ld-x86-64.so.1",
        min_glibc: GlibcVersion::new(2, 41, 0),
        ..X86_64
    },
    GnuArch {
        rust: &["i686-unknown-hurd-gnu"],
        abilists: "i686-hurd-gnu",
        ldso: "/lib/ld.so",
        min_glibc: GlibcVersion::new(2, 41, 0),
        ..I686
    },
    GnuArch {
        rust: &["x86_64-unknown-linux-gnux32"],
        abilists: "x86_64-linux-gnux32",
        ldso: "/libx32/ld-linux-x32.so.2",
        ptr64: false,
        ..X86_64
    },
    AARCH64,
    GnuArch {
        rust: &["aarch64_be-unknown-linux-gnu"],
        abilists: "aarch64_be-linux-gnu",
        ldso: "/lib/ld-linux-aarch64_be.so.1",
        ..AARCH64
    },
    MIPS,
    GnuArch {
        rust: &["mipsel-unknown-linux-gnu"],
        abilists: "mipsel-linux-gnueabihf",
        ..MIPS
    },
    MIPS64,
    GnuArch {
        rust: &["mips64el-unknown-linux-gnuabi64"],
        abilists: "mips64el-linux-gnuabi64",
        ..MIPS64
    },
    MIPS_R6,
    GnuArch {
        rust: &["mipsisa32r6el-unknown-linux-gnu"],
        abilists: "mipsel-linux-gnueabihf",
        ..MIPS_R6
    },
    MIPS64_R6,
    GnuArch {
        rust: &["mipsisa64r6el-unknown-linux-gnuabi64"],
        abilists: "mips64el-linux-gnuabi64",
        ..MIPS64_R6
    },
    GnuArch {
        rust: &["riscv32gc-unknown-linux-gnu"],
        abilists: "riscv32-linux-gnu",
        ldso: "/lib/ld-linux-riscv32-ilp32d.so.1",
        ptr64: false,
        min_glibc: GlibcVersion::new(2, 33, 0),
        ..RISCV64GC
    },
    GnuArch {
        rust: &[
            "armv7-unknown-linux-gnueabihf",
            "arm-unknown-linux-gnueabihf",
            "thumbv7neon-unknown-linux-gnueabihf",
        ],
        abilists: "arm-linux-gnueabihf",
        ldso: "/lib/ld-linux-armhf.so.3",
        ..ARM_EABI
    },
    ARM_EABI,
    GnuArch {
        rust: &["armeb-unknown-linux-gnueabi"],
        abilists: "armeb-linux-gnueabi",
        ..ARM_EABI
    },
    GnuArch {
        rust: &[
            "armv4t-unknown-linux-gnueabi",
            "armv5te-unknown-linux-gnueabi",
        ],
        nonshared_asm: ARM_LEGACY_NONSHARED,
        ..ARM_EABI
    },
    I686,
    GnuArch {
        rust: &["powerpc-unknown-linux-gnu"],
        abilists: "powerpc-linux-gnueabihf",
        ldso: "/lib/ld.so.1",
        ptr64: false,
        stat_ver: 3,
        mknod_ver: 1,
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    PPC64,
    GnuArch {
        // glibc's ELFv2 symbol versions start at 2.17 on both endiannesses.
        rust: &[
            "powerpc64le-unknown-linux-gnu",
            "powerpc64-unknown-linux-gnuelfv2",
        ],
        abilists: "powerpc64le-linux-gnu",
        ldso: "/lib64/ld64.so.2",
        ..PPC64
    },
    GnuArch {
        rust: &["sparc-unknown-linux-gnu"],
        abilists: "sparc-linux-gnu",
        ldso: "/lib/ld-linux.so.2",
        ptr64: false,
        stat_ver: 3,
        mknod_ver: 1,
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    GnuArch {
        rust: &["sparc64-unknown-linux-gnu"],
        abilists: "sparc64-linux-gnu",
        ldso: "/lib64/ld-linux.so.2",
        ptr64: true,
        stat_ver: 1,
        mknod_ver: 1,
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    GnuArch {
        rust: &["s390x-unknown-linux-gnu"],
        abilists: "s390x-linux-gnu",
        ldso: "/lib/ld64.so.1",
        ptr64: true,
        stat_ver: 1,
        mknod_ver: 0,
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 17, 0),
    },
    RISCV64GC,
    GnuArch {
        rust: &["riscv64a23-unknown-linux-gnu"],
        min_glibc: GlibcVersion::new(2, 39, 0),
        ..RISCV64GC
    },
    GnuArch {
        rust: &["loongarch64-unknown-linux-gnu"],
        abilists: "loongarch64-linux-gnu",
        ldso: "/lib64/ld-linux-loongarch-lp64d.so.1",
        ptr64: true,
        stat_ver: 0,
        mknod_ver: 0,
        gcc_s: GCC_S,
        nonshared_asm: &[],
        min_glibc: GlibcVersion::new(2, 36, 0),
    },
];

// Keep the vendor target for rustc, but use the matching Linux ABI for
// glibc data, Clang and the supplemental compiler-rt source list.
pub(crate) const VENDOR_TARGETS: &[(&str, &str)] = &[
    ("aarch64-oe-linux-gnu", "aarch64-unknown-linux-gnu"),
    ("armv7-oe-linux-gnueabihf", "armv7-unknown-linux-gnueabihf"),
    ("i686-oe-linux-gnu", "i686-unknown-linux-gnu"),
    ("powerpc64-oe-linux-gnu", "powerpc64-unknown-linux-gnu"),
    ("powerpc64le-oe-linux-gnu", "powerpc64le-unknown-linux-gnu"),
    ("riscv64-oe-linux-gnu", "riscv64gc-unknown-linux-gnu"),
    ("x86_64-oe-linux-gnu", "x86_64-unknown-linux-gnu"),
    ("aarch64-vega-linux-gnu", "aarch64-unknown-linux-gnu"),
    (
        "armv7-vega-linux-gnueabihf",
        "armv7-unknown-linux-gnueabihf",
    ),
    ("x86_64-vega-linux-gnu", "x86_64-unknown-linux-gnu"),
];

pub(crate) fn linux_abi(triple: &str) -> &str {
    VENDOR_TARGETS
        .iter()
        .find_map(|&(vendor, abi)| (vendor == triple).then_some(abi))
        .unwrap_or(triple)
}

impl GnuArch {
    pub(crate) fn floor(&self, triple: &str) -> GlibcVersion {
        if triple.contains("-vega-") {
            GlibcVersion::new(2, 35, 0)
        } else {
            self.min_glibc
        }
    }
}

pub(crate) fn gnu_arch(triple: &str) -> Result<&'static GnuArch> {
    let abi = linux_abi(triple);
    GNU_ARCHES
        .iter()
        .find(|a| a.rust.contains(&abi))
        .with_context(|| {
            let known: Vec<_> = GNU_ARCHES
                .iter()
                .flat_map(|a| a.rust.iter().copied())
                .chain(VENDOR_TARGETS.iter().map(|t| t.0))
                .collect();
            format!(
                "glibc target `{triple}` is not supported yet (supported: {})",
                known.join(", ")
            )
        })
}
