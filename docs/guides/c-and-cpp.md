# C and C++ dependencies

Crates that compile C or C++ through `cc-rs`, `cmake`, or Autotools use bundled Clang, system Clang, or Zig together with cached target header packs and `libc++`.

## Bundled Clang

GitHub releases unpack Clang and its built-in headers into the `cargo-portable` cache on first use. The **host** determines which compiler ships:

- GNU/Linux and macOS on `x86_64` and `aarch64` use Clang 23 with the selected `rustc` toolchain's shared LLVM 23.1 library. Rustup's Rust 1.99 and 1.100 ship LLVM 23.1. Check `rustc -vV` for the LLVM version on other toolchains. If the library is missing or incompatible, builds fall back to system Clang or Zig.
- Windows MSVC on `x86_64` and `aarch64` uses standalone Clang 22 with LLVM linked in.
- All other hosts, including Windows `i686` and Linux musl, omit Clang. Install Clang or Zig for C and C++ dependencies. This does not affect targeting those platforms from other hosts.

Builds warn when they fall back from bundled Clang and name the replacement compiler. `cargo portable doctor` checks the bundled archive and reports its Clang major version and C++ pack without extracting or running the driver.

Set `CLANG` to a single executable name or path to override the compiler for builds. Relative paths like `./tools/clang` resolve from the directory where you run `cargo portable`. If the override fails its `--version` check, setup fails even for Rust-only projects. Leave `CLANG` unset if you don't need a native compiler. Android always uses the NDK compiler.

`cargo portable clang` always runs the bundled driver directly, without fallback and without the sysroot or linker setup that `cargo portable cc` and `c++` provide:

```sh
cargo-portable clang --version
cargo portable clang --target=aarch64-linux-musl -ffreestanding -c example.c
```

When `cargo portable cc` or `c++` compiles and links several sources in one command, it compiles independent files in parallel up to the available CPU count, then links in argument order. Under Cargo or Make, the parent build controls parallelism. Compile-only commands and `cargo portable clang` pass through to the compiler.

## Compiler discovery

`cargo-portable` checks these sources in order to find a C and C++ compiler:

1. `$CLANG` (a `clang` executable, or a `zig` executable run as `zig clang`).
2. The bundled compiler, when enabled and compatible.
3. The newest `clang-NN` on `PATH`.
4. `clang` on `PATH`.
5. `zig` on `PATH`.
6. The `ziglang` Python package (`pip install ziglang`).

Any stock `clang` works for C. For C++, `cargo-portable` selects `libc++` 18 for Clang 16 to 19 or Apple Clang 15 to 16, and `libc++` 22 for Clang 20 or newer or Apple Clang 17 or newer. Zig uses its bundled Clang version. If a dependency needs newer C++ library features such as `std::atomic_ref` or `std::flat_map`, point `CLANG` to a newer compiler. [Windows MSVC targets](windows-msvc.md) use Microsoft's STL instead of `libc++`.

## Using GCC's libstdc++ on GNU/Linux

Use `libstdc++` when a library exposes GCC C++ types such as `std::string` across its binary interface. The default remains `libc++`. For a standalone build, `-stdlib=libstdc++` looks up `g++` on `PATH`:

```sh
cargo portable c++ --target x86_64-unknown-linux-gnu.2.39 -stdlib=libstdc++ hello.cpp -o hello
```

For Cargo, CMake, or a cross compiler, set `CARGO_PORTABLE_GXX` to one target G++ executable. It selects `libstdc++` for both compilation and linking. `cargo portable env` records the resolved paths in the wrappers, so the variable need not stay set.

```sh
CARGO_PORTABLE_GXX=aarch64-linux-gnu-g++ cargo portable build --target aarch64-unknown-linux-gnu.2.39
```

Clang still compiles the code. `cargo-portable` asks G++ for its target, C++ headers and `libstdc++.a`, and links that archive statically while keeping glibc dynamic. Do not mix `-lc++` or `-lc++abi` with this mode.

For glibc 2.17, conda-forge's GCC 13.4.0 with the 2.17 sysroot works on x86_64 and AArch64. `__has_include` sees `threads.h` starting at glibc 2.28 and `sys/single_threaded.h` starting at 2.32, so libstdc++ can select its fallback on older targets. The archive itself must still be built for your glibc baseline or older.

## Header packs and libc++ caching

GitHub release binaries include the Linux (glibc, musl and Linux UAPI) and macOS C header packs on every host. Each pack unpacks into the cache on first use. Other packs download on demand. Source builds, including `cargo install`, download all packs on demand by default.

To embed both packs from a checkout, run `python3 scripts/download-headers.py` with the GitHub CLI installed. Set `CARGO_PORTABLE_HEADER_DIR` to the absolute path of `.cache/headers` and build with `cargo build --release --features embedded-headers`. This feature is independent of `embedded-clang`.

Builds using `libc++` still download the selected sources (about 1 MB). `cargo-portable` compiles `libc++` and `libc++abi` once per target and compiler version and caches the result.

