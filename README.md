# cargo-portable

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cargo-portable.svg)](https://crates.io/crates/cargo-portable)
[![docs.rs](https://docs.rs/cargo-portable/badge.svg)](https://docs.rs/cargo-portable/)
[![User Guide](https://img.shields.io/badge/user%20guide-netlify-00C7B7?logo=netlify)](https://cargo-portable.netlify.app/)

Cross-compile portable Rust binaries without Docker, `gcc`, or preinstalled cross-compiler sysroots. Most pure Rust targets need only `rustup`, and `cargo-portable` installs missing published targets automatically.

```sh
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

## Highlights

- Cross-compile to Linux (glibc and musl), [macOS](docs/guides/macos.md) (including `universal2`), Windows (`gnu`, `gnullvm`, and [`msvc`](docs/guides/windows-msvc.md)), FreeBSD, NetBSD, OpenBSD, DragonFly BSD, GNU/Hurd, Haiku, OpenHarmony, illumos, Solaris, WASI, [iOS, and Android](docs/guides/mobile.md).
- Pin minimum OS versions per build, such as `aarch64-unknown-linux-gnu.2.17`, `aarch64-apple-darwin.13.0`, or `x86_64-unknown-freebsd.15`.
- Build [C and C++ dependencies](docs/guides/c-and-cpp.md) through `cc-rs`, CMake, `bindgen`, and Autotools using bundled Clang, system Clang, or Zig.
- [Lock native dependencies](docs/guides/native-dependencies.md) from conda-forge in `Portable.lock` for GNU/Linux, macOS and Windows MSVC builds (experimental).
- Cross-compile [standalone C and C++ projects](docs/guides/standalone-c-and-cpp.md) with `cargo portable cc`, `cargo portable c++`, Make, or CMake.
- [Audit ELF, Mach-O, and PE binaries](docs/guides/auditing.md) on any host for architecture, minimum glibc or macOS versions, runtime dependencies, and RPATH policies.
- Export target-scoped environments with `cargo portable env` for plain Cargo, [`maturin`, and `napi-rs`](docs/guides/integration/maturin-and-napi.md).
- Warm and verify caches with `cargo portable prepare` and `cargo portable cache` for [offline builds](docs/guides/offline-and-cache.md) and CI.
- Export a [CycloneDX 1.6 runtime SBOM](docs/explanation/trust-and-sdks.md#linux-runtime-provenance) for prepared Linux GNU and musl targets with `cargo portable sbom --runtime`. Use `--strict` to reject inventory gaps in CI.

## Installation

Install a prebuilt binary from [GitHub releases](https://github.com/messense/cargo-portable/releases) or build from source:

```sh
# Linux and macOS
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh

# Windows (PowerShell)
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"

# With cargo-binstall
cargo binstall cargo-portable

# From source
cargo install cargo-portable
```

For GitHub Actions, use [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable):

```yaml
- uses: dtolnay/rust-toolchain@stable
- uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
  with:
    targets: aarch64-unknown-linux-gnu.2.17
    prepare: 'true'
    cache: 'true'
- run: cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

See the [installation guide](docs/getting-started/installation.md) for [prerequisites](docs/getting-started/installation.md#prerequisites) and [`cargo portable self update`](docs/getting-started/installation.md#updating-cargo-portable), [supported host platforms](docs/reference/compilers.md#supported-host-platforms) for release architectures, or the [GitHub Actions guide](docs/guides/integration/github-actions.md) for CI workflows.

## Quick start

Run any Cargo build command through `cargo portable` with `--target`:

```sh
# Cross-compile for Linux ARM64 targeting glibc 2.17 and audit the binary
cargo portable build --release --audit --target aarch64-unknown-linux-gnu.2.17

# Check prerequisites and project native dependencies before building
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17 --project

# Build a universal macOS binary
cargo portable build --release --target universal2-apple-darwin

# Build a manylinux2014 Python wheel with maturin
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
maturin build --release --target aarch64-unknown-linux-gnu --compatibility manylinux2014
```

## Documentation

Read the full user guide at [cargo-portable.netlify.app](https://cargo-portable.netlify.app/), or browse the Markdown source in [`docs/`](docs/index.md):

- **Tutorials**: [Your first cross-build](docs/getting-started/first-steps.md)
- **How-to guides**: [Install and update](docs/getting-started/installation.md), [Build and pin targets](docs/guides/building.md), [C and C++ dependencies](docs/guides/c-and-cpp.md), [Standalone C and C++ projects](docs/guides/standalone-c-and-cpp.md), [macOS](docs/guides/macos.md), [Android and iOS](docs/guides/mobile.md), [Windows MSVC](docs/guides/windows-msvc.md), [Emulators](docs/guides/emulators.md), [Auditing binaries](docs/guides/auditing.md), [Faster linkers and PGO](docs/guides/linkers-and-pgo.md), [Cross-language LTO and `build-std`](docs/guides/cross-language-lto.md), [Offline builds and cache](docs/guides/offline-and-cache.md), [GitHub Actions](docs/guides/integration/github-actions.md), [Plain Cargo, maturin, and napi-rs](docs/guides/integration/maturin-and-napi.md)
- **Reference**: [CLI](docs/reference/cli.md), [Supported targets](docs/reference/targets.md), [Environment variables](docs/reference/environment.md), [Compilers, hosts, and C++ runtimes](docs/reference/compilers.md), [macOS stubs](docs/reference/macos-stubs.md), [Audit output and rules](docs/reference/audit.md), [GitHub Action](docs/reference/github-action.md)
- **Explanation**: [How cargo-portable works](docs/explanation/how-it-works.md), [Portability baselines and audit limits](docs/explanation/portability-and-abi.md), [Trust, verification, and SDK policy](docs/explanation/trust-and-sdks.md)
- **Development and testing**: [Packaging and releases](docs/development/packaging-and-releases.md), [Application compatibility](docs/development/app-compatibility.md), [SPARC testing with OpenIndiana](docs/development/openindiana.md), [Architecture](ARCHITECTURE.md)

## Supported targets

| Platform | Support |
| --- | --- |
| Linux (glibc) | Pin glibc from 2.17 to 2.44 across x86, ARM, RISC-V, PowerPC, s390x, LoongArch, and MIPS |
| Linux (musl) | Static and dynamic linking, including `cdylib` |
| [OpenHarmony](docs/reference/targets.md#openharmony) | Rust, C and C++ executables and shared libraries without an SDK. LoongArch is experimental. |
| [macOS](docs/guides/macos.md) | `x86_64`, `aarch64`, and `universal2` with built-in framework stubs or a full SDK |
| Windows | `gnu`, `gnullvm`, and [`msvc`](docs/guides/windows-msvc.md) |
| FreeBSD and NetBSD | FreeBSD 14+ (also 13 for standalone C on `x86_64`) and NetBSD 10.1+ with optional release pinning |
| DragonFly BSD | Rust and C on `x86_64` (6.4.2), with nightly, `rust-src` and Clang |
| OpenBSD | OpenBSD 8.0+ on `x86_64`, `i686`, `aarch64`, `powerpc`, `powerpc64`, and `riscv64gc`, with std built from source on nightly |
| GNU/Hurd | Rust and C on `x86_64` and `i686` with glibc 2.41 (nightly and `rust-src` for Rust, no C++) |
| illumos and Solaris | Rust and C on `x86_64`, `aarch64` illumos with nightly and `rust-src`, and `sparcv9` Solaris with mold (no C++) |
| Haiku | Rust and C on R1/beta6 `x86_64` and modern `i686`, with std built from source on nightly |
| Fortanix SGX | `x86_64-fortanix-unknown-sgx` (Rust `build` only, produces an enclave ELF) |
| [Freestanding WebAssembly](docs/reference/targets.md#freestanding-webassembly) | `wasm32-unknown-unknown` (Rust and standalone C/C++) and `wasm32v1-none` (Rust only) |
| WASI | `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, and `wasm32-wasip1-threads` |
| [Android and iOS](docs/guides/mobile.md) | Android JNI `cdylib` and SDK-free Rust `staticlib` for iOS devices and simulators |
| [Mac Catalyst, tvOS, watchOS and visionOS](docs/reference/targets.md#other-apple-static-libraries) | Rust `staticlib` builds and archive audits only |

See [Supported targets](docs/reference/targets.md) for the exact triples, per-architecture baselines, source-built std targets, and SDK requirements.

## Compared with other tools

| | cargo-portable | [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) | [cargo-xwin](https://github.com/rust-cross/cargo-xwin) | [cross](https://github.com/cross-rs/cross) |
| --- | --- | --- | --- | --- |
| Needs | `rustup` (plus [Clang or Zig](docs/guides/c-and-cpp.md) for C and C++) | `zig` | LLVM (`lld-link`, `clang-cl`) | Docker or Podman |
| Linker | `rust-lld` ([optional `mold` for Linux, macOS and x64 MSVC, `wild` for Linux](docs/guides/linkers-and-pgo.md)) | zig's `lld` | `lld-link` | Each target's `gcc` |
| glibc version | Any from 2.17, per build | Any from 2.17, per build | Not applicable | The image's glibc |
| C and C++ | `clang` and header packs; `libc++`, optional `libstdc++`, or MSVC STL | `zig cc`; `libc++` | `clang-cl` and MSVC SDK; MSVC STL | `gcc`; `libstdc++` |
| Targets | Linux, macOS, Windows (`gnu`, `gnullvm`, `msvc`), BSD, Haiku, illumos, Solaris, WASI, iOS, Android | Linux, macOS, Windows (`gnu`) | Windows (`msvc`) | Most Rust targets, with `cross test` under QEMU |

## How it works

`cargo-portable` uses `rustc` (`--emit=obj` with `global_asm!`) as a cross-assembler and `rust-lld` as the linker. It generates target stub libraries and minimal startup objects on demand and caches them per target. See [ARCHITECTURE.md](ARCHITECTURE.md) for the full design.

## License

MIT. Vendored ABI data files keep their upstream licenses (see [crates/cross-sysroot/data/LICENSES](crates/cross-sysroot/data/LICENSES)), and `crates/cross-sysroot/src/rt` keeps LLVM's `Apache-2.0 WITH LLVM-exception` license. Run `cargo portable --licenses` to view bundled third-party notices.
