//! musl has no libgcc_s to supply clang's long double libcalls. Keep the
//! extended precision throughout: x87 on x86, IEEE binary128 on AArch64.
#![no_std]

use core::arch::{asm, global_asm};

// Exponentiation by squaring. Keep the base in st(0) and accumulator in
// st(1). Shift the unsigned magnitude so INT_MIN works too.
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
global_asm!(
    r#"
    .globl __powixf2
    .hidden __powixf2
    .type __powixf2,@function
__powixf2:
    fld1
    .if {width} == 64
    fld tbyte ptr [rsp+8]
    mov edx, edi
    .else
    fld tbyte ptr [esp+4]
    mov edx, [esp+16]
    .endif
    mov eax, edx
    test eax, eax
    jns 2f
    neg eax
2:
    shr eax, 1
    jnc 3f
    fmul st(1), st(0)
3:
    test eax, eax
    jz 4f
    fmul st(0), st(0)
    jmp 2b
4:
    fstp st(0)
    test edx, edx
    jns 5f
    fld1
    fdivrp st(1), st(0)
5:
    ret
"#,
    width = const usize::BITS,
);

// Pass the four components by address to Rust, then return the first two
// slots in the ABI's complex result registers (or i386's hidden pointer).
#[cfg(target_arch = "x86_64")]
global_asm!(
    r#"
    .globl __mulxc3
    .hidden __mulxc3
    .type __mulxc3,@function
__mulxc3:
    lea rdi, [rsp+8]
    sub rsp, 8
    call portable_mul_complex
    add rsp, 8
    fld tbyte ptr [rsp+24]
    fld tbyte ptr [rsp+8]
    ret
"#
);

#[cfg(target_arch = "x86")]
global_asm!(
    r#"
    .globl __mulxc3
    .hidden __mulxc3
    .type __mulxc3,@function
__mulxc3:
    lea eax, [esp+8]
    sub esp, 8
    push eax
    call portable_mul_complex
    add esp, 12
    mov eax, [esp+4]
    fld tbyte ptr [esp+8]
    fstp tbyte ptr [eax]
    fld tbyte ptr [esp+20]
    fstp tbyte ptr [eax+12]
    ret 4
"#
);

#[cfg(target_arch = "aarch64")]
global_asm!(
    r#"
    .globl __multc3
    .hidden __multc3
    .type __multc3,%function
__multc3:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp q0, q1, [sp, #16]
    stp q2, q3, [sp, #48]
    add x0, sp, #16
    bl portable_mul_complex
    ldp q0, q1, [sp, #16]
    ldp x29, x30, [sp], #80
    ret
"#
);

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod extended {
    use super::asm;
    // 80 significant bits, with a 12- or 16-byte stack stride.
    #[derive(Clone, Copy)]
    #[repr(C)]
    #[cfg_attr(target_arch = "x86", repr(align(4)))]
    #[cfg_attr(target_arch = "x86_64", repr(align(16)))]
    pub struct Real(pub [u16; 5]);
    pub const INF: Real = Real([0, 0, 0, 0x8000, 0x7fff]);
    pub const ONE: Real = Real([0, 0, 0, 0x8000, 0x3fff]);
    macro_rules! op {
        ($name:ident, $instruction:literal) => {
            pub fn $name(a: Real, b: Real) -> Real {
                let mut result = a;
                unsafe {
                    asm!("fld tbyte ptr [{a}]", "fld tbyte ptr [{b}]", $instruction,
                         "fstp tbyte ptr [{out}]", a=in(reg) &a, b=in(reg) &b,
                         out=in(reg) &mut result, options(nostack));
                }
                result
            }
        };
    }
    op!(mul, "fmulp st(1), st(0)");
    op!(sub, "fsubp st(1), st(0)");
    op!(add, "faddp st(1), st(0)");
}

#[cfg(target_arch = "aarch64")]
mod extended {
    use super::asm;
    use core::arch::aarch64::uint16x8_t;
    #[derive(Clone, Copy)]
    #[repr(C, align(16))]
    pub struct Real(pub [u16; 8]);
    pub const INF: Real = Real([0, 0, 0, 0, 0, 0, 0, 0x7fff]);
    pub const ONE: Real = Real([0, 0, 0, 0, 0, 0, 0, 0x3fff]);
    // compiler_builtins provides the scalar quad arithmetic in q0/q1.
    macro_rules! op {
        ($name:ident, $instruction:literal) => {
            pub fn $name(a: Real, b: Real) -> Real {
                unsafe {
                    let mut value: uint16x8_t = core::mem::transmute(a);
                    let rhs: uint16x8_t = core::mem::transmute(b);
                    asm!($instruction, inout("v0") value, in("v1") rhs, clobber_abi("C"));
                    core::mem::transmute(value)
                }
            }
        };
    }
    op!(mul, "bl __multf3");
    op!(sub, "bl __subtf3");
    op!(add, "bl __addtf3");
}

use extended::*;
const LAST: usize = INF.0.len() - 1;
const ZERO: Real = Real([0; LAST + 1]);

impl Real {
    fn signed(mut self, from: Real) -> Real {
        self.0[LAST] |= from.0[LAST] & 0x8000;
        self
    }
    fn infinite(self) -> bool {
        self.0 == INF.signed(self).0
    }
    fn nan(self) -> bool {
        self.0[LAST] & 0x7fff == 0x7fff && !self.infinite()
    }
    fn normalize(self, infinite_pair: bool) -> Real {
        if infinite_pair || self.nan() {
            (if self.infinite() { ONE } else { ZERO }).signed(self)
        } else {
            self
        }
    }
}

global_asm!(".hidden portable_mul_complex");
#[unsafe(no_mangle)]
unsafe extern "C" fn portable_mul_complex(args: &mut [Real; 4]) {
    let [a, b, c, d] = *args;
    let (ac, bd, ad, bc) = (mul(a, c), mul(b, d), mul(a, d), mul(b, c));
    args[0] = sub(ac, bd);
    args[1] = add(ad, bc);
    // Clang also calls this as its NaN slow path. Recover infinities hidden
    // by inf*0 or inf-inf, including overflow of an intermediate product.
    if args[0].nan() && args[1].nan() {
        let x = a.infinite() || b.infinite();
        let y = c.infinite() || d.infinite();
        if x || y || [ac, bd, ad, bc].into_iter().any(Real::infinite) {
            let (a, b) = (a.normalize(x), b.normalize(x));
            let (c, d) = (c.normalize(y), d.normalize(y));
            args[0] = mul(INF, sub(mul(a, c), mul(b, d)));
            args[1] = mul(INF, add(mul(a, d), mul(b, c)));
        }
    }
}