Zig's macOS C headers are a subset of Xcode's SDK. C crates that need extra macOS headers (such as `sys/syscall.h` for jemalloc) require a full macOS SDK in `SDKROOT`. See the [macOS guide](macos.md).

## Host isolation and pkg-config

Build scripts and proc macros continue to build for the host with the host toolchain. Your `RUSTFLAGS` and `.cargo/config.toml` rustflags apply as usual.

For cross targets and all glibc targets, `cargo-portable` prevents the Rust `pkg-config` crate from searching host default directories by setting a target-specific `PKG_CONFIG_LIBDIR` to an empty value unless you set it yourself. `PKG_CONFIG_PATH` still adds directories to search. Build scripts that invoke `pkg-config` directly must configure its search paths themselves. Even when the Rust target matches the host, a glibc build uses a pinned sysroot that may lack headers for host libraries. When `pkg-config` finds no library, its error ends with a note naming the variables to set.

## Using installed target libraries

If a dependency requires a native library such as ICU or Fontconfig, install it and its dependencies for the target architecture and libc under a single prefix directory. For example, with `/opt/deps/aarch64/include/fontconfig/fontconfig.h` and `/opt/deps/aarch64/lib/libfontconfig.a`:

```sh
cargo portable build --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64
```

You can also export the prefix for plain Cargo in a subshell:

```sh
(
  eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64 --bindgen)"
  cargo build --target aarch64-unknown-linux-gnu
)
```

Use one prefix and one target per invocation. `--native-prefix` adds `include`, `lib`, and `lib64` to the target wrappers and CMake search paths without changing the generated sysroot, glibc version, or host tools. It enables the CMake toolchain file automatically. `bindgen` uses the same `include` directory when enabled.

`cargo portable build` fingerprints `include`, `lib`, `lib64`, `share/pkgconfig`, and `share/cmake` at setup, including symlinks and the files they point to. It also tracks `.cmake` files in `share/<name>` and the `cmake` or `CMake` subdirectories there, including versioned names such as `share/Probe-1.2/cmake`. Changing these inputs changes the compiler and linker paths together, so Cargo can also rebuild unrelated target crates. Touching files or reinstalling identical contents keeps the same paths. On Unix, the `native-prefix-v1` cache saves file digests between builds. If the cache or reliable file identities are unavailable, setup reads the files again.

`cargo portable env` exports a snapshot of the wrapper paths. After changing a prefix, run it again in a fresh shell. Plain `cargo build` with a new linker path alone may still skip a binding generator that doesn't track its headers. Use `cargo portable build` or have the build script declare `cargo:rerun-if-changed` for those inputs.

With `--native-prefix`, the target's `pkg-config` searches `lib/pkgconfig`, `lib64/pkgconfig`, and `share/pkgconfig` instead of host defaults. Use `.pc` files installed with the actual prefix or relative to `${pcfiledir}` because `cargo-portable` does not prepend the generated sysroot to `.pc` paths. Explicit `PKG_CONFIG_PATH` entries still take priority, and `PKG_CONFIG_LIBDIR` replaces this search. Prefer target-specific variables such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` so host and target builds do not share paths. You remain responsible for shipping any shared libraries the target binary needs at runtime.

## CMake, bindgen, and Autotools

- **CMake**: build commands and `cargo portable env --cmake` export `CMAKE_TOOLCHAIN_FILE_<target>` for `cmake-rs`, stopping CMake's `find_path` and `find_library` from selecting host headers or libraries.
- **bindgen**: build commands automatically export `BINDGEN_EXTRA_CLANG_ARGS_<target>` for cross targets and for glibc or musl on the host triple when `Cargo.lock` lists `bindgen`, the lockfile is missing, or you pass `--features`, `-F`, or `--all-features`. Override this automatic detection with `CARGO_PORTABLE_BINDGEN=1` (always export) or `CARGO_PORTABLE_BINDGEN=0` (never export). For `cargo portable env`, pass `--bindgen`.
- **Autotools**: for projects that run `configure --host=$TARGET`, cross builds and `cargo portable env` (except MSVC and WASI) prepend target-prefixed tools such as `aarch64-unknown-linux-gnu-gcc` to `PATH`. Those wrappers use `cargo-portable`'s pinned sysroot instead of any pre-installed cross toolchain, while unprefixed commands such as `gcc` still target the host.

