# cargo-portable documentation

`cargo-portable` cross-compiles portable Rust binaries without Docker, `gcc`, or preinstalled cross-compiler sysroots. Most pure Rust targets need only `rustup`, and `cargo-portable` installs missing published targets automatically. See [Prerequisites](getting-started/installation.md#prerequisites) for C and C++ or SDK-backed targets.

## Getting started

- [Installation](getting-started/installation.md): install prebuilt binaries, build from source, or add `setup-cargo-portable` to GitHub Actions.
- [First steps](getting-started/first-steps.md): check prerequisites with `doctor`, discover supported targets, run a cross-build, and audit the binary.

## Guides

- [Building and running](guides/building.md): Cargo subcommands, toolchains, glibc and BSD version pins, isolated target directories, faster linking with `mold` or `wild`, PGO, and running binaries under emulators.
- [C and C++ dependencies](guides/c-and-cpp.md): bundled Clang and compiler discovery, `libc++` and `libstdc++`, `--native-prefix`, `pkg-config`, `bindgen`, CMake, Autotools, standalone `cc`/`c++`, and troubleshooting.
- [macOS](guides/macos.md): deployment target suffixes, `universal2-apple-darwin`, built-in framework stubs, `SDKROOT`, `fetch-macos-sdk`, Linux `libtool` support, and crate compatibility notes.
- [Android and iOS](guides/mobile.md): call Rust from Java through JNI or link a Rust static library into a Swift app.
- [Windows MSVC](guides/windows-msvc.md): fetching Microsoft's Visual C++ runtime and Windows SDK, `clang-cl` and `lld-link`, manifests, resource and assembly files, and static CRT linking.
- [Auditing binaries](guides/auditing.md): checking ELF, recursive sysroot dependencies, Mach-O slices, Apple static archives, Windows PE images, and release diffs locally and in CI.
- [Offline builds and cache](guides/offline-and-cache.md): warming caches with `prepare`, building with `--offline`, hosting local header packs, and managing the cache.

## Integrations

- [GitHub Actions](guides/integration/github-actions.md): cross-compile, audit, and cache builds with [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable).
- [Plain Cargo, maturin, and napi-rs](guides/integration/maturin-and-napi.md): export target-scoped environments with `cargo portable env`, build `manylinux` and `musllinux` Python wheels, and build Node.js addons.

## Reference

- [CLI reference](reference/cli.md): subcommands, options, and JSON output formats.
- [Supported targets](reference/targets.md): standard and nightly target triples, version baselines, and platform notes.
- [Environment variables](reference/environment.md): configuration variables for compilers, SDKs, caches, and offline overrides.
- [Audit output and rules](reference/audit.md): per-format audit rules, JSON schemas, and regression diff details.

## Development and testing

Internal packaging runbooks and repository test suites for maintainers and contributors:

- [Packaging and releases](development/packaging-and-releases.md): building with embedded Clang or header packs, updating release compilers, and regenerating Android sysroot assets.
- [Application compatibility](development/app-compatibility.md): weekly real-world crate compatibility suite and local reproduction steps.
- [SPARC testing with OpenIndiana](development/openindiana.md): full-system QEMU test procedure for `sparcv9-sun-solaris` fixtures.
- [Architecture](https://github.com/messense/cargo-portable/blob/main/ARCHITECTURE.md): internal design of `cargo-portable` and `cross-sysroot`.
