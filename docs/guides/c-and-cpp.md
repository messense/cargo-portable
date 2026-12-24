# C and C++ dependencies

Crates that compile C or C++ through `cc-rs`, `cmake`, or Autotools use bundled Clang, system Clang, or Zig together with cached target header packs and `libc++`.

## Bundled Clang

GitHub releases unpack Clang and its built-in headers into the `cargo-portable` cache on first use. The **host** determines which compiler ships:

- GNU/Linux and macOS on `x86_64` and `aarch64` ship Clang 23 linked against the active `rustc` toolchain's shared LLVM 23.1 library (Rust 1.99 and 1.100; check `rustc -vV` on other toolchains). If that shared library is missing or incompatible, builds warn and fall back to system Clang or Zig.
- Windows MSVC on `x86_64` and `aarch64` ship standalone Clang 22 with LLVM linked in.
- Other hosts (including Windows `i686`, Linux musl, and source builds) omit Clang. Install system Clang or Zig for C and C++ dependencies. This does not restrict which targets you can cross-compile to.

`cargo portable doctor` checks the bundled compiler and reports its Clang major version and C++ pack without extracting or running the driver.

Set `CLANG` to a single executable name or path to override the compiler for builds. Relative paths such as `./tools/clang` resolve from the working directory. If the override fails `--version`, setup fails even for pure Rust projects, so leave `CLANG` unset when you do not need it. Android's default NDK backend always uses the NDK compiler.

`cargo portable clang` runs the bundled driver directly without fallback, sysroot setup, or linker configuration:

```sh
cargo portable clang --version
cargo portable clang --target=aarch64-linux-musl -ffreestanding -c example.c
```

## Compiler discovery

`cargo-portable` searches for a C and C++ compiler in this order:

1. `$CLANG` (a `clang` executable, or a `zig` executable run as `zig clang`).
2. Bundled Clang, when available and compatible.
3. The newest `clang-NN` on `PATH`.
4. `clang` on `PATH`.
5. `zig` on `PATH`.
6. The `ziglang` Python package (`pip install ziglang`).

Any stock `clang` works for C. For C++, `cargo-portable` selects `libc++` 18 for Clang 16 to 19 or Apple Clang 15 to 16, and `libc++` 22 for Clang 20 or newer or Apple Clang 17 or newer (Zig uses its bundled Clang version). Point `CLANG` at a newer compiler if a dependency needs newer C++ library features such as `std::atomic_ref` or `std::flat_map`. [Windows MSVC targets](windows-msvc.md) use Microsoft's STL instead of `libc++`.

## Using GCC's libstdc++ on GNU/Linux

Use `libstdc++` when a library exposes GCC C++ types such as `std::string` across its binary interface. The default remains `libc++`. For standalone builds, `-stdlib=libstdc++` looks up `g++` on `PATH`:

```sh
cargo portable c++ --target x86_64-unknown-linux-gnu.2.39 -stdlib=libstdc++ hello.cpp -o hello
```

For Cargo, CMake, or a cross compiler, set `CARGO_PORTABLE_GXX` to the target `g++` executable. `cargo portable env` records the resolved paths in the wrappers, so the variable does not need to stay set:

```sh
CARGO_PORTABLE_GXX=aarch64-linux-gnu-g++ cargo portable build --target aarch64-unknown-linux-gnu.2.39
```