For example, when building jemalloc for macOS from Linux, `configure` finds `aarch64-apple-darwin-nm` or `x86_64-apple-darwin-nm` and can read Mach-O symbols without installing LLVM tools. You still need a [full macOS SDK](macos.md) for the headers. Build scripts can use `NM_<target>` (replace hyphens with underscores), and CMake toolchain files set `CMAKE_NM`. The wrappers use the same [symbol reader as `cargo portable nm`](../reference/cli.md#cargo-portable-nm). They do not replace the host's `nm`.

## Compiling C and C++ without Cargo

`cargo portable cc` and `cargo portable c++` invoke the same driver, sysroot, headers, `libc++`, and `rust-lld` link step that Cargo builds use, for one `--target`:

```sh
cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello
cargo portable c++ --target x86_64-pc-windows-gnullvm hello.cpp -o hello.exe
cargo portable cc --target aarch64-apple-darwin -c util.c -o util.o
```

Compile-only commands such as `-c`, `-S`, and `-E` need the target headers but skip the linker sysroot. You can compile objects before installing the Rust target. Linking still requires the Rust target, and embedded Clang on GNU/Linux and macOS still needs the host Rust toolchain's shared LLVM.

Every argument other than `--target` and optional `--native-prefix` goes directly to the driver, which accepts standard gcc and clang flags (`-c`, `-I`, `-D`, `-L`, `-l`, `-Wl,...`). `universal2-apple-darwin` is not supported here. For build systems that need a compiler executable path, such as CMake or `./configure`, use the `CC_<target>` and `CXX_<target>` wrappers from `cargo portable env`.

## Embedding Clang from source

Source builds omit Clang by default. To embed a native compiler from a checkout, run [`scripts/build-clang.sh`](https://github.com/messense/cargo-portable/blob/main/scripts/build-clang.sh) in an empty directory with the host triple as its argument. Unix builds need CMake, Ninja, Python and a C++ compiler. Use rustup on shared LLVM hosts, Clang, patchelf, unzip and zstd on GNU/Linux, and Git Bash with 7-Zip on Windows.

On GNU/Linux the script first builds `cargo-portable` without embedded Clang. Its compiler wrappers target glibc 2.17 and use checksum-pinned GCC 13.4.0 headers and static libstdc++ from conda-forge. No Conda installation is required. On these two hosts the application release uses the same glibc pin when building itself with cargo-dist. Both workflows audit the resulting ELF file and run it with the CentOS 7 loader.

Set `CARGO_PORTABLE_CLANG_ARCHIVE` to the absolute path of the resulting `clang.tar.xz` and build with `cargo build --release --features embedded-clang`. The archive must contain `bin/clang` (`bin/clang.exe` on Windows) and `lib/clang/<major>/include`.

On Unix, Ninja compiles one translation unit per available CPU in parallel and runs one link at a time. Set `CMAKE_BUILD_PARALLEL_LEVEL` to a positive job count to override the compile limit.

## Updating the release compilers

For hosts that bundle Clang, the Release workflow downloads the archive pinned in [`scripts/clang-manifest.json`](https://github.com/messense/cargo-portable/blob/main/scripts/clang-manifest.json) for both pull requests and tags. It verifies the SHA-256 digest and GitHub build attestation before embedding the archive. Missing or unverified compilers fail packaging. Using bundled Clang requires neither GitHub CLI nor a separate compiler download.

The [Nightly workflow](https://github.com/messense/cargo-portable/blob/main/.github/workflows/nightly.yml) checks `rustc +beta -vV` daily. When beta changes LLVM major or minor version, update the Rust fork and toolchain pins in `scripts/build-clang.sh`, the shared library checks in `crates/cross-sysroot/src/clang.rs`, and the Clang, Release and Nightly workflows together. Test the new driver with beta on GNU/Linux and macOS. Plan the application release for the Rust stable transition: older toolchains will need system Clang or Zig once the bundle switches.

To change the bundled compilers:

1. Land the build recipe on `main`. Run the [Clang workflow](https://github.com/messense/cargo-portable/blob/main/.github/workflows/clang.yml) on `main` with a new positive revision number. It builds each host from scratch and publishes `clang-<revision>` as a prerelease, leaving the latest application release unchanged.
2. Download `clang-manifest.json` from that release into `scripts/`. Check its `source` against the workflow run's commit and review the target list and hashes.
3. Submit the manifest change for review. Packaging verifies each archive against the pinned commit, `refs/heads/main`, and `.github/workflows/clang.yml` on GitHub-hosted runners. To reproduce that check locally, run `bash scripts/download-clang.sh <host-triple>` with an authenticated GitHub CLI and `jq`.

## Troubleshooting missing target libraries

- **Static linking with glibc**: glibc targets link glibc dynamically because the generated sysroot has no static `libc.a`. Passing `-C target-feature=+crt-static` fails to link on glibc targets. To produce a static Linux binary, build for the matching `*-unknown-linux-musl` target instead.
- **`openssl-sys`**: provide a target build of OpenSSL (for example through `--native-prefix`) or enable the project's vendored feature (such as `--features vendor-openssl` for `typst-cli`). Installing the host OS's OpenSSL development package does not supply libraries for a different architecture.
- **PyO3**: specify the target Python version with `PYO3_CROSS_PYTHON_VERSION` or enable a stable ABI feature such as `abi3-py39`. For Linux extension modules, use the project's `maturin` configuration. Direct Cargo builds may need the same features (such as `--features pyo3/extension-module` for `nh3`) to avoid linking `libpython`. Embedding Python still requires the target Python library.
