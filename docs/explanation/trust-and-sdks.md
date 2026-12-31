---
icon: lucide/shield-check
---

# Trust, verification, and SDK policy

`cargo-portable` downloads toolchains, header packs, and optional platform SDKs into a local cache. Every external artifact follows explicit integrity and licensing rules.

## Release and asset verification

`cargo-portable` verifies every downloaded archive before unpacking or executing it:

- **Application releases:** Official GitHub release archives ship with `.sha256` checksum files and GitHub build attestations signed by the release workflow. By default, `cargo portable self update` and [`messense/setup-cargo-portable`](../reference/github-action.md) verify both the SHA-256 digest and the build attestation before replacing or installing a binary. Passing [`--skip-attestation`](../getting-started/installation.md#update-cargo-portable) to `self update` keeps the checksum check but removes proof of build provenance for that update.
- **Header packs and source archives:** `cargo-portable` checks pinned header packs, `musl` source tarballs, `rust-mingw` / LLVM-MinGW archives, and portable Android sysroot archives against SHA-256 hashes compiled into the binary. When `CARGO_PORTABLE_DATA_URL` lists multiple mirrors, a checksum mismatch causes `cargo-portable` to reject the file and try the next mirror.
- **Microsoft MSVC SDKs:** Microsoft sometimes serves a catalog whose SHA-256 differs from the channel metadata. In that case, `cargo-portable` requires valid Microsoft signatures on both documents and checks that they describe the same Visual Studio release. It always checks each SDK package against the SHA-256 digest in the verified catalog.

`CARGO_PORTABLE_DATA_UNVERIFIED=1` disables pin checks for custom header packs from `CARGO_PORTABLE_DATA_URL`. Portable Android archives always require their pinned hash.

Local header packs in `CARGO_PORTABLE_DATA` override embedded packs and mirrors. The [local loader](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/src/data.rs#L237-L266) accepts a different tarball digest under a separate cache key. It trusts unpacked parts directly. Neither path requires the opt-out. The [offline Linux example](../guides/offline-and-cache.md#verify-a-linux-release-and-header-pack-offline) checks both archives against independent pins before use.

## What `cache verify` checks

`cargo portable cache verify` recomputes SHA-256 fingerprints for managed cache entries and compares them against metadata stored locally inside the cache directory. It does not contact the network.

Because both the cached files and the metadata live in the same directory, `cache verify` detects accidental local corruption or truncated writes, not deliberate tampering by an attacker with write access to the cache. Only restore CI caches from trusted workflows and branches.

When `cargo-portable` selects bundled Clang, it also checks that the driver, `stddef.h`, `stdarg.h`, and any required shared LLVM link are intact. If a managed entry is incomplete, it re-extracts the bundle under a file lock.

## Why Apple and Microsoft SDKs are not bundled

`cargo-portable` ships ABI data, LLVM runtime ports and header packs under their respective upstream terms. Full SDKs have separate distribution rules.

- **Windows MSVC:** The Visual Studio Build Tools license governs Microsoft's Visual C++ runtime and Windows SDK and prohibits redistribution. `cargo portable fetch-msvc-sdk` downloads them directly from Microsoft's servers after you accept the license, or you can point `CARGO_PORTABLE_MSVC_SDK` at an existing SDK directory.
- **macOS full SDKs:** Built-in macOS link stubs come from the open-licensed osxcross Open SDK and let many pure-Rust and framework-using crates link without Xcode. When a crate requires Apple headers or frameworks outside the built-in stubs, `cargo portable fetch-macos-sdk` downloads Apple's Command Line Tools SDK directly from Apple's public Software Update catalog, or you can point `SDKROOT` at a local Xcode installation.
- **Android NDK:** The default Android backend uses your installed Android NDK in place without copying or redistributing it. The optional `portable` Android backend uses a separate sysroot built from open-source Bionic headers and LLVM `libunwind`.

## Linux runtime provenance

[`cargo portable sbom --runtime`](../reference/cli.md#cargo-portable-sbom-runtime) produces a CycloneDX 1.6 inventory of the native runtime files available to a Linux GNU or musl build. The report describes **pre-build candidates** prepared for a specific Rust toolchain, target, cache, and `CLANG` configuration. It records file hashes, archive members, source provenance, and any inventory gaps, including missing optional `compiler-rt` archives.

Runtime candidate inventories do not identify which sections a final executable actually links. Build-time attribution requires `cargo portable build --sbom` and [`sbom --artifact`](../reference/cli.md#cargo-portable-sbom-artifact), which capture and verify linker evidence for an output binary.

This report is separate from a [cargo-auditable inventory](../guides/building.md#embed-rust-dependencies-with-cargo-auditable) of Rust dependencies and from `cargo portable --licenses`, which prints notices for the build tool itself. None of these tools generates per-artifact redistribution notices. For preparation and export commands, see [Prepare offline builds and manage the cache](../guides/offline-and-cache.md) and the [`sbom --runtime` CLI reference](../reference/cli.md#cargo-portable-sbom-runtime).

### GNU targets

The [ABI tables](https://github.com/messense/cargo-portable/blob/main/crates/cross-sysroot/data/LICENSES) supply symbol facts for link-time stubs. The report marks these stubs as `excluded`. The target system supplies the dynamic glibc implementation. A `.2.28` target selects an ABI floor, not a glibc source revision.

Even dynamically linked executables can contain startup code. The current generator uses cargo-portable's independent [Linux entry code](https://github.com/messense/cargo-portable/blob/main/crates/cross-sysroot/src/glibc/linux_entry.rs), [nonshared wrappers](https://github.com/messense/cargo-portable/blob/main/crates/cross-sysroot/src/glibc/nonshared.rs) and [rust-lld CRT objects](https://github.com/messense/cargo-portable/blob/main/crates/cross-sysroot/src/glibc/lld-crt.md). The inventory identifies these implementations as MIT and records individual sources for mixed archives such as `libc_nonshared.a`. Check the sources at the tool revision you actually used, especially for older releases.

Vega also uses a static unwinder. Online preparation matches the libunwind source snapshot used at build time to the selected toolchain's `rust-src` archive.

### Static musl targets

For prebuilt targets, rustup's `rust-std` supplies `libc.a`, startup objects and `libunwind.a` under `$(rustc --print sysroot)/lib/rustlib/<target>/lib/self-contained/`. Online preparation checks these files against the [Rust distribution archive](../reference/cli.md#rust-distribution-provenance). The report uses the version embedded in `libc.a` and links to the recipe at the Rust commit. The version alone does not identify downstream patches.

For example, the [Rust 1.101.0 musl toolchain recipe](https://github.com/rust-lang/rust/blob/1.101.0/src/ci/docker/scripts/musl-toolchain.sh) uses [musl 1.2.5](https://sources.buildroot.net/musl/musl-1.2.5.tar.gz) with patches. The musl source archive includes `COPYRIGHT` with the MIT terms and additional notices. Targets without prebuilt `std` use a [separate musl source path](../reference/environment.md#pinned-offline-assets).

Rust's [CRT build](https://github.com/rust-lang/rust/blob/1.101.0/src/bootstrap/src/core/build_steps/llvm.rs#L2031-L2032) uses LLVM compiler-rt. The matching [LLVM source tree](https://github.com/rust-lang/llvm-project/tree/92e03afdfa564c44fe05fac9cc43180df9a9859d) contains `compiler-rt/lib/builtins/` and `libunwind/`. Both use Apache-2.0 with the LLVM exception. Rust's own library notices are in `share/doc/rust/COPYRIGHT-library.html` under the sysroot.

### Runtime helpers and headers

The [runtime sources](https://github.com/messense/cargo-portable/tree/main/crates/cross-sysroot/src/rt) include LLVM compiler-rt ports and target-specific builtins. Their README identifies upstream versions and local changes. The [LLVM exception](https://github.com/messense/cargo-portable/blob/main/crates/cross-sysroot/src/rt/LICENSE.TXT#L210-L222) to Apache-2.0 waives sections 4(a), 4(b) and 4(d) for qualifying portions embedded in object form through compilation. It does not grant a blanket waiver for separate archives or source distributions.

The [Linux header pack](https://github.com/messense/cargo-portable/releases/tag/data-20261224) contains `parts/linux` and `licenses/` with glibc, musl, Zig, LGPL, GPL and Linux syscall notices. The [Linux syscall note](https://github.com/messense/cargo-portable/blob/v0.11.2/scripts/licenses/linux-syscall-note.txt) addresses normal system calls. Individual headers can have different terms. Pack notices describe the headers, not the provenance of rustup's libc or every inline function compiled into your binary.

These references help identify material for review. They do not establish that a notice file or a source link satisfies redistribution obligations. Your release may also need matching source, modifications, build inputs or relinking material, including for native dependencies outside the sysroot.
