# cross-sysroot

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cross-sysroot.svg)](https://crates.io/crates/cross-sysroot)
[![docs.rs](https://docs.rs/cross-sysroot/badge.svg)](https://docs.rs/cross-sysroot/)

Generate cross-compilation sysroots for Rust targets using only `rustc` and
`rust-lld` from the rustup toolchain, plus an optional clang for C and C++.
It is the library behind
[cargo-portable](https://github.com/messense/cargo-portable).

For each target it prepares, and caches:

- glibc targets at any version from 2.17: stub `libc.so.6`, `libm.so.6` and
  the other glibc libraries, exporting each symbol only at the versions that
  release had, plus `Scrt1.o`, `crtbeginS.o`, `libc_nonshared.a` and a
  `libgcc_s.so.1` stub;
- FreeBSD and NetBSD targets at any release: stub libraries from zig's BSD
  symbol lists, plus `Scrt1.o` and `crtbeginS.o` (and `crtendS.o` on NetBSD);
- macOS targets: a minimal SDK holding `libSystem.tbd`;
- Windows GNU (`x86_64`, `i686`) and gnullvm (`x86_64`, `aarch64`) targets:
  rust-mingw's import libraries checked against their published sha256,
  compat helpers for msvcrt, and on-demand import libraries generated from
  mingw-w64 `.def` files;
- for C and C++ (including C for `wasm32-wasip1` and `wasm32-wasip2`): clang
  flags pointing at a header pack built from a pinned zig release, downloaded
  per OS, and libc++/libc++abi built once per target.

Everything is assembled with `rustc --emit=obj` and `global_asm!`, so no
binutils, gcc or cross toolchain is needed.

```rust,no_run
use cross_sysroot::{Target, Toolchain};

fn main() -> anyhow::Result<()> {
    let tc = Toolchain::detect()?;
    let target = Target::parse("aarch64-unknown-linux-gnu.2.17")?;
    let sysroot = cross_sysroot::prepare(&tc, &target)?;
    // Pass this directory to rust-lld with -L, next to sysroot/Scrt1.o.
    println!("{:?}", sysroot.dir);
    Ok(())
}
```

The cache lives in `$CARGO_PORTABLE_CACHE_DIR`, by default the platform
cache directory plus `cargo-portable`.

## License

MIT. The vendored data files keep their own licenses; see `data/LICENSES`.
The compiler-rt ports in `src/rt` keep LLVM's (Apache-2.0 WITH
LLVM-exception).
