---
icon: lucide/house
---

# cargo-portable documentation

`cargo-portable` cross-compiles portable Rust binaries without Docker, `gcc`, or preinstalled cross-compiler sysroots. Most pure Rust targets need only `rustup`, and `cargo-portable` installs missing published targets automatically. See [Prerequisites](getting-started/installation.md#prerequisites) for C and C++ or SDK-backed targets.

## Tutorials

Start here if you are new to `cargo-portable`:

- [Your first cross-build](getting-started/first-steps.md): create a small Rust binary, check host readiness with `doctor`, cross-compile for Linux ARM64 pinned to glibc 2.17, and verify the output with `audit`.

## How-to guides

Use these guides to solve common cross-compilation tasks:

- [Install and update cargo-portable](getting-started/installation.md): install with standalone installers, `cargo-binstall`, Cargo from source, or GitHub Actions, and update in place with `self update`.
- [Build and pin targets](guides/building.md): run Cargo subcommands, pin glibc/BSD/macOS versions, isolate builds with `--isolated`, audit during builds, embed dependencies with `cargo-auditable`, and resolve strict linker warnings.
- [Build C and C++ dependencies](guides/c-and-cpp.md): override Clang, switch to GCC `libstdc++`, link prebuilt libraries with `--native-prefix`, configure CMake/`bindgen`/Autotools, and troubleshoot native errors.
- [Cross-compile standalone C and C++ projects](guides/standalone-c-and-cpp.md): use `cargo portable cc` and `cargo portable c++` directly, configure Autoconf, Make, CMake, and Meson without a Cargo project, and build standalone WebAssembly, iOS, and Hexagon targets.
- [Cross-compile for macOS](guides/macos.md): pin deployment targets, build `universal2` binaries, fetch or configure a full Apple SDK, and use the Linux `libtool` fallback.
- [Build Android and iOS libraries](guides/mobile.md): call Rust from Java through JNI or link a Rust static library into a Swift app.
- [Cross-compile for Windows MSVC](guides/windows-msvc.md): fetch Microsoft's Visual C++ runtime and Windows SDK, reuse an `xwin` SDK, build for ARM64EC, and configure manifests, resources, assembly, and static CRT.
- [Run and test under emulators](guides/emulators.md): execute cross-compiled binaries and test suites with QEMU, Wine, or Wasmtime.
- [Audit binaries for portability](guides/auditing.md): audit ELF, recursive sysroots, Android, BSD, Mach-O, Apple static archives, and PE images, and catch release regressions in CI.
- [Use faster linkers and PGO](guides/linkers-and-pgo.md): link with `mold` or `wild`, configure targets requiring external linkers, and build with profile-guided optimization.
- [Use cross-language LTO and rebuild `std`](guides/cross-language-lto.md): optimize across Rust, C and C++ calls, rebuild the standard library with nightly Cargo, and check macOS debug symbols.
- [Prepare offline builds and manage the cache](guides/offline-and-cache.md): warm caches with `prepare`, build with `--offline`/`--frozen`, use mirrors, and inspect, verify, or clean the cache.

## Integrations

Use these guides to integrate `cargo-portable` with CI systems, external build tools, and native package managers:

- [Cross-compile in GitHub Actions](integrations/github-actions.md): set up pinned, audited, and matrix workflows with [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable).
- [Integrate plain Cargo, maturin, and napi-rs](integrations/maturin-and-napi.md): export target-scoped environments with `cargo portable env`, consume JSON output from scripts, build `manylinux`/`musllinux` wheels, and build Node.js addons.
- [Manage native dependencies with Pixi](integrations/pixi.md): lock target libraries for x86-64 and ARM64 Linux and macOS while keeping build tools on the host.

## Reference

Look up command options, target tables, and output schemas in these reference pages:

- [CLI reference](reference/cli.md): subcommands, options, exit behavior, and JSON output schemas.
- [Supported targets](reference/targets.md): standard and nightly target triples, version baselines, suffix syntax, and platform constraints.
- [Environment variables](reference/environment.md): runtime variables, offline asset overrides, and pinned archive URLs.
- [Compilers, hosts, and C++ runtimes](reference/compilers.md): supported release hosts, bundled Clang availability, compiler discovery precedence, `libc++`/`libstdc++`/MSVC STL matrices, linker support, and Windows tools.
- [macOS stubs and API compatibility](reference/macos-stubs.md): deployment minimums, built-in framework and `/usr/lib` stubs, floor checks, Linux `xcrun`/`libtool` behavior, and crate compatibility matrix.
- [Audit output and rules](reference/audit.md): per-format validation rules, JSON schemas, and regression diff rules.
- [CABI v2 file format](reference/cabi.md): binary layout, canonical ordering, and validation rules for ELF stub snapshots.
- [GitHub Action (`setup-cargo-portable`)](reference/github-action.md): action inputs, outputs, cache key composition, and runner requirements.

## Explanation

Read these pages to understand how `cargo-portable` works and what it guarantees:

- [How cargo-portable works](explanation/how-it-works.md): generated link-stub sysroots versus runtime filesystems, host isolation, wrapper baking, and compiler/C++ runtime strategy.
- [Portability baselines and audit limits](explanation/portability-and-abi.md): how OS version pinning works, what pins do not restrict, weak imports, and static versus runtime verification.
- [Trust, verification, and SDK policy](explanation/trust-and-sdks.md): SHA-256 and build attestation checks, what `cache verify` detects, and why Apple and Microsoft SDKs are fetched on demand.

## Development and testing

Follow these runbooks and test guides when maintaining or contributing to `cargo-portable`:

- [Packaging and releases](development/packaging-and-releases.md): building with embedded Clang or header packs, updating release compilers, and regenerating Android sysroot assets.
- [Application compatibility](development/app-compatibility.md): weekly real-world crate compatibility suite and local reproduction steps.
- [SPARC testing with OpenIndiana](development/openindiana.md): full-system QEMU test procedure for `sparcv9-sun-solaris` fixtures.
- [Architecture](https://github.com/messense/cargo-portable/blob/main/ARCHITECTURE.md): internal design of `cargo-portable` and `cross-sysroot`.
