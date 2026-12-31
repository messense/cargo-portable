---
icon: lucide/scale
---

# Portability baselines and audit limits

Pinning a target baseline such as `aarch64-unknown-linux-gnu.2.17` or `aarch64-apple-darwin.13.0` constrains which OS symbols a binary imports at link time. Understanding what a pin controls, and what stays outside its reach, prevents runtime surprises on older machines.

## How version pinning works

Every OS platform versions its ABI differently, so `cargo-portable` enforces baselines using the mechanism each platform supports:

- **Linux glibc:** `cargo-portable` generates stub shared libraries containing only the symbol versions that existed in the pinned glibc release (for example glibc 2.17 for `manylinux2014`). If Rust or C code tries to link a symbol introduced in a newer glibc, linking fails immediately or redirects to the older versioned symbol.
- **macOS and Apple platforms:** The suffix sets the deployment target passed to `rustc`, Clang, and `lld`, which records the minimum OS version in Mach-O load commands. When using the built-in macOS stub SDK, `cargo-portable` also hides selected newer framework exports below their documented deployment floors and checks strong system imports after linking.
- **Android:** The required `<minSdk>` suffix selects the NDK or portable sysroot headers and stub libraries for that API level. Direct imports of newer symbols fail at link time.
- **FreeBSD, NetBSD, and OpenBSD:** The suffix selects the stub symbols for that release. FreeBSD versions C library symbols (`FBSD_1.x`), while NetBSD and OpenBSD do not.

## What a version pin does not guarantee

A successful build with a version pin is necessary for portability, not sufficient on its own.

### C++ and compiler runtimes on Linux

A glibc pin restricts `libc.so.6`, `libm.so.6`, and other glibc libraries. It does not restrict symbol versions imported from `libstdc++.so.6` (`GLIBCXX_*`, `CXXABI_*`) or `libgcc_s.so.1` (`GCC_*`).

When using `cargo-portable`'s default `libc++` or static `libstdc++.a` via `CARGO_PORTABLE_GXX`, C++ code does not depend on the target machine's `libstdc++.so.6`. If you link prebuilt native libraries that dynamically depend on `libstdc++.so.6`, check their `GLIBCXX` and `CXXABI` requirements with `cargo portable audit`.

### Optional weak imports

Some crates and toolchains emit weak imports (`STB_WEAK` with `VER_FLG_WEAK` on ELF, or weak-linked symbols on Mach-O) to probe for newer OS functions at runtime and fall back when they are absent.

On ELF targets (glibc and Android), `cargo portable audit` treats confirmed weak imports above the baseline as warnings rather than failures, because static binary inspection cannot prove whether the binary checks for `NULL` before calling the function. On Mach-O targets, `cargo portable audit` records weak imports above the deployment floor in JSON `import_audit.findings` without emitting warnings. Test fallback code paths on the oldest OS release you plan to support.

### Unversioned C library symbols

Musl, NetBSD, OpenBSD, illumos, Solaris, Haiku, and OpenHarmony do not attach per-release versions to C library symbols in ELF binaries. For NetBSD and OpenBSD, `cargo portable audit` warns that an explicit release pin cannot be verified statically. Verify compatibility by testing on the oldest target release.

### Full macOS SDKs and unlisted APIs

Setting `SDKROOT` to a full Apple SDK bypasses `cargo-portable`'s stub filtering and post-link floor checks, because the full SDK exposes every API in that SDK version. Even with built-in stubs, deployment floor coverage is partial. `cargo portable audit` warns about known imports above the deployment target on any Mach-O binary, including binaries linked against a full SDK, but it does not detect unlisted APIs, dynamic lookups, or stripped symbol tables.

### Windows PE headers and DLLs

A PE file's subsystem version is a header value, not a verified minimum Windows release. PE import tables record direct DLL imports only, not transitive DLL dependencies, static libraries, or libraries loaded dynamically with `LoadLibrary`.

## Static inspection versus runtime verification

`cargo portable audit` inspects ELF, Mach-O, Apple static archives, and PE files directly on disk without executing them or loading host libraries. That makes it fast and safe to run in CI on any host OS.

To catch missing transitive libraries or version mismatches in a deployed bundle on Linux, run `cargo portable audit --recursive --sysroot <rootfs>` against a staged target filesystem. To catch runtime behavior issues such as CPU instruction requirements, dynamic `dlopen` calls, or weak-symbol fallback bugs, run the binary on the target OS or under an emulator with a real runtime root.