Clang still compiles the code. `cargo-portable` queries `g++` for its target headers and `libstdc++.a`, linking `libstdc++.a` statically while keeping glibc dynamic. Do not mix `-lc++` or `-lc++abi` with this mode. The `libstdc++.a` archive must be built for your glibc baseline or older (for glibc 2.17 on `x86_64` and `aarch64`, conda-forge's GCC 13.4.0 with the 2.17 sysroot works).

## Header packs and libc++ caching

GitHub release binaries embed the Linux (glibc, musl, and Linux UAPI) and macOS C header packs on every host and unpack them into the cache on first use. Other header packs download on demand. Source builds (including `cargo install`) download all packs on demand by default.

Builds using `libc++` download the selected sources (about 1 MB), compile `libc++` and `libc++abi` once per target and compiler version, and cache the result.

Zig's macOS C headers are a subset of Xcode's SDK. C crates needing extra macOS headers (such as `sys/syscall.h` for jemalloc) require a full macOS SDK in `SDKROOT`. See the [macOS guide](macos.md).

If you are building `cargo-portable` itself from a checkout and want to embed Clang or header packs, see [Packaging and releases](../development/packaging-and-releases.md).

## Host isolation and pkg-config

Build scripts and proc macros continue to build for the host with the host toolchain. Your `RUSTFLAGS` and `.cargo/config.toml` rustflags apply as usual.

For cross targets and all glibc targets, `cargo-portable` sets a target-specific `PKG_CONFIG_LIBDIR` to an empty value (unless you set it yourself) so the Rust `pkg-config` crate does not pick up host libraries. `PKG_CONFIG_PATH` still adds directories to search. Build scripts that invoke `pkg-config` directly must configure its search paths themselves.

## Using installed target libraries

If a dependency needs a prebuilt target library such as ICU or Fontconfig, install it and its dependencies for the target architecture and libc under one prefix directory (for example `/opt/deps/aarch64/include/...` and `/opt/deps/aarch64/lib/...`), then pass `--native-prefix`:

```sh
cargo portable build --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64
```

Or export it for plain Cargo in a subshell:

```sh
(
  eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64 --bindgen)"
  cargo build --target aarch64-unknown-linux-gnu
)
```

- Pass one prefix and one target per invocation. `--native-prefix` adds `include`, `lib`, and `lib64` to the wrappers and CMake search paths without modifying the generated sysroot, glibc version, or host tools. It enables the CMake toolchain file automatically and adds `include` to `bindgen` when enabled.
- `pkg-config` searches `lib/pkgconfig`, `lib64/pkgconfig`, and `share/pkgconfig` inside the prefix instead of host defaults. Ensure `.pc` files use the actual prefix or `${pcfiledir}`. Prefer target-scoped variables such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` when adding extra paths.
- `cargo portable build` fingerprints the headers, libraries, `.pc`, and `.cmake` files under the prefix so content changes trigger rebuilds while touching files does not. When using `cargo portable env`, rerun `env` in a fresh shell after modifying the prefix.
- You remain responsible for shipping any shared libraries your binary loads at runtime.

## CMake, bindgen, and Autotools

- **CMake**: build commands and `cargo portable env --cmake` export `CMAKE_TOOLCHAIN_FILE_<target>` for `cmake-rs`, stopping CMake's `find_path` and `find_library` from selecting host headers or libraries.
- **bindgen**: build commands automatically export `BINDGEN_EXTRA_CLANG_ARGS_<target>` for cross targets and for host-triple glibc/musl builds when `Cargo.lock` lists `bindgen`, the lockfile is missing, or you pass `--features`, `-F`, or `--all-features`. Override with `CARGO_PORTABLE_BINDGEN=1` (always export) or `CARGO_PORTABLE_BINDGEN=0` (never export). For `cargo portable env`, pass `--bindgen`.
- **Autotools**: for projects running `configure --host=$TARGET`, cross builds and `cargo portable env` (except MSVC and WASI) prepend target-prefixed wrappers such as `aarch64-unknown-linux-gnu-gcc` and `aarch64-apple-darwin-nm` to `PATH`. Unprefixed commands such as `gcc` and `nm` continue targeting the host. Build scripts can also read `NM_<target>`, and CMake toolchain files set `CMAKE_NM` using the built-in [`cargo portable nm`](../reference/cli.md#cargo-portable-nm) symbol reader.

## Compiling C and C++ without Cargo

`cargo portable cc` and `cargo portable c++` invoke the same compiler driver, sysroot, headers, `libc++`, and `rust-lld` linker used by Cargo builds, for one `--target`:

```sh
cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello
cargo portable c++ --target x86_64-pc-windows-gnullvm hello.cpp -o hello.exe
cargo portable cc --target aarch64-apple-darwin -c util.c -o util.o
```

- Compile-only commands (`-c`, `-S`, `-E`) need target headers only and skip the linker sysroot, so you can compile objects before installing the Rust target. Linking still requires the Rust target.
- When compiling and linking multiple sources in one command, independent files compile in parallel up to the available CPU count and link in argument order.
- Every argument other than `--target` and optional `--native-prefix` passes through to the driver. `universal2-apple-darwin` is not supported here. For build systems expecting a compiler path (such as CMake or `./configure`), use `CC_<target>` and `CXX_<target>` from `cargo portable env`.

## Troubleshooting missing target libraries

- **Static linking with glibc**: glibc targets link glibc dynamically because the generated sysroot has no static `libc.a`. Passing `-C target-feature=+crt-static` fails on glibc targets. Build for the matching `*-unknown-linux-musl` target to produce a static Linux binary.
- **`openssl-sys`**: provide a target OpenSSL build through `--native-prefix` or enable the crate's vendored feature (such as `--features vendor-openssl`). Host OS OpenSSL packages do not provide libraries for another target architecture.
- **PyO3**: set `PYO3_CROSS_PYTHON_VERSION` or enable a stable ABI feature such as `abi3-py39`. For Linux extension modules, use `maturin` or enable `pyo3/extension-module` so Cargo does not link `libpython`. Embedding Python still requires the target Python library.
