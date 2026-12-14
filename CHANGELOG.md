# Changelog

## 0.1.0

First release.

- `cargo portable build|check|clippy|test|run|rustc|doc|install --target
  <target>` cross compiles with only the rustup toolchain: `rustc` as the
  assembler and `rust-lld` as the linker.
- glibc targets at any version from 2.17 (`x86_64-unknown-linux-gnu.2.17`),
  with stub libraries generated from glibc's ABI lists, for `x86_64`,
  `aarch64`, `armv7`, `armv5te`, `i686`, `powerpc64le`, `s390x`, `riscv64gc`
  and `loongarch64`.
- Static musl targets for `x86_64`, `aarch64`, `i686`, `powerpc64le`, `arm`
  and `armv7` (`musleabihf`) via rustup's self-contained musl.
- macOS (`aarch64`, `x86_64` and `universal2-apple-darwin`) targets from any
  host.
- Windows targets for `{x86_64,i686}-pc-windows-gnu` and
  `{x86_64,aarch64}-pc-windows-gnullvm`, with `rust-mingw` import libraries
  and on-demand import libraries generated from mingw-w64 `.def` files.
- FreeBSD (`x86_64`, `aarch64`, `i686`) and NetBSD (`x86_64`) targets with a
  release suffix (`x86_64-unknown-freebsd.15`), using stub libraries from
  zig's BSD symbol lists.
- C and C++ through a stock clang (C++ needs clang 20 or Apple clang 17) or
  zig's bundled one, with a per-OS split header pack built from zig 0.17.1
  (revision `0.17.1-3`) and libc++ built per target, plus C support for
  `wasm32-wasip1` and `wasm32-wasip2`.
- `cc`, `c++`, `ar` and `ranlib` wrappers that also work as plain compilers
  for CMake, autotools and other build systems.
- `cargo portable env` (with optional `--cmake` toolchain file) prints the
  environment for plain cargo, CI scripts and maturin; `cargo portable
  sysroot` prints a target's sysroot.
