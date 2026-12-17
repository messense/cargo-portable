# cargo-portable documentation

`cargo-portable` cross-compiles Rust projects to Linux (any glibc version from 2.17 or musl), macOS, Windows, FreeBSD, NetBSD, WASI, iOS, and Android without Docker, `gcc`, or preinstalled cross-compiler sysroots. Pure Rust builds for Linux, macOS (using built-in framework stubs), Windows GNU and gnullvm, FreeBSD, NetBSD, WASI, and iOS static libraries need only `rustup` targets. GitHub releases include Clang for [C and C++ dependencies](guides/c-and-cpp.md) except on musl hosts, where you can use system Clang or Zig. [Windows MSVC](guides/windows-msvc.md) uses Microsoft's Visual C++ runtime and Windows SDK, and [Android](reference/targets.md#android-jni-libraries) uses a local Android NDK r28 or newer.

## Getting started

- [Installation](getting-started/installation.md): install prebuilt binaries, build from source, or add `setup-cargo-portable` to GitHub Actions.
- [First steps](getting-started/first-steps.md): add a Rust target, run your first cross-build, discover supported targets, and verify prerequisites with `doctor`.

## Guides

- [Building and running](guides/building.md): Cargo subcommands, toolchains, glibc and BSD version pins, isolated target directories, faster linking with `mold` or `wild`, and running binaries under emulators.
- [C and C++ dependencies](guides/c-and-cpp.md): `clang` and `zig` discovery, `libc++` selection, `--native-prefix`, `pkg-config`, `bindgen`, CMake, Autotools, standalone `cc`/`c++`, and troubleshooting missing target libraries.
- [macOS](guides/macos.md): deployment target suffixes, `universal2-apple-darwin`, built-in framework stubs, `SDKROOT`, `fetch-macos-sdk`, and Linux `llvm-libtool-darwin` support.
- [Windows MSVC](guides/windows-msvc.md): fetching Microsoft's Visual C++ runtime and Windows SDK, `clang-cl` and `lld-link`, CMake resource and assembly files, and static CRT linking.
- [Auditing binaries](guides/auditing.md): checking ELF, recursive sysroot dependencies, Mach-O slices, and Windows PE images locally and in CI.
- [Offline builds and cache](guides/offline-and-cache.md): warming caches with `prepare`, building with `--offline`, hosting local header packs, and managing the cache.

## Integrations

- [GitHub Actions](guides/integration/github-actions.md): cross-compile, audit, and cache builds with [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable).
- [Plain Cargo, maturin, and napi-rs](guides/integration/maturin-and-napi.md): export target-scoped environments with `cargo portable env`, build `manylinux` and `musllinux` Python wheels, and build Node.js addons.

## Reference

- [CLI reference](reference/cli.md): subcommands, options, and exit behavior.
- [Supported targets](reference/targets.md): target triples, version baselines, and notes.
- [Environment variables](reference/environment.md): configuration variables for compilers, SDKs, caches, and mirrors.
- [Application compatibility](reference/app-compatibility.md): weekly real-world crate compatibility suite and local reproduction steps.
- [Architecture](https://github.com/messense/cargo-portable/blob/main/ARCHITECTURE.md): internal design of `cargo-portable` and `cross-sysroot`.
