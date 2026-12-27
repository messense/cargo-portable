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

`CARGO_PORTABLE_DATA_UNVERIFIED=1` disables pin checks for custom header packs from `CARGO_PORTABLE_DATA_URL`. Portable Android archives always require their pinned hash.

Local header packs in `CARGO_PORTABLE_DATA` override embedded packs and mirrors. The [local loader](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/src/data.rs#L237-L266) accepts a different tarball digest under a separate cache key. It trusts unpacked parts directly. Neither path requires the opt-out. The [offline Linux example](../guides/offline-and-cache.md#verify-a-linux-release-and-header-pack-offline) checks both archives against independent pins before use.

## What `cache verify` checks

`cargo portable cache verify` recomputes SHA-256 fingerprints for managed cache entries and compares them against metadata stored locally inside the cache directory. It does not contact the network.

Because both the cached files and the metadata live in the same directory, `cache verify` detects accidental local corruption or truncated writes, not deliberate tampering by an attacker with write access to the cache. Only restore CI caches from trusted workflows and branches.

When `cargo-portable` selects bundled Clang, it also checks that the driver, `stddef.h`, `stdarg.h`, and any required shared LLVM link are intact, re-extracting incomplete managed entries under a file lock.

## Why Apple and Microsoft SDKs are not bundled

`cargo-portable` ships ABI data, LLVM runtime ports and header packs under their respective upstream terms. Full SDKs have separate distribution rules.

- **Windows MSVC:** Microsoft's Visual C++ runtime and Windows SDK are governed by the Visual Studio Build Tools license, which prohibits redistribution. `cargo portable fetch-msvc-sdk` downloads them directly from Microsoft's servers after you accept the license, or you can point `CARGO_PORTABLE_MSVC_SDK` at an existing SDK directory.
- **macOS full SDKs:** Built-in macOS link stubs come from the open-licensed osxcross Open SDK and let many pure-Rust and framework-using crates link without Xcode. When a crate requires Apple headers or frameworks outside the built-in stubs, `cargo portable fetch-macos-sdk` downloads Apple's Command Line Tools SDK directly from Apple's public Software Update catalog, or you can point `SDKROOT` at a local Xcode installation.
- **Android NDK:** The default Android backend uses your installed Android NDK in place without copying or redistributing it. The optional `portable` Android backend uses a separate sysroot built from open-source Bionic headers and LLVM `libunwind`.

## Linux runtime provenance

`cargo portable --licenses` describes the **build tool**. It prints vendored ABI and runtime notices plus the tool's Rust dependency notices in official releases. It never reads your executable. A [cargo-auditable inventory](../guides/building.md#embed-rust-dependencies-with-cargo-auditable) describes Rust dependencies. Neither identifies the native objects in your release.

The following sources cover typical x86-64 and AArch64 Linux Rust builds. The links use cargo-portable v0.11.2 and Rust 1.101.0 as examples. Your tool tag, `rustc -Vv` commit, target, link mode and linker map determine which sources to review. A map can show which archive members the linker selected. A sysroot directory only shows what was available.

### GNU targets

The [ABI tables](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/data/LICENSES) supply symbol facts for link-time stubs. The target system supplies the dynamic glibc implementation. The stubs are not runtime libraries to ship.

Even a dynamically linked executable can contain startup code. [glibc.rs](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/src/glibc.rs) generates `Scrt1.o`, constructor support and `libc_nonshared.a`. The archive contains individual wrappers and helpers. [gnu_arch.rs](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/src/gnu_arch.rs) contains the architecture-specific `_start` ports. A `.2.28` target selects an ABI floor, not a source revision for these ports.

For example, glibc 2.28's [x86-64 start.S](https://github.com/bminor/glibc/blob/glibc-2.28/sysdeps/x86_64/start.S) grants a special exception to LGPL-2.1-or-later for linking the compiled file and distributing the linked program. It retains other restrictions and lets modifiers choose whether to retain the exception. The [AArch64 file](https://github.com/bminor/glibc/blob/glibc-2.28/sysdeps/aarch64/start.S) has no such grant in its header. Neither example establishes the terms of a port or another archive member. The generator does not record a per-port upstream revision or exception decision.

### Static musl targets

For these targets, rustup's `rust-std` supplies `libc.a`, startup objects and `libunwind.a` under `$(rustc --print sysroot)/lib/rustlib/<target>/lib/self-contained/`. The [Rust packaging code](https://github.com/rust-lang/rust/blob/1.101.0/src/bootstrap/src/core/build_steps/compile.rs#L395-L431) separates musl objects from LLVM's `crtbegin` and `crtend` objects and unwinder.

The [Rust musl toolchain recipe](https://github.com/rust-lang/rust/blob/1.101.0/src/ci/docker/scripts/musl-toolchain.sh) uses [musl 1.2.5](https://sources.buildroot.net/musl/musl-1.2.5.tar.gz) with patches. The musl source archive includes `COPYRIGHT` with the MIT terms and additional notices. Targets without prebuilt `std` use a [separate musl source path](../reference/environment.md#pinned-offline-assets).

Rust's [CRT build](https://github.com/rust-lang/rust/blob/1.101.0/src/bootstrap/src/core/build_steps/llvm.rs#L2031-L2032) uses LLVM compiler-rt. The matching [LLVM source tree](https://github.com/rust-lang/llvm-project/tree/92e03afdfa564c44fe05fac9cc43180df9a9859d) contains `compiler-rt/lib/builtins/` and `libunwind/`. Both use Apache-2.0 with the LLVM exception. Rust's own library notices are in `share/doc/rust/COPYRIGHT-library.html` under the sysroot.

### Runtime helpers and headers

The [runtime sources](https://github.com/messense/cargo-portable/tree/v0.11.2/crates/cross-sysroot/src/rt) include LLVM compiler-rt ports and target-specific builtins. Their README identifies upstream versions and local changes. The [LLVM exception](https://github.com/messense/cargo-portable/blob/v0.11.2/crates/cross-sysroot/src/rt/LICENSE.TXT#L210-L222) to Apache-2.0 waives sections 4(a), 4(b) and 4(d) for qualifying portions embedded in object form through compilation. It does not grant a blanket waiver for separate archives or source distributions.

The [Linux header pack](https://github.com/messense/cargo-portable/releases/tag/data-20261224) contains `parts/linux` and `licenses/` with glibc, musl, Zig, LGPL, GPL and Linux syscall notices. The [Linux syscall note](https://github.com/messense/cargo-portable/blob/v0.11.2/scripts/licenses/linux-syscall-note.txt) addresses normal system calls. Individual headers can have different terms. Pack notices describe the headers, not the provenance of rustup's libc or every inline function compiled into your binary.

These references help identify material for review. They do not establish that a notice file or a source link satisfies redistribution obligations. Your release may also need matching source, modifications, build inputs or relinking material, including for native dependencies outside the sysroot.
