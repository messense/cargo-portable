//! Trailing object for the legacy tables specified in lld-crt.md.
#![no_std]

core::arch::global_asm!(
    ".pushsection .ctors,\"aw\"",
    ".balign {word}",
    ".global __CTOR_END__",
    ".hidden __CTOR_END__",
    "__CTOR_END__:",
    ".zero {word}",
    ".popsection",
    ".pushsection .dtors,\"aw\"",
    ".balign {word}",
    ".global __DTOR_END__",
    ".hidden __DTOR_END__",
    "__DTOR_END__:",
    ".zero {word}",
    ".popsection",
    word = const core::mem::size_of::<usize>(),
);
