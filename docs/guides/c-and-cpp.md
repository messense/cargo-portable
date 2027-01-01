---
icon: lucide/code
---

# Build C and C++ dependencies

Cross-compile crates that build C or C++ through `cc-rs`, CMake, `bindgen`, or Autotools, link prebuilt target libraries with `--native-prefix`, or switch to GCC's `libstdc++`.

For bundled Clang availability, the 6-step compiler discovery order, and `libc++` version mappings, see [Compilers, hosts, and C++ runtimes](../reference/compilers.md). For how host isolation and wrapper caching work, see [How cargo-portable works](../explanation/how-it-works.md).

## Override the C and C++ compiler

`cargo-portable` discovers bundled Clang, system `clang`, or `zig` automatically. To force a specific compiler (for example, a newer Clang for newer `libc++` features such as `std::atomic_ref` or `std::flat_map`), set `CLANG` to an executable name or path:

```sh
CLANG=clang-20 cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

Relative paths such as `./tools/clang` resolve from the current working directory. If `CLANG` fails `--version`, setup fails even for pure Rust projects, so leave `CLANG` unset when you do not need an override. The default Android NDK backend always uses the NDK's compiler.

To inspect which compiler and C++ pack `cargo-portable` selects without modifying the cache, run:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

Run `cargo portable clang` to invoke the bundled Clang driver directly without discovery, sysroot setup, or linker configuration:

```sh
cargo portable clang --version
cargo portable clang --target=aarch64-linux-musl -ffreestanding -c example.c
```

## Use GCC's `libstdc++` on GNU/Linux

By default, GNU/Linux C++ builds use LLVM's `libc++`. Switch to `libstdc++` when linking against a library that exposes GCC C++ types such as `std::string` across its binary interface.

For standalone C++ compilation, pass `-stdlib=libstdc++` (uses `g++` on `PATH`):

```sh
cargo portable c++ --target x86_64-unknown-linux-gnu.2.39 -stdlib=libstdc++ hello.cpp -o hello
```

For Cargo, CMake, or a cross target, set `CARGO_PORTABLE_GXX` to the target `g++` executable:

```sh
CARGO_PORTABLE_GXX=aarch64-linux-gnu-g++ \
  cargo portable build --target aarch64-unknown-linux-gnu.2.39
```

Clang still compiles the code while querying `g++` for headers and linking `libstdc++.a` statically. Do not mix `-lc++` or `-lc++abi` with this mode. Ensure `libstdc++.a` was built for your glibc baseline or older (for glibc 2.17 on `x86_64` and `aarch64`, conda-forge's GCC 13.4.0 with the 2.17 sysroot works). `cargo portable env` records the resolved paths inside the wrappers, so `CARGO_PORTABLE_GXX` does not need to stay set afterward.

## Link prebuilt target libraries with `--native-prefix`

When a crate depends on a prebuilt target library such as ICU or Fontconfig, install the library and its headers for the target architecture and libc under one prefix directory (for example `/opt/deps/aarch64/include` and `/opt/deps/aarch64/lib`), then pass `--native-prefix`:

```sh
cargo portable build --target aarch64-unknown-linux-gnu.2.17 \
  --native-prefix /opt/deps/aarch64
```

To use `--native-prefix` with plain Cargo in a subshell:

```sh
(
  eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64 --bindgen)"
  cargo build --target aarch64-unknown-linux-gnu
)
```

Keep these rules in mind when using `--native-prefix`:

- Pass one prefix and one target per invocation. `--native-prefix` adds `include`, `lib`, and `lib64` to the wrappers and CMake search paths without changing the generated sysroot, glibc version, or host tools. It enables the CMake toolchain file automatically and adds `include` to `bindgen` when enabled.
- `pkg-config` searches `lib/pkgconfig`, `lib64/pkgconfig`, and `share/pkgconfig` inside the prefix instead of host defaults. Ensure `.pc` files use the actual prefix or `${pcfiledir}`. Prefer target-scoped variables such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` when adding extra paths.
- `cargo portable build` fingerprints headers, libraries, `.pc`, and `.cmake` files under the prefix so content edits trigger rebuilds while touching timestamps does not. When using `cargo portable env`, rerun `env` in a fresh shell after editing the prefix.
- Ship any dynamic libraries your binary loads at runtime alongside the application.

