# Changelog

## Unreleased

- FreeBSD (`x86_64`, `aarch64`, `i686`) and NetBSD (`x86_64`) targets,
  with a release suffix (`x86_64-unknown-freebsd.15`). Stub libraries come
  from zig's symbol lists; `_start` and NetBSD's frame registration are
  ported from each OS's csu. FreeBSD's `-lkvm`, `-lmemstat`, `-lprocstat`
  and `-ldevstat` are dropped, as zig has no lists for them.
- C for `wasm32-wasip1` and `wasm32-wasip2`, with wasi-libc's headers.
- The header pack gains FreeBSD, NetBSD, OpenBSD and WASI parts
  (revision 0.17.1-3).
- musl for i686, powerpc64le, arm and armv7 (`musleabihf`).
- `armv5te-unknown-linux-gnueabi`, which reads the thread pointer through
  the kernel helper as ARMv5 has no TPIDRURO register.
- `i686-pc-windows-gnu`, with C and C++. Its rust-mingw and crt objects come
  from Rust 1.99, the last release that built them, and cargo-portable fixes
  rustup's `rsbegin.o` and `rsend.o` so panics unwind under `rust-lld`.
- The header pack is split into parts, one per OS plus libc++'s sources, so
  a C build downloads only its target OS's headers (2 MB for Linux instead
  of the whole 9 MB pack). `CARGO_PORTABLE_DATA` now names a directory
  holding the parts' tarballs, or the parts unpacked, and
  `CARGO_PORTABLE_DATA_URL` a base URL.

## 0.1.0

First release.

- `cargo portable build|check|clippy|test|run|rustc|doc|install --target
  <target>` cross compiles with only the rustup toolchain: `rustc` as the
  assembler and `rust-lld` as the linker.
- glibc targets at any version from 2.17 (`x86_64-unknown-linux-gnu.2.17`),
  with stub libraries generated from glibc's ABI lists, for x86_64, aarch64,
  armv7, i686, powerpc64le, s390x, riscv64gc and loongarch64.
- musl, macOS (`aarch64`, `x86_64` and `universal2-apple-darwin`) and
  `x86_64-pc-windows-gnu` targets from any host.
- C and C++ through a stock clang (C++ needs clang 20 or Apple clang 17) or
  zig's bundled one, with a header pack built from zig 0.17.1 and libc++
  built per target.
- `cc`, `c++`, `ar` and `ranlib` wrappers that also work as plain compilers
  for CMake, autotools and other build systems.
- `cargo portable env` prints the environment for plain cargo, CI scripts
  and maturin; `cargo portable sysroot` prints a target's sysroot.
