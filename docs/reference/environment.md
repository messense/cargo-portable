# Environment variables

`cargo-portable` reads these environment variables to configure compilers, SDKs, caches, mirrors, offline mode, and diagnostics.

## Common `cargo-portable` variables

| Variable | Effect |
| --- | --- |
| `CARGO_PORTABLE_CACHE_DIR` | Override the managed cache directory (defaults to the platform cache directory). |
| `CARGO_PORTABLE_MSVC_SDK` | Path to a Visual C++ runtime and Windows SDK in `xwin splat` layout for `*-pc-windows-msvc`, used instead of `fetch-msvc-sdk`. |
| `CARGO_PORTABLE_GXX` | Select [GCC `libstdc++`](../guides/c-and-cpp.md#using-gccs-libstdc-on-gnulinux) on GNU/Linux by pointing at the target `g++` executable. |
| `CARGO_PORTABLE_BINDGEN` | Override automatic `bindgen` header setup in build commands: `1` always exports `BINDGEN_EXTRA_CLANG_ARGS_<target>` (including host targets), `0` never exports it. |
| `CARGO_PORTABLE_ANDROID_BACKEND` | `ndk` (default) or [`portable`](targets.md#experimental-android-builds-without-an-ndk) for NDK-free Android builds. [RISC-V Android](targets.md#risc-v-android) always uses `portable` and rejects `ndk`. |
| `CARGO_PORTABLE_VERBOSE` | When non-empty, print every `rust-lld` command line to stderr. |

## Offline and custom asset overrides

Use these variables for air-gapped caches, internal mirrors, or custom sysroots. See [Offline builds and cache](../guides/offline-and-cache.md).

| Variable | Effect |
| --- | --- |
| `CARGO_PORTABLE_DATA` | Directory containing header pack `.tar.xz` parts, unpacked header parts, or the pinned Android sysroot archive, used instead of downloading. |
| `CARGO_PORTABLE_DATA_URL` | One or more comma-separated base URLs tried in order when downloading header packs or the Android sysroot. A SHA-256 mismatch falls back to the next mirror. |
| `CARGO_PORTABLE_DATA_UNVERIFIED` | Set to `1` to disable SHA-256 verification for custom header packs via `CARGO_PORTABLE_DATA_URL`. Android archives always require the pinned hash. |
| `CARGO_PORTABLE_ANDROID_SYSROOT` | Trusted unpacked portable Android sysroot. Overrides the managed cache, archive, and mirrors. |
| `CARGO_PORTABLE_MUSL_SOURCE` | Path to the pinned `musl-1.2.5.tar.gz` for musl targets without prebuilt `std` (SHA-256 verified before caching). |
| `CARGO_PORTABLE_RUST_MINGW` | Path to a local `rust-mingw-*.tar.xz` archive, or the [pinned LLVM-MinGW UCRT archive](../guides/offline-and-cache.md#target-specific-offline-assets) for `i686-pc-windows-gnullvm`. |
| `CARGO_PORTABLE_I686_RUST_STD` | Path to `rust-std-1.99.0-i686-pc-windows-gnu.tar.xz` for 32-bit Windows GNU startup objects (SHA-256 verified). |

For build-time variables used when compiling `cargo-portable` itself with `embedded-clang` or `embedded-headers`, see [Packaging and releases](../development/packaging-and-releases.md#build-time-environment-variables).

## Standard toolchain and Cargo variables

| Variable | Effect |
| --- | --- |
| `CLANG` | Path to a `clang` binary, or a `zig` binary to run as `zig clang`. Highest priority except for the Android `ndk` backend, which uses the NDK's Clang. |
| `ANDROID_NDK_HOME` | Root of an installed [Android NDK](targets.md#android-jni-libraries) r28 or newer containing `source.properties`. Required only by the `ndk` backend. |
| `SDKROOT` | Path to a full macOS SDK to use for Darwin targets instead of the generated stub SDK. |
| `MACOSX_DEPLOYMENT_TARGET` | Default macOS deployment target when no version suffix is appended to a Darwin `--target`. An explicit target suffix overrides this variable. |
| `IPHONEOS_DEPLOYMENT_TARGET` | Default minimum version for iOS and Mac Catalyst `staticlib` builds (`major.minor[.patch]`). Overridden by an explicit target suffix. |
| `TVOS_DEPLOYMENT_TARGET`, `WATCHOS_DEPLOYMENT_TARGET`, `XROS_DEPLOYMENT_TARGET` | Default minimum versions for tvOS, watchOS, and visionOS `staticlib` builds. Overridden by an explicit target suffix. |
| `CARGO_NET_OFFLINE` | Set to `true` or `1` to disable `cargo-portable` network downloads in standalone commands and `cargo portable env` wrappers. |
| `CARGO_TARGET_DIR` | Overrides the default `target/` directory used for wrappers and `--isolated` build outputs (unless `--target-dir` is passed). |
| `PKG_CONFIG_PATH`, `PKG_CONFIG_LIBDIR`, `PKG_CONFIG_SYSROOT_DIR` | Control `pkg-config` search paths. Target-scoped variants such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` keep host and target builds separate. |
| `CC_MASM_ASM_<target>` | Assembler executable (such as `llvm-ml-20`) for `.asm` files compiled by `cc-rs` on `*-pc-windows-msvc` targets. |
| `CMAKE_RC_COMPILER`, `RC` | Resource compiler executable (such as `llvm-rc`) for `.rc` files in CMake builds targeting `*-pc-windows-msvc`. |
