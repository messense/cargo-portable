# Environment variables

`cargo-portable` reads these environment variables to configure compilers, SDKs, caches, mirrors, offline mode, and diagnostics.

## `cargo-portable` variables

| Variable | Effect |
| --- | --- |
| `CARGO_PORTABLE_ANDROID_BACKEND` | `ndk` (default) or [`portable`](targets.md#experimental-android-builds-without-an-ndk) for NDK-free JNI builds. [RISC-V Android](targets.md#risc-v-android) always uses `portable` and rejects `ndk`. |
| `CARGO_PORTABLE_ANDROID_SYSROOT` | Trusted unpacked portable Android sysroot. Overrides the managed cache, archive and mirrors. |
| `CARGO_PORTABLE_BINDGEN` | Override automatic header selection for `bindgen` in build commands: `1` always exports `BINDGEN_EXTRA_CLANG_ARGS_<target>` (including host targets), `0` never exports it. |
| `CARGO_PORTABLE_CACHE_DIR` | Override the cache directory (defaults to the platform cache directory). |
| `CARGO_PORTABLE_DATA` | Directory containing header pack `.tar.xz` parts, unpacked header parts or the pinned Android sysroot archive, used instead of downloading. |
| `CARGO_PORTABLE_DATA_URL` | One or more comma-separated base URLs tried in order when downloading header packs or the Android sysroot. A SHA-256 mismatch falls back to the next mirror. |
| `CARGO_PORTABLE_DATA_UNVERIFIED` | Set to `1` to disable SHA-256 verification for custom header packs through `CARGO_PORTABLE_DATA_URL`. Android archives always require the pinned hash. |
| `CARGO_PORTABLE_GXX` | Select [libstdc++](../guides/c-and-cpp.md#using-gccs-libstdc-on-gnulinux) on GNU/Linux. Set to the target G++ executable that provides the headers and static archive. |
| `CARGO_PORTABLE_I686_RUST_STD` | Path to `rust-std-1.99.0-i686-pc-windows-gnu.tar.xz` for the 32-bit Windows GNU startup objects. The pinned SHA-256 applies to both local and downloaded archives. |
| `CARGO_PORTABLE_MSVC_SDK` | Path to a Visual C++ runtime and Windows SDK in `xwin splat` layout for `*-pc-windows-msvc`, used instead of the SDK downloaded by `fetch-msvc-sdk`. |
| `CARGO_PORTABLE_MUSL_SOURCE` | Path to the pinned `musl-1.2.5.tar.gz` for musl targets without prebuilt Rust std. Cargo-portable verifies the SHA-256 before caching it. |
| `CARGO_PORTABLE_RUST_MINGW` | Path to a local `rust-mingw-*.tar.xz` tarball or, for `i686-pc-windows-gnullvm`, the [pinned LLVM-MinGW UCRT archive](../guides/offline-and-cache.md). |
| `CARGO_PORTABLE_VERBOSE` | When non-empty, print every `rust-lld` command line to stderr. |

## Standard toolchain and Cargo variables

| Variable | Effect |
| --- | --- |
| `ANDROID_NDK_HOME` | Root of an installed [Android NDK](targets.md#android-jni-libraries) r28 or newer, containing `source.properties`. Required only by the `ndk` backend. |
| `CLANG` | Path to a `clang` binary, or a `zig` binary to run as `zig clang`. Highest priority except for the Android `ndk` backend, which uses the NDK's Clang. |
| `SDKROOT` | Path to a full macOS SDK to use for Darwin targets instead of the generated stub SDK. |
| `MACOSX_DEPLOYMENT_TARGET` | Default macOS deployment target when no version suffix is appended to a Darwin `--target`. An explicit target suffix overrides this variable. |
| `IPHONEOS_DEPLOYMENT_TARGET` | Minimum iOS version for device and simulator `staticlib` builds, in `major.minor[.patch]` form. An explicit target suffix overrides this variable. |
| `CARGO_NET_OFFLINE` | Set to `true` or `1` to disable `cargo-portable` network downloads in standalone commands and `cargo portable env` wrappers. |
| `CARGO_TARGET_DIR` | Overrides the default `target/` directory used for wrappers and `--isolated` build outputs (unless `--target-dir` is passed). |
| `PKG_CONFIG_PATH`, `PKG_CONFIG_LIBDIR`, `PKG_CONFIG_SYSROOT_DIR` | Control `pkg-config` search paths. Target-scoped variants such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu` avoid sharing paths between host and target builds. |
| `CC_MASM_ASM_<target>` | Assembler executable (such as `llvm-ml-20`) for `.asm` files compiled by `cc-rs` on `*-pc-windows-msvc` targets. |
| `CMAKE_RC_COMPILER`, `RC` | Resource compiler executable (such as `llvm-rc`) for `.rc` files in CMake builds targeting `*-pc-windows-msvc`. |
