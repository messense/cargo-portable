# Changelog

## 0.5.1

- Run `cargo portable install` and `cargo portable env` outside a Cargo project
  without `Cargo.toml` or `CARGO_TARGET_DIR`. Wrappers go in `--target-dir` or
  `CARGO_TARGET_DIR` when set, and otherwise in a toolchain-keyed cache
  directory under `<cache>/wrappers/<key>/` instead of an unrelated project's
  `target/`.
- Pass extra and third-party Cargo subcommands such as `cargo portable nextest
  run` and `cargo portable tree` through with the cross environment, and place
  `--target` after the subcommand's leading words. Forward `cargo portable help
  <subcommand>` to Cargo, and print a hint when `+toolchain` follows
  `portable`.
- Extend the generated macOS SDK with link stubs for CoreText, CoreAudio,
  AudioToolbox, and UniformTypeIdentifiers, plus expanded CoreGraphics symbols
  and `CGShieldingWindowLevel` in AppKit, so crates such as `cpal`, `font-kit`,
  and `rfd` link without Xcode or `SDKROOT`.
- Print `cargo-portable: note:` hints alongside the original tool output when a
  glibc build links with `+crt-static`, when a guarded `pkg-config` probe fails
  to find a library, or when a compile under the generated macOS SDK fails on a
  missing framework header such as `Cocoa/Cocoa.h`.

## 0.5.0

- Extend the generated macOS SDK with link stubs for AppKit, CoreFoundation,
  CoreGraphics, CoreServices (FSEvents), Foundation, IOKit, OpenDirectory,
  Security, SystemConfiguration, `libobjc`, and `libiconv` so crates such as
  `iana-time-zone`, `ctrlc`, `notify`, and `rustls-native-certs` link without
  Xcode or `SDKROOT`.
- Populate `MaximumDeploymentTarget` and `CanonicalName` in the generated
  macOS `SDKSettings.json` so Clang 20 and Clang 22 accept the SDK, and print
  an `SDKROOT` hint when a link fails on a missing framework or symbol.
- Add FreeBSD system library stubs (`libgeom`, `libkvm`, `libmemstat`,
  `libdevstat`, and `libprocstat`) so crates such as `sysinfo` link on
  FreeBSD targets.
- Export versioned `libgcc_s` DWARF frame registration symbols
  (`__register_frame*` and `__deregister_frame*`) on GNU Linux targets for
  JITs such as Wasmtime and Zellij.
- Compile sysroot helper objects with `--edition=2021` so projects pinned to
  older toolchains such as Rust 1.84 can generate sysroots, and print the
  active `rustc` version and sysroot path when a target's standard library is
  missing.
- Guard `pkg-config` from host libraries on all glibc targets, including when
  the target matches the host triple, unless explicit `PKG_CONFIG_*` search
  paths are set.
- Prepend target-prefixed cross tools to `PATH` (and emit prepended and
  appended entries in order in `cargo portable env`) so pre-installed cross
  compilers do not shadow `cargo-portable`'s pinned sysroot wrappers.
- Resolve native unwinder references against Rust's bundled libunwind on
  static musl targets, including when a dependency ships its own `libunwind.a`.
- Use clang's CL frontend for MSVC dependencies so `libffi-sys` selects
  Clang assembly on x64 and `libz-ng-sys` finds its static library.
- Support case-insensitive MSVC SDK library names and Debug builds of CMake
  projects that predate CMP0091.
- Let CMake find dependencies built for the same Cargo target via `cmake-rs`.

## 0.4.1

- Use the workspace's lockfile for bindgen detection so a parent project's
  `Cargo.lock` won't suppress target headers on the first build.
- Provide target-prefixed compilers and archivers for `configure --host`,
  keeping vendored builds such as `sasl2-sys` from using the host compiler.
- Fix CMake cross builds such as bundled `sdl2-sys`: filter include paths
  from object links, provide `install_name_tool` for macOS targets on Linux,
  and build `libdxguid.a` from MinGW headers on demand.

## 0.4.0

- When `cargo-portable` creates the Cargo `target/` directory before Cargo
  does (to place wrapper links in `target/cargo-portable`), it now also writes
  `target/CACHEDIR.TAG`, matching Cargo's behavior (existing directories are
  left untouched).
- Added `{x86_64,aarch64,i686}-pc-windows-msvc` targets. `cargo portable
  fetch-msvc-sdk` downloads Microsoft's Visual C++ runtime and Windows SDK
  from Microsoft's Visual Studio servers after you accept Microsoft's
  license, checking each file's SHA-256; `CARGO_PORTABLE_MSVC_SDK` uses an
  existing SDK in `xwin splat`'s layout instead. It fetches Visual C++ 14.51
  unless `--crt-version` says otherwise, since later runtimes' C++ headers
  require clang 22. C and C++ compile with clang
  against Microsoft's headers and STL, and links run `rust-lld` as
  `lld-link`.

## 0.3.2

- Fixed `*-windows-gnu` builds of `windows-sys` 0.60 and later, and so of
  anything on current tokio, mio, or dirs: rustc's raw-dylib imports run
  `<arch>-w64-mingw32-dlltool`, which `cargo-portable` now provides itself
  (appended to `PATH`, so an installed binutils `dlltool` still wins;
  `cargo portable env` prints it as an addition to the shell's own `PATH`),
  instead of failing with `error calling dlltool ... No such file or directory`.
- `BINDGEN_EXTRA_CLANG_ARGS_<target>` is now exported by default for cross
  targets when `Cargo.lock` lists `bindgen` (or has not been written yet), so
  `bindgen` parses the target's headers instead of the host's `/usr/include`
  (`'bits/libc-header-start.h' file not found` for `librocksdb-sys` and
  others). Set `CARGO_PORTABLE_BINDGEN=0` to turn it off, or `1` to also set
  it for the host triple.
- Links now map library names build scripts copy from gcc toolchains:
  `-lstdc++` links the bundled `libc++` on Linux and BSD, and on
  `*-windows-gnu`, `-lwinpthread` links rust-mingw's `libpthread` and
  `-latomic` is dropped (fixes `snmalloc-sys`).
- `cc -dumpmachine` and `cc -dumpversion` now answer like clang instead of
  failing in `rust-lld` (libbpf's Makefile).

## 0.3.1

- Fixed links with clang's `--ld-path=` (for example
  `-Clink-arg=--ld-path=/usr/bin/mold`): it now selects mold or wild like
  `-fuse-ld=`, taking precedence as in clang, instead of reaching `rust-lld`
  as `unknown argument '--ld-path=...'`.

## 0.3.0

- Added dynamic linking for musl targets: with
  `-C target-feature=-crt-static`, Rust `cdylib`s (such as musllinux Python
  extensions) and binaries link against `libc.musl-<arch>.so.1`, Alpine's
  soname that auditwheel requires, and load `/lib/ld-musl-<arch>.so.1`. The
  unwinder links statically, so libc is the only dependency. `-shared` links
  by `cargo portable cc` are dynamic too, instead of copying `libc.a` into
  the shared object.
- Added `cargo portable cc` and `cargo portable c++` to compile and link C
  and C++ for a target outside Cargo with the same driver, sysroot, and
  headers that Cargo builds use, for example
  `cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello`.
- Fixed C++ exceptions in executables linked by the `cc`/`c++` driver on
  Linux and BSD (one-step builds, CMake, autoconf): ELF links now pass
  `--eh-frame-hdr` as gcc does, so a thrown exception is no longer
  `std::terminate`. Links done by `rustc` already passed it.
- Added `cargo portable audit [--target <arch>-unknown-linux-gnu.<glibc>] <file>...`
  to report an ELF file's architecture, interpreter, direct dependencies, and
  minimum glibc, and to fail with the offending symbols when it exceeds the
  target's glibc version.
- Added mold and wild as linkers for Linux targets: `-fuse-ld=mold` or
  `-fuse-ld=wild` (for example `-Clink-arg=-fuse-ld=mold` in rustflags)
  now links with that program instead of being ignored. wild is used on
  `x86_64`, `aarch64`, `riscv64gc`, and `loongarch64`; other targets keep
  `rust-lld` and print a note.
- Downloads now verify HTTPS certificates with the operating system's trust
  store instead of a bundled Mozilla root list, so corporate CAs and
  TLS-inspecting proxies work without extra setup. On Linux, `SSL_CERT_FILE`
  and `SSL_CERT_DIR` select the CA bundle.

## 0.2.0

- Added WASI C++ support (`libc++` and `libc++abi` built with
  `-fno-exceptions`), a `wasm-ld` linker wrapper delegating `wasm32-wasip2`
  to `wasm-component-ld`, and the `wasm32-wasip1-threads` target.
- Added opt-in `cargo portable fetch-macos-sdk [--version <ver>] [--list]` to
  download and extract Apple's Command Line Tools macOS SDK from
  `swcdn.apple.com` in pure Rust (`xar`, `pbzx`, and `cpio`) with no external
  tools.
- Added `cargo portable env --bindgen` and `CARGO_PORTABLE_BINDGEN=1` to
  export `BINDGEN_EXTRA_CLANG_ARGS_<target>` with POSIX shell quoting for
  `bindgen`.
- Added automatic `pkg-config` host-leak guarding on cross targets unless
  target `PKG_CONFIG_*` variables are explicitly configured.
- Added comma-separated mirror URL fallback in `CARGO_PORTABLE_DATA_URL` with
  pinned SHA-256 verification preserved across mirrors (opt out with
  `CARGO_PORTABLE_DATA_UNVERIFIED=1`), plus weekly Zig update automation in
  `.github/workflows/zig-update.yml`.
- Provided compiler-rt `__atomic_*` helpers in `libc_nonshared.a` across
  Linux glibc, BSD, and 32-bit musl (`i686` and 32-bit ARM), and dropped
  `-latomic` on BSD links.
- Hardened clang and linker defaults: `--no-default-config` and
  `-internal-externc-isystem` / `-internal-isystem` for clang, cached
  case-insensitive VFS overlay (`-ivfsoverlay`) for MinGW headers on
  non-Windows hosts, `--build-id=sha1` on Linux ELF, `--no-insert-timestamp`
  and `-mno-incremental-linker-compatible` on MinGW, `-headerpad_max_install_names`
  and `-no_warn_duplicate_libraries` on macOS, overridable `--dynamic-linker`,
  and `riscv64gc` ABI and ThinLTO flags.
- Expanded test and CI coverage with host-independent `object`-based ELF, PE,
  and Mach-O header verification tests, a cross-target `bindgen` fixture,
  mixed-case `<Windows.h>` checks in `cdriver`, one-step WASI C++ checks, and
  `i686-unknown-linux-musl` in the nightly `-sys` crate corpus.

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
