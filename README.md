# cargo-portable

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cargo-portable.svg)](https://crates.io/crates/cargo-portable)
[![docs.rs](https://docs.rs/cargo-portable/badge.svg)](https://docs.rs/cargo-portable/)

Cross compile Rust projects to other targets and older glibc versions using
only the rustup toolchain: `rustc` is the assembler and `rust-lld` the
linker. Crates that build C or C++ also need a stock `clang`, or zig's
bundled one. No Docker, gcc or cross toolchain is involved.

```sh
rustup target add aarch64-unknown-linux-gnu
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

## Installation

Prebuilt binaries for Linux, macOS and Windows are attached to each
[GitHub release](https://github.com/messense/cargo-portable/releases):

```sh
# Linux and macOS
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh
# Windows
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"
# With cargo-binstall
cargo binstall cargo-portable
# From source
cargo install cargo-portable
```

The `.2.17` suffix pins the glibc version the binary needs (on FreeBSD
and NetBSD, a suffix such as `.15` pins the oldest release it runs on); without it,
glibc targets default to the oldest version Rust supports: 2.17 on most
architectures.

| Targets | Status |
| --- | --- |
| `{x86_64,aarch64,armv7,i686,powerpc64le,s390x}-unknown-linux-gnu[eabihf][.<glibc>]`, `armv5te-unknown-linux-gnueabi[.<glibc>]` | glibc 2.17 to 2.44 |
| `riscv64gc-unknown-linux-gnu[.<glibc>]`, `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.29 / 2.36 (the oldest Rust supports there) to 2.44 |
| `{x86_64,aarch64,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv7}-unknown-linux-musleabihf` | static, via rustup's self-contained musl |
| `{x86_64,aarch64}-apple-darwin` | `libSystem` only, on any host; frameworks need a real SDK in `SDKROOT` (see below) |
| `universal2-apple-darwin` | builds both macOS targets; `build` merges each executable, dylib and static library into `target/universal2-apple-darwin/` |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,aarch64}-pc-windows-gnullvm` | import libraries downloaded once from `static.rust-lang.org` |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 (the default) or later, stubs from zig's FreeBSD symbol lists |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 (the default) or later |
| `wasm32-wasip1`, `wasm32-wasip2` | C only; rustc links with rustup's wasi-libc (older Apple clang lacks the wasm32 target; use Homebrew LLVM or zig on macOS) |

## Commands

```text
cargo portable build|check|clippy|test|run|rustc|doc|install --target <target> [cargo args]
cargo portable env --target <target> [--shell sh|fish|powershell] [--cmake]   # env vars for plain cargo, CI or maturin
cargo portable sysroot --target <target>                             # prepare and print the sysroot path
```

For each target, cargo-portable sets `CARGO_TARGET_<T>_LINKER`, `CC_<t>`,
`CXX_<t>`, `AR_<t>` and `RANLIB_<t>` to links to itself under
`target/cargo-portable/<target>/`. Invoked as `cc`, the executable turns
gcc-style link lines into a `rust-lld` command; as `ar` and `ranlib` it
writes archives itself. Build scripts and proc macros still build for the
host with the host's own toolchain. Nothing else changes in cargo's
environment: your `RUSTFLAGS` and `.cargo/config.toml` rustflags apply as
usual, and off macOS `SDKROOT` is set when building for macOS.

Cargo applies a linker set for the host's own triple to build scripts and
proc macros too, so switching between it and another target would rebuild
them every time. When a build has only the host triple as its target,
cargo-portable passes the linker as `-C linker` in `CARGO_ENCODED_RUSTFLAGS`
instead, followed by the rustflags cargo would otherwise use, read from your
environment and config files. Builds with several targets or a `--config`
argument keep `CARGO_TARGET_<T>_LINKER`.

The wrappers also work as plain compilers for CMake, autotools and other
build systems: like gcc, `cc` adds the startup files and default libraries
(libc, and libc++ for `c++`) unless given `-nostartfiles`, `-nodefaultlibs`
or `-nostdlib`, and `cc x.c -o x` compiles with clang and links with
`rust-lld`. zig's macOS headers, which the header pack uses, are a subset of
the SDK's, so some C code does not build for macOS targets yet (jemalloc,
for one, needs `sys/syscall.h`).

`env --cmake` also sets `CMAKE_TOOLCHAIN_FILE_<target>`, which the `cmake`
crate reads, to a toolchain file next to the wrappers. Besides naming the
wrappers, it roots CMake's `find_path` and `find_library` in the target's
sysroot; without it they find the host's `/usr/include` and libraries.

Every glibc version of a target builds into the same `target/<triple>/`
directory, so building `.2.17` after `.2.28` replaces its artifacts; use a
separate `--target-dir` to keep both.

## Use with maturin and other tools

`cargo portable env` prints the environment for plain cargo, so tools that
run cargo themselves work too. For example, a manylinux2014 wheel for
aarch64 (glibc 2.17) from any host:

```sh
rustup target add aarch64-unknown-linux-gnu
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
maturin build --release --target aarch64-unknown-linux-gnu --compatibility manylinux2014
```

## Compared with other tools

| | cargo-portable | [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) | [cross](https://github.com/cross-rs/cross) |
| --- | --- | --- | --- |
| Needs | rustup; clang for C/C++ | zig | Docker or Podman |
| Linker | rust-lld | zig's lld | each target's gcc |
| glibc version | any from 2.17, per build | any from 2.17, per build | the image's |
| C/C++ | clang with a header pack; libc++ | zig cc; libc++ | gcc; libstdc++ |
| Targets | glibc, musl, macOS, windows-gnu/gnullvm, FreeBSD, NetBSD, WASI (C) | glibc, musl, macOS, windows-gnu | most Rust targets, with `cross test` under qemu |

For `*-pc-windows-msvc`, use [cargo-xwin](https://github.com/rust-cross/cargo-xwin).

## How glibc pinning works

The `cross-sysroot` crate generates, per target and glibc version, stub
`libc.so.6`, `libm.so.6` and the other glibc libraries from zig's `abilists`
file (vendored in `crates/cross-sysroot/data`), exporting each symbol only at
the versions that existed in that glibc release. It also writes `Scrt1.o`,
`libc_nonshared.a` and a `libgcc_s.so.1` stub. `libc_nonshared.a` also
carries the compiler-rt helpers clang-built C calls and Rust's
`compiler_builtins` lacks: `__cpu_model` for `__builtin_cpu_supports` on x86,
and `__clear_cache` on ARM. Everything is assembled with
`rustc --emit=obj` and `global_asm!` and linked with `rust-lld`, and cached in
`$CARGO_PORTABLE_CACHE_DIR` (default: the platform cache directory).

## C and C++

Crates that compile C or C++ (through `cc-rs`, `cmake` and the like) need
clang: `$CLANG`, else the newest `clang-NN` on `PATH`, else `clang`, else
`zig` on `PATH` (run as `zig clang`), else the zig of the `ziglang` Python
package (`pip install ziglang`). Any
stock clang works for C, and clang 20 or newer (Apple clang 17 or newer, zig 0.15 or newer) for
C++, whose libc++ needs it; it gets the target triple, `-nostdlibinc` and the header
pack's include directories. The header pack is built from a pinned zig
release by `scripts/build-header-pack.py` and split into parts, one per OS
plus libc++'s sources, so the first C build for a target downloads only its
OS's headers (about 2 MB for Linux, 0.7 MB for macOS and 5.5 MB for
Windows) and the first C++ build another 1.1 MB. For C++, libc++ and
libc++abi are built from the pack's sources once per target and libc version
(about 15 seconds on 4 cores) and cached.

Rust's windows-gnu target links `msvcrt.dll`, so C code for it compiles
against msvcrt (`__MSVCRT_VERSION__=0x600`), and cargo-portable adds the
`__imp_` pointers and helpers the newer mingw-w64 headers expect to
rust-mingw's import libraries. Rust 1.100 stopped publishing rust-mingw for
`i686-pc-windows-gnu`, and its `crt2.o` there is an x86_64 object, so that
target takes both from Rust 1.99, whose mingw-w64 and libgcc do not depend
on the Rust release.

The gnullvm targets link the UCRT and libunwind, as llvm-mingw does. Their
rust-mingw ships only the import libraries Rust's standard library needs, so
when a link names another Windows DLL, such as `-ladvapi32`, cargo-portable
generates its import library with `rust-lld` from the mingw-w64 definitions
in the header pack. CMake's default `-luuid` gets an empty library: code
that uses one of its COM GUIDs fails to link, naming it.

| Variable | Effect |
| --- | --- |
| `CLANG` | clang to use, or a `zig` executable to run as `zig clang` |
| `CARGO_PORTABLE_CACHE_DIR` | cache location |
| `CARGO_PORTABLE_DATA` | a directory holding the header pack's `.tar.xz` parts, or the parts unpacked, instead of downloading |
| `CARGO_PORTABLE_DATA_URL` | another base URL for the header pack's parts |
| `CARGO_PORTABLE_RUST_MINGW` | a local `rust-mingw-*.tar.xz` instead of downloading |
| `CARGO_PORTABLE_VERBOSE` | print each `rust-lld` command |

## macOS SDKs

Darwin targets link against a generated SDK holding only `libSystem.tbd`, on
macOS hosts too, so the result does not depend on the installed Xcode. Setting
`SDKROOT` when running cargo-portable uses that SDK instead, for linking
frameworks and for C code that includes their headers. On macOS hosts
cargo-portable leaves `SDKROOT` unset, so build scripts still compile for the
host with Xcode's SDK. The `rust-lld` in Rust 1.99 and older cannot
read the `.tbd` files of Xcode 27 SDKs, which list an `arm64e.x1` target it
does not know; the generated SDK leaves that target out.

## Testing

`scripts/ci-test.sh build <dir>` builds the fixtures in `tests/fixtures` for
every target: `hello` (pure Rust, with no C toolchain on `PATH`), `rustlib`
(`linkme` and `inventory` registries, a cdylib, and a `cargo test` binary),
`ctest` (`ring` and bundled SQLite through cc-rs), `cpptest` (C++ with
libc++ and a host-C build dependency), `cdriver` (CMake and a one-step `c++`
command), `sysdeps` (`libz-ng-sys` through CMake and `tikv-jemalloc-sys`
through autoconf) and `wasic` (C for WASI through cc-rs and a one-step `cc`
command).
`scripts/ci-test.sh run <dir>...` runs the binaries the host can run: Linux
binaries under qemu-user (glibc 2.17 ones with CentOS 7's own `ld-2.17.so` as
interpreter for x86_64, i686, aarch64, armv7 and ppc64le) and Windows ones
under wine on Linux, Darwin
binaries on macOS, Windows binaries on Windows. CI builds on Linux, macOS and
Windows hosts and runs every host's binaries on all three;
`.github/workflows/ci.yml` shows the setup each needs. C++ needs clang 20 or
newer (Apple clang 17).

## License

MIT. The vendored data files keep their own licenses; see `crates/cross-sysroot/data/LICENSES`.
The compiler-rt ports in `crates/cross-sysroot/src/rt` keep LLVM's (Apache-2.0
WITH LLVM-exception, in `LICENSE.TXT` there).
