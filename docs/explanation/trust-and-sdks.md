---
icon: lucide/shield-check
---

# Trust, verification, and SDK policy

`cargo-portable` downloads toolchains, header packs, and optional platform SDKs into a local cache. Every external artifact follows explicit integrity and licensing rules.

## Release and asset verification

`cargo-portable` verifies every downloaded archive before unpacking or executing it:

- **Application releases:** Official GitHub release archives ship with `.sha256` checksum files and GitHub build attestations signed by the release workflow. `cargo portable self update` and [`messense/setup-cargo-portable`](../reference/github-action.md) verify both the SHA-256 digest and the build attestation before replacing or installing a binary.
- **Header packs and source archives:** Pinned header packs, `musl` source tarballs, `rust-mingw` / LLVM-MinGW archives, and portable Android sysroot archives are checked against SHA-256 hashes compiled into `cargo-portable`. When `CARGO_PORTABLE_DATA_URL` lists multiple mirrors, a checksum mismatch causes `cargo-portable` to reject the file and try the next mirror.
- **Microsoft MSVC SDKs:** Microsoft sometimes serves a catalog whose SHA-256 differs from the channel metadata. In that case, `cargo-portable` requires valid Microsoft signatures on both documents and checks that they describe the same Visual Studio release. It always checks each SDK package against the SHA-256 digest in the verified catalog.

The only opt-out is `CARGO_PORTABLE_DATA_UNVERIFIED=1`, which disables SHA-256 checks for custom header packs served through `CARGO_PORTABLE_DATA_URL`. Portable Android archives always require their pinned hash.

## What `cache verify` checks

`cargo portable cache verify` recomputes SHA-256 fingerprints for managed cache entries and compares them against metadata stored locally inside the cache directory. It does not contact the network.

Because both the cached files and the metadata live in the same directory, `cache verify` detects accidental local corruption or truncated writes, not deliberate tampering by an attacker with write access to the cache. Only restore CI caches from trusted workflows and branches.

When `cargo-portable` selects bundled Clang, it also checks that the driver, `stddef.h`, `stdarg.h`, and any required shared LLVM link are intact, re-extracting incomplete managed entries under a file lock.

## Why Apple and Microsoft SDKs are not bundled

`cargo-portable` ships only open-licensed ABI data, LLVM runtime ports, and permissively redistributable header packs:

- **Windows MSVC:** Microsoft's Visual C++ runtime and Windows SDK are governed by the Visual Studio Build Tools license, which prohibits redistribution. `cargo portable fetch-msvc-sdk` downloads them directly from Microsoft's servers after you accept the license, or you can point `CARGO_PORTABLE_MSVC_SDK` at an existing SDK directory.
- **macOS full SDKs:** Built-in macOS link stubs come from the open-licensed osxcross Open SDK and let many pure-Rust and framework-using crates link without Xcode. When a crate requires Apple headers or frameworks outside the built-in stubs, `cargo portable fetch-macos-sdk` downloads Apple's Command Line Tools SDK directly from Apple's public Software Update catalog, or you can point `SDKROOT` at a local Xcode installation.
- **Android NDK:** The default Android backend uses your installed Android NDK in place without copying or redistributing it. The optional `portable` Android backend uses a separate sysroot built from open-source Bionic headers and LLVM `libunwind`.

Run `cargo portable --licenses` to print the third-party license notices bundled in your `cargo-portable` binary.