## Configure CMake, `bindgen`, and Autotools

`cargo-portable` configures common native build tools automatically during Cargo builds:

- **CMake (`cmake-rs`):** Build commands export `CMAKE_TOOLCHAIN_FILE_<target>` automatically for all targets except Android. `cargo portable env` exports it automatically for Windows MSVC and when you pass `--native-prefix`. Pass `--cmake` to `cargo portable env` for other targets.
- **`bindgen`:** Build commands export `BINDGEN_EXTRA_CLANG_ARGS_<target>` automatically for cross targets and host-triple glibc/musl builds when `Cargo.lock` lists `bindgen`, the lockfile is absent, or `--features`, `-F`, or `--all-features` is passed. Override with `CARGO_PORTABLE_BINDGEN=1` (always export) or `CARGO_PORTABLE_BINDGEN=0` (never export). For plain Cargo, pass `--bindgen` to `cargo portable env`.

    With a combined Clang bundle, `LIBCLANG_PATH` stays available even if a target header pack is missing. Native builds that need no pack only unpack Clang automatically when `Cargo.lock` lists `bindgen` or `clang-sys`. Set `CARGO_PORTABLE_BINDGEN=1` if you need bindgen on a first native build without a lockfile. A lockfile listing only `clang-sys` enables library discovery without adding bindgen flags.

    Automatic setup uses `cargo tree` to check that all selected `clang-sys` dependencies enable `runtime` (the default for `bindgen`). It sets `CLANG_PATH` to the matching driver so bindgen finds compatible builtin headers. Native macOS builds using only `clang-sys` keep Xcode's driver discovery for SDK headers while loading bundled libclang.

    You can override these paths in the shell, Cargo's `[env]` table, or `--config`. Setting `LIBCLANG_PATH` disables both defaults. Setting `CLANG_PATH` overrides just the driver.

    Direct dynamic or static linking requires host development libraries. Automatic setup leaves system discovery in place for these builds, when it cannot resolve features, or when you select another compiler with `CLANG`. `env --bindgen` and `CARGO_PORTABLE_BINDGEN=1` explicitly request runtime setup without checking features. Set `LIBCLANG_PATH` yourself if you need only their header flags.

- **Autotools (`configure --host=$TARGET`):** Cross builds and `cargo portable env` (except MSVC and WASI) prepend target-prefixed wrappers such as `aarch64-unknown-linux-gnu-gcc` and `aarch64-apple-darwin-nm` to `PATH`. Build scripts can also read `NM_<target>`, and CMake toolchain files set `CMAKE_NM` to the built-in [`cargo portable nm`](../reference/cli.md#cargo-portable-nm).
- **Direct `pkg-config` calls:** Build scripts that invoke `pkg-config` directly (instead of through the `pkg-config` crate) must configure search paths themselves.

## Compile standalone C and C++ files

If your project has no Cargo manifest, see [Cross-compile standalone C and C++ projects](standalone-c-and-cpp.md) for direct compiler commands, Make, and CMake.

## Troubleshoot common native dependency errors

Use these fixes for common native crate build failures:

- **Static linking fails on glibc (`+crt-static`):** The generated glibc sysroot contains no static `libc.a`. Build for the matching `*-unknown-linux-musl` target to produce a static Linux executable.
- **`openssl-sys` cannot find OpenSSL:** Supply a target OpenSSL installation through `--native-prefix`, or enable the crate's vendored feature (such as `--features vendor-openssl`). Host OS OpenSSL packages do not provide libraries for another architecture.
- **PyO3 fails looking for target Python:** Set `PYO3_CROSS_PYTHON_VERSION` or enable a stable ABI feature such as `abi3-py39`. For Linux extension modules, build with `maturin` or enable `pyo3/extension-module` so Cargo does not link `libpython`. Embedding Python requires the target Python library.
- **macOS C crates miss headers such as `sys/syscall.h`:** Point `SDKROOT` at a full macOS SDK. See [Use a full macOS SDK](macos.md#use-a-full-macos-sdk).
