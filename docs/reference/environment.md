---
icon: lucide/sliders-horizontal
---

# Environment variables

`cargo-portable` reads these environment variables to configure compilers, SDKs, caches, mirrors, offline mode, and diagnostics.

## Common `cargo-portable` variables

| Variable | Effect |
| --- | --- |
| `CARGO_PORTABLE_CACHE_DIR` | Override the managed cache directory (defaults to the platform cache directory). |
| `CARGO_PORTABLE_ACCEPT_MSVC_LICENSE` | `true`, `yes`, or `1` (case-insensitive) accepts the [Visual Studio Build Tools license](https://go.microsoft.com/fwlink/?LinkId=2327714) and allows online `prepare` to fetch missing MSVC SDKs. Other values give no consent. No other command uses this variable. |
| `CARGO_PORTABLE_MSVC_SDK` | Path to a Visual C++ runtime and Windows SDK in `xwin splat` layout for `*-pc-windows-msvc`, used instead of `fetch-msvc-sdk`. |
| `CARGO_PORTABLE_GXX` | Select [GCC `libstdc++`](compilers.md#c-standard-library-selection) on GNU/Linux by pointing at the target `g++` executable. |
| `CARGO_PORTABLE_BINDGEN` | Set to `1` to force bindgen setup, including header flags for host targets, or `0` to disable automatic library and header setup in build commands. |
| `CARGO_PORTABLE_ANDROID_BACKEND` | `ndk` (default) or [`portable`](targets.md#experimental-android-builds-without-an-ndk) for NDK-free Android builds. [RISC-V Android](targets.md#risc-v-android) always uses `portable` and rejects `ndk`. |
| `CARGO_PORTABLE_VERBOSE` | When non-empty, print every linker command line (`rust-lld`, `mold`, `wild`, or GNU `ld`) to stderr. |

## Offline and custom asset overrides

Use these variables for air-gapped caches, internal mirrors, or custom sysroots. For offline setup steps, see [Prepare offline builds and manage the cache](../guides/offline-and-cache.md).

| Variable | Effect |
| --- | --- |
| `CARGO_PORTABLE_DATA` | Trusted local header directory. Unpacked parts take precedence over `.tar.xz` parts. Both override embedded packs and mirrors. Local header tarballs need not match the compiled-in digest. The portable Android sysroot archive still requires its pinned hash. |
| `CARGO_PORTABLE_DATA_URL` | One or more comma-separated base URLs tried in order when downloading header packs or the Android sysroot. A SHA-256 mismatch falls back to the next mirror. Takes precedence over embedded packs. |
| `CARGO_PORTABLE_DATA_UNVERIFIED` | Set to `1` to disable SHA-256 verification for custom header packs via `CARGO_PORTABLE_DATA_URL`. Android archives always require the pinned hash. |
| `CARGO_PORTABLE_ANDROID_SYSROOT` | Trusted unpacked portable Android sysroot. Overrides the managed cache, archive, and mirrors. |
| `CARGO_PORTABLE_MUSL_SOURCE` | Path to the pinned `musl-1.2.5.tar.gz` for musl targets without prebuilt `std` (SHA-256 verified before caching). |
| `CARGO_PORTABLE_RUST_MINGW` | Path to a local `rust-mingw-*.tar.xz` archive, or the pinned LLVM-MinGW UCRT archive below for `i686-pc-windows-gnullvm`. |
| `CARGO_PORTABLE_I686_RUST_STD` | Path to `rust-std-1.99.0-i686-pc-windows-gnu.tar.xz` for 32-bit Windows GNU startup objects (SHA-256 verified). |

### Pinned offline assets

Exact archives and inputs required when running `cargo portable prepare --offline`:

| Target | Required local input |
| --- | --- |
| Windows MinGW (except `i686-pc-windows-gnullvm`) | Set `CARGO_PORTABLE_RUST_MINGW` to a local `rust-mingw-*.tar.xz` archive. |
| `i686-pc-windows-gnu` | Set `CARGO_PORTABLE_RUST_MINGW` to [rust-mingw 1.99.0](https://static.rust-lang.org/dist/rust-mingw-1.99.0-i686-pc-windows-gnu.tar.xz) and `CARGO_PORTABLE_I686_RUST_STD` to [rust-std 1.99.0](https://static.rust-lang.org/dist/rust-std-1.99.0-i686-pc-windows-gnu.tar.xz) for 32-bit `crt2.o` and `dllcrt2.o` (active Rust toolchain stays unchanged). |
| `i686-pc-windows-gnullvm` | Set `CARGO_PORTABLE_RUST_MINGW` to the exact [LLVM-MinGW UCRT 20261215 archive](https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz) on every host. |
| Musl targets without prebuilt `std` | Set `CARGO_PORTABLE_MUSL_SOURCE` to [musl-1.2.5.tar.gz](https://musl.libc.org/releases/musl-1.2.5.tar.gz). Nightly Rust, `rust-src`, and cached Cargo dependencies are also required. |
| [OpenHarmony](targets.md#openharmony) | Shared `ohos` header pack in `CARGO_PORTABLE_DATA` plus Clang for each architecture to build startup objects and LLVM `libunwind`. |
| [Portable Android](targets.md#experimental-android-builds-without-an-ndk) | Place [cross-sysroot-android-20261223.tar.xz](https://github.com/messense/cargo-portable/releases/download/android-20261223/cross-sysroot-android-20261223.tar.xz) in `CARGO_PORTABLE_DATA` (one cached sysroot covers all five Android ABIs; install each Rust target separately), or set `CARGO_PORTABLE_ANDROID_SYSROOT` to an unpacked directory. |

For build-time variables used when compiling `cargo-portable` itself with `embedded-clang`, `embedded-headers`, or `embedded-notices`, see [Packaging and releases](../development/packaging-and-releases.md#build-time-environment-variables).

## Standard toolchain and Cargo variables

| Variable | Effect |
| --- | --- |
| `CLANG` | Path or executable name of `clang`, or `zig` to run as `zig clang`. Highest priority except for the Android `ndk` backend, which uses the NDK's Clang. |
| `LIBCLANG_PATH` | Host libclang file or directory for `bindgen`. An explicit value takes precedence over bundled libclang. |
| `CLANG_PATH` | Clang executable that `bindgen` queries for include paths. Defaults to the matching bundled driver, except for native macOS builds using `clang-sys` without `bindgen`, which keep Xcode driver discovery. |
| `ANDROID_NDK_HOME` | Root of an installed [Android NDK](targets.md#android-jni-libraries) r28 or newer containing `source.properties`. Required only by the `ndk` backend. |
| `SDKROOT` | Path to a full macOS SDK instead of the generated stub SDK, or to the matching iPhoneOS or iPhoneSimulator SDK for standalone iOS `cc` and `c++`. |
| `MACOSX_DEPLOYMENT_TARGET` | Default macOS deployment target when no version suffix is appended to a Darwin `--target`. Overridden by an explicit target suffix. |
| `IPHONEOS_DEPLOYMENT_TARGET` | Default minimum version for standalone iOS `cc` and `c++` and iOS and Mac Catalyst `staticlib` builds (`major.minor[.patch]`). An explicit target suffix overrides it. |
| `TVOS_DEPLOYMENT_TARGET`, `WATCHOS_DEPLOYMENT_TARGET`, `XROS_DEPLOYMENT_TARGET` | Default minimum versions for tvOS, watchOS, and visionOS `staticlib` builds. Overridden by an explicit target suffix. |
| `CARGO_NET_OFFLINE` | Set to `true` or `1` to disable `cargo-portable` network downloads in standalone commands and `cargo portable env` wrappers. |
| `CARGO_TARGET_DIR` | Overrides the default `target/` directory used for wrappers and `--isolated` build outputs (unless `--target-dir` is passed). |
| `PKG_CONFIG_PATH`, `PKG_CONFIG_LIBDIR`, `PKG_CONFIG_SYSROOT_DIR` | Control `pkg-config` search paths. Target-scoped variants such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` keep host and target builds separate. |
| `CC_MASM_ASM_<target>` | Assembler executable (such as `llvm-ml-20`) for `.asm` files compiled by `cc-rs` on `*-pc-windows-msvc` targets. |
| `CMAKE_RC_COMPILER`, `RC` | Resource compiler executable (such as `llvm-rc`) for `.rc` files in CMake builds targeting `*-pc-windows-msvc`. |
