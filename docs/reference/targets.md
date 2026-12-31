---
icon: lucide/target
---

# Supported targets

Reference for supported target triples, default OS baselines, version suffix syntax, and per-platform constraints. Run `cargo portable targets` to list every mapping and see whether the active Rust toolchain has each standard library installed. In `cargo portable targets` output, a dash in the `CLANG TARGET` column means no Clang triple applies (`wasm32v1-none` and `x86_64-fortanix-unknown-sgx`). Non-iOS Apple static-library targets show their Clang triple alongside `(Rust staticlib only)`, and iOS targets show `(Rust staticlib, standalone cc and c++)`.

For freestanding WebAssembly, Fortanix SGX, and Apple static libraries, `doctor` checks the Rust toolchain only. These Cargo targets have no native wrappers, so `env` and `doctor --project` do not apply. You can still [compile standalone C and C++ for iOS](../guides/standalone-c-and-cpp.md#compile-c-and-c-for-ios).

## Standard targets

Standalone `cc` and `c++` also accept glibc 2.12 through 2.16 on x86-64. Both `--target=x86_64-linux-gnu.2.14` and `--target=x86_64-unknown-linux-gnu.2.14` select glibc 2.14. The x86-64 default and Rust minimum remain 2.17. Cargo builds, `env`, `prepare`, `sysroot` and `doctor` use the Rust minimum.

The pin controls the glibc version macro and link symbols, not the kernel or third-party libraries. Before glibc 2.17, `clock_gettime` needs `-lrt`. The corresponding audit target is the full triple with the same suffix, for example `x86_64-unknown-linux-gnu.2.14`.

Targets with prebuilt standard libraries distributed by `rustup` (installed automatically on first use unless offline):

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu[.<glibc>]`, `aarch64-unknown-linux-gnu[.<glibc>]`, `{armv7,arm,thumbv7neon}-unknown-linux-gnueabihf[.<glibc>]`, `{armv7,arm,armv5te}-unknown-linux-gnueabi[.<glibc>]`, `{i686,i586}-unknown-linux-gnu[.<glibc>]`, `powerpc64le-unknown-linux-gnu[.<glibc>]`, `s390x-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. Links glibc dynamically. |
| `x86_64-unknown-linux-gnu{asan,msan,tsan}[.<glibc>]` | glibc 2.34 | Links Rust's [sanitizer runtime](#sanitizer-targets). MemorySanitizer also instruments C and C++ compiled through the wrappers. |
| `powerpc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. C code uses the secure PLT, matching Rust. |
| `powerpc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Big-endian ELFv1. Supports glibc 2.17 to 2.44. Requires [`mold` on `PATH`](compilers.md#targets-requiring-external-linkers). |
| `sparc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | SPARC V9. Supports glibc 2.17 to 2.44. Requires [`mold` on `PATH`](compilers.md#targets-requiring-external-linkers). |
| `x86_64-unknown-linux-gnux32` | glibc 2.17 | x86-64 instructions with 32-bit pointers. Requires an x32-enabled kernel and runtime. |
| `riscv64gc-unknown-linux-gnu[.<glibc>]` | glibc 2.29 | Supports glibc 2.29 to 2.44. |
| `riscv64a23-unknown-linux-gnu[.<glibc>]` | glibc 2.39 | Supports glibc 2.39 to 2.44. Requires an [RVA23-capable CPU](https://doc.rust-lang.org/rustc/platform-support/riscv64a23-unknown-linux-gnu.html) (`QEMU_CPU=rva23u64` under QEMU). |
| `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.36 | Supports glibc 2.36 to 2.44. |
| `{x86_64,aarch64,i586,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv5te,armv7}-unknown-linux-musleabi`, `{arm,armv7}-unknown-linux-musleabihf` | Static musl | Static linking via `rustup`'s self-contained musl; `cdylib` and `-C target-feature=-crt-static` link dynamically. |
| `{riscv64gc,loongarch64,powerpc64}-unknown-linux-musl` | [Dynamic musl](#dynamic-musl-targets) | Rust executables and `cdylib` link dynamically by default. `-C target-feature=+crt-static` selects static executables. |
| `{aarch64,armv7,x86_64}-unknown-linux-ohos` | [OpenHarmony](#openharmony) | Dynamic Rust, C and C++ executables and shared libraries. Requires Clang. |
| `x86_64-apple-darwin[.<version>]` | macOS 10.12 | Built-in `libSystem` and framework stubs; `SDKROOT` selects a full SDK. See [macOS stubs](macos-stubs.md). |
| `aarch64-apple-darwin[.<version>]` | macOS 11.0 | Built-in `libSystem` and framework stubs; `SDKROOT` selects a full SDK. See [macOS stubs](macos-stubs.md). |
| `universal2-apple-darwin[.<version>]` | macOS 11.0 | Builds both macOS targets and merges binaries, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. |
| `{aarch64,x86_64,i686}-linux-android.<minSdk>`, `{arm,armv7,thumbv7neon}-linux-androideabi.<minSdk>` | Explicit API required | [Rust, C and C++ JNI libraries and executables](#android-jni-libraries) with NDK r28+ or the experimental portable backend. |
| `aarch64-apple-ios[.<version>]` | iOS 10.0 | ARM64 device, [Rust static libraries and standalone C/C++](#ios-static-libraries). |
| `aarch64-apple-ios-sim[.<version>]` | iOS 14.0 | ARM64 simulator, [Rust static libraries and standalone C/C++](#ios-static-libraries). |
| `x86_64-apple-ios[.<version>]` | iOS 10.0 | Intel simulator, [Rust static libraries and standalone C/C++](#ios-static-libraries). |
| `{aarch64,x86_64}-apple-ios-macabi[.<version>]` | Mac Catalyst 14.0 (ARM64), 13.1 (Intel) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-tvos[-sim][.<version>]` | tvOS 10.0 (device), 14.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-watchos[-sim][.<version>]` | watchOS 26.0 (device), 7.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-visionos[-sim][.<version>]` | visionOS 1.0 | [Rust static libraries only](#other-apple-static-libraries). |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,i686,aarch64}-pc-windows-gnullvm` | MinGW | `i686-pc-windows-gnullvm` downloads the [LLVM-MinGW UCRT archive](environment.md#pinned-offline-assets) once (84 MB). Other targets use `static.rust-lang.org`. `windows-gnu` raw-dylib imports (`windows-sys` 0.60+) use a built-in `dlltool`. |
| `{x86_64,aarch64,arm64ec,i686}-pc-windows-msvc` | MSVC SDK | Requires Microsoft's Visual C++ runtime and Windows SDK via `cargo portable fetch-msvc-sdk` or `CARGO_PORTABLE_MSVC_SDK`. See [Cross-compile for Windows MSVC](../guides/windows-msvc.md). |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 | Standalone `cc` and `c++` also support `--target=x86_64-unknown-freebsd.13`. All 13.x pins use the 13.0 ABI snapshot. |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. |
| `x86_64-unknown-illumos` | illumos sysroot 20210501 | Links against the illumos sysroot libraries used by Rust's illumos builds. C only (`libc++` does not support illumos). |
| `x86_64-pc-solaris` | Solaris 11.4 | Uses illumos libraries and headers. C functions added by illumos after the fork may be missing at runtime. No C++. |
| `sparcv9-sun-solaris` | Solaris 11.4 | Big-endian SPARC V9. Requires [`mold` on `PATH`](compilers.md#targets-requiring-external-linkers) and a SPARC-capable Clang for C. No C++. Verified under [OpenIndiana QEMU](../development/openindiana.md); Oracle Solaris execution is unverified. |
| `x86_64-fortanix-unknown-sgx` | Fortanix SGX | Rust `build` only, one target at a time, without `--audit`, `--isolated`, or `--native-prefix`. Produces an ELF converted with `ftxsgx-elf2sgxs` for [enclave execution](https://doc.rust-lang.org/rustc/platform-support/x86_64-fortanix-unknown-sgx.html). |
| `wasm32-unknown-unknown`, `wasm32v1-none` | [Freestanding WebAssembly](#freestanding-webassembly) | Rust and standalone C/C++ on `wasm32-unknown-unknown`. `wasm32v1-none` is Rust only and requires `#![no_std]`. |
| `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, `wasm32-wasip1-threads` | WASI | WASIp2 and WASIp3 commands are components. C++ uses `-fno-exceptions` and enables POSIX threads only for `wasip1-threads`. WASIp3 C/C++ needs a compiler with cooperative threading support (such as Clang 23). On macOS, Apple Clang lacks `wasm32` (use Homebrew LLVM or `zig`). |

## Targets without prebuilt std

Targets that `rustc` recognizes without prebuilt `rustup` packages require nightly Rust with the `rust-src` component (`rustup toolchain install nightly --component rust-src`).

- On first use, `cargo-portable` builds `std` with `-Zbuild-std` in a private workspace and caches the result by compiler and target without modifying `rustup`.
- The initial build requires Cargo dependency access and a host linker for build scripts. A failed `rustup target add` on a published target never falls back to a source build.
- Source-built musl targets require Clang or Zig even for pure Rust projects. `cargo-portable` downloads and verifies `musl` 1.2.5, builds its startup files, and generates dynamic link stubs. Deploy with the matching musl loader and `libgcc_s.so.1`.
- MIPS Release 6 under QEMU requires `QEMU_CPU=mips32r6-generic` (32-bit) or `QEMU_CPU=I6400` (64-bit).

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `powerpc64-unknown-linux-gnuelfv2` | glibc 2.17 | Big-endian ELFv2. Requires an ELFv2 runtime such as ArchPOWER with `/lib64/ld64.so.2`. |
| `{armv4t,armeb}-unknown-linux-gnueabi` | glibc 2.17 | ARMv4T uses Linux kernel helpers. Big-endian ARM requires a BE8 soft-float runtime. |
| `{aarch64,i686,powerpc64,powerpc64le,x86_64}-oe-linux-gnu`, `armv7-oe-linux-gnueabihf`, `riscv64-oe-linux-gnu` | glibc 2.17 (RISC-V: 2.29) | OpenEmbedded/Yocto. Big-endian `powerpc64` uses ELFv1 and requires `mold`. |
| `{aarch64,x86_64}-vega-linux-gnu`, `armv7-vega-linux-gnueabihf` | glibc 2.35 | Vega OS. Even Rust-only builds require Clang and Linux headers to build LLVM `libunwind` from `rust-src`. |
| `sparc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | 32-bit SPARC V8+. Supports glibc 2.17 to 2.44. Requires [GNU `ld` with `elf32_sparc` on `PATH`](compilers.md#targets-requiring-external-linkers). |
| `{aarch64_be,mips,mipsel}-unknown-linux-gnu`, `{mips64,mips64el}-unknown-linux-gnuabi64` | glibc 2.17 | MIPS uses hard float, O32 or N64. |
| `{mipsisa32r6,mipsisa32r6el}-unknown-linux-gnu`, `{mipsisa64r6,mipsisa64r6el}-unknown-linux-gnuabi64` | glibc 2.23 | Requires a Release 6 CPU and NaN-2008 runtime. |
| `riscv32gc-unknown-linux-gnu` | glibc 2.33 | RV32GC with ILP32D. |
| `{aarch64_be,mips,mipsel,riscv32gc,s390x}-unknown-linux-musl`, `{mips64,mips64el}-unknown-linux-muslabi64`, `mips64-openwrt-linux-musl` | Dynamic musl | MIPS32 and OpenWrt use soft float; other MIPS64 targets use hard float. |
| `thumbv7neon-unknown-linux-musleabihf`, `powerpc-unknown-linux-musl`, `powerpc-unknown-linux-muslspe` | Dynamic musl | Thumb requires ARMv7 hard float and NEON. PowerPC SPE requires an SPE runtime with `ld-musl-powerpc-sf.so.1`. |
| `loongarch64-unknown-linux-ohos` | [OpenHarmony](#openharmony) | Experimental, link-tested only. Requires Clang. |
| `riscv64-linux-android.<minSdk>` | API 35 to 37 | [Experimental Rust and C builds](#risc-v-android) using the portable backend. |
| `{armv6,armv7,riscv64gc,powerpc,powerpc64,powerpc64le}-unknown-freebsd[.<release>]` | FreeBSD 14 | Supports FreeBSD 14 or later. See [RISC-V FreeBSD note](#risc-v-freebsd) for JITs. |
| `{aarch64,aarch64_be,i586,i686,mipsel,powerpc,sparc64}-unknown-netbsd[.<release>]`, `{armv6,armv7}-unknown-netbsd-eabihf[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. `sparc64` requires [`mold` on `PATH`](compilers.md#targets-requiring-external-linkers). |
| `riscv64gc-unknown-netbsd[.<release>]` | NetBSD 11.0 | Supports NetBSD 11.0 or later. |
| `x86_64-unknown-dragonfly` | DragonFly BSD 6.4.2 | Dynamic Rust and C. Requires Clang and the `dragonfly` pack even for Rust-only builds. No C++. |
| `{x86_64,i686,aarch64,powerpc,powerpc64,riscv64gc,sparc64}-unknown-openbsd[.<release>]` | OpenBSD 8.0 | Supports OpenBSD 7.8 or later; the current standard library requires 8.0. `sparc64` requires [`mold` on `PATH`](compilers.md#targets-requiring-external-linkers). |
| `x86_64-unknown-hurd-gnu`, `i686-unknown-hurd-gnu` | GNU/Hurd glibc 2.41 | Dynamic linking only, no C++. C includes Mach and Hurd RPC headers. Requires a Hurd guest (not Linux user-mode QEMU). |
| `{x86_64,i686}-unknown-haiku` | Haiku R1/beta6 | [Dynamic Rust and C only](#haiku). `i686` uses modern `x86` libraries on `x86_gcc2h`, not legacy GCC 2. No SDK required. No C++. |
| `aarch64-unknown-illumos` | OmniOS Braich 151059 | Dynamic Rust and C using source-derived stubs and ARM64 headers. No external SDK. No C++. Experimental ABI. |

## Version suffixes

| Target family | Syntax | Example |
| --- | --- | --- |
| Android | `<triple>.<minSdk>` (required) | `aarch64-linux-android.24` |
| Linux glibc | `<triple>.<major>.<minor>` | `aarch64-unknown-linux-gnu.2.17` |
| Apple targets | `<triple>.<major>.<minor>` or `<triple>.<major>.<minor>.<patch>` | `aarch64-apple-darwin.13.0` |
| FreeBSD, NetBSD, OpenBSD | `<triple>.<major>` or `<triple>.<major>.<minor>` | `x86_64-unknown-freebsd.15`, `x86_64-unknown-netbsd.10.1`, `x86_64-unknown-openbsd.7.8` |

When running `rustup target add` manually, omit the version suffix.

## Platform specifications

### Android JNI libraries

For JNI build and Gradle packaging steps, see [Build Android and iOS libraries](../guides/mobile.md#call-rust-from-android). Android JNI builds follow these target specifications:

- **Default backend (`ndk`):** Requires [Android NDK](https://developer.android.com/ndk/downloads) r28 or newer pointed to by `ANDROID_NDK_HOME`. Uses the NDK's Clang, archiver, headers, and runtime in place without redistributing the NDK.
- **API suffix:** Required on `--target`; corresponds to the app's `minSdk` (at least 21 and within the NDK's supported range), not `targetSdk`. Direct imports of newer symbols fail at link time.
- **ABI mapping:** `aarch64-linux-android` maps to `arm64-v8a`; `x86_64-linux-android` to `x86_64`; `i686-linux-android` to `x86`; `arm-linux-androideabi`, `armv7-linux-androideabi`, and `thumbv7neon-linux-androideabi` all compile C for ARMv7 and map to `armeabi-v7a`.
- **Scope:** Rust, C and C++ shared libraries and executables. With the NDK, `cargo portable c++` uses the NDK's libc++. Package `libc++_shared.so` for each ABI when linking dynamically, or pass `-static-libstdc++` to link libc++ statically. `env --cmake` and APK packaging are out of scope.
- **Page alignment:** NDK r28+ aligns 64-bit ELF load segments for [16 KB pages](https://developer.android.com/guide/practices/page-sizes) by default.

#### Experimental Android builds without an NDK

On Linux, `CARGO_PORTABLE_ANDROID_BACKEND=portable` selects the NDK-free backend.

- **Sysroot coverage:** One SHA-256-verified archive covers ARM, ARM64, x86, and x86-64 at API levels 21 to 37 and RISC-V 64 at API levels 35 to 37.
- **Contents:** Bionic headers, JNI, Android logging, startup objects, static LLVM `libunwind`, and link stubs for `libc`, `libm`, `libdl`, and `liblog`. Link stubs are link-time only and must not be packaged into an app.
- **Backend isolation:** `ndk` and `portable` never fall back to each other. C and C++ dependencies under `portable` use bundled Clang or `CLANG`. Static executables, CMake, and other platform libraries are out of scope.
- **C++:** The portable backend links its own static libc++ and libc++abi. Keep C++ objects and exceptions inside one shared library. For multiple libraries sharing a C++ runtime, use the NDK's `libc++_shared.so` instead.
- **Offline overrides:** See [Pinned offline assets](environment.md#pinned-offline-assets). To build a sysroot from source, see [Packaging and releases](../development/packaging-and-releases.md#portable-android-sysroot-and-audit-table).

#### RISC-V Android

RISC-V Android builds have these requirements and limits:

- `riscv64-linux-android.<minSdk>` (API 35 to 37) selects the `portable` backend automatically and rejects `CARGO_PORTABLE_ANDROID_BACKEND=ndk`.
- Requires nightly Rust with `rust-src` and a Clang with RISC-V support (such as Clang 20). Use the same nightly toolchain for `cargo +nightly portable cc`.
- Provisional ABI requires LP64D and `rv64gcv_zba_zbb_zbs`.
- Native execution has been verified under Linux user-mode QEMU with Bionic; Android devices, ART, and JNI calls are unverified.

### iOS static libraries

For Swift bridging and build steps, see [Build Android and iOS libraries](../guides/mobile.md#call-rust-from-ios). iOS targets follow these specifications:

- **Scope:** Pure Rust static libraries (`crate-type = ["staticlib"]`) built on any host without Xcode or an Apple SDK.
- **Rust commands:** `cargo portable build` (`b`) builds one target at a time. `cargo portable audit` checks archives. If `--message-format` is passed to `build`, it must be JSON so `cargo-portable` can locate and verify the archive.
- **Standalone C and C++:** `cargo portable cc` supports `-c`, `-S`, and `-E` without an SDK or target Rust standard library. `cargo portable c++`, Apple headers, and links require an external iPhoneOS or iPhoneSimulator SDK selected by `-isysroot` or `SDKROOT`, where `-isysroot` overrides `SDKROOT`. `env` and `sysroot` are unsupported.
- **Deployment baseline:** Explicit suffix overrides `IPHONEOS_DEPLOYMENT_TARGET`; otherwise the table default applies. The consuming app's minimum iOS version must be at least as high as the library's.
- **Out of scope:** Cargo builds with native dependencies, final app linking and [XCFramework packaging](https://developer.apple.com/documentation/xcode/creating-a-multi-platform-binary-framework-bundle) require Xcode and the iOS SDK. `fetch-macos-sdk` does not provide iOS SDKs.

### Other Apple static libraries

Mac Catalyst, tvOS, watchOS, and visionOS follow the same `staticlib`-only rules as iOS (single target per `build`, plus archive `audit`):

| Platform | Environment variable default | Notes |
| --- | --- | --- |
| Mac Catalyst (`{aarch64,x86_64}-apple-ios-macabi`) | `IPHONEOS_DEPLOYMENT_TARGET` | Floors: 14.0 (ARM64), 13.1 (Intel). |
| tvOS (`aarch64-apple-tvos[-sim]`) | `TVOS_DEPLOYMENT_TARGET` | Floors: 10.0 (device), 14.0 (simulator). |
| watchOS (`aarch64-apple-watchos[-sim]`) | `WATCHOS_DEPLOYMENT_TARGET` | Floors: 26.0 (device; does not cover `arm64_32`), 7.0 (simulator). |
| visionOS (`aarch64-apple-visionos[-sim]`) | `XROS_DEPLOYMENT_TARGET` | Floor: 1.0. |

Xcode is required for Apple headers, final linking, and runtime testing.

### Freestanding WebAssembly

Freestanding WebAssembly targets follow these rules:

- `wasm32-unknown-unknown` includes `std` without working OS facilities (files, threads).
- `wasm32v1-none` targets WebAssembly 1.0 with `core` and `alloc` only (`#![no_std]` with a user-supplied panic handler and optional allocator).
- Cargo builds install missing `rustup` targets and leave linking to `rustc`, without native wrappers. [Standalone C and C++](../guides/standalone-c-and-cpp.md#compile-freestanding-c-and-c-for-webassembly) need no target `rust-std` and supply no startup objects, libc, libc++, C++ standard library headers or WASI runtime. The `cc` and `c++` drivers accept `wasm32-unknown-unknown` and its `wasm32-freestanding` alias. C++ defaults to `-fno-exceptions -fno-rtti -fno-threadsafe-statics`; explicit flags override these defaults without adding runtime libraries.
- Build separately from other platforms. `--isolated` is supported; `--native-prefix`, `--audit`, and `--runner` do not apply. Use a WASI target for `wasi-libc` or `--runner wasmtime`.

### Dynamic musl targets

Dynamic musl targets use these ABI and linking rules:

- `riscv64gc-unknown-linux-musl`, `loongarch64-unknown-linux-musl`, and `powerpc64-unknown-linux-musl` link dynamically by default.
- Native C dependencies must match the target ABI (ILP32D on RV32GC, LP64D on RV64GC and LoongArch, and big-endian ELFv2 on `powerpc64`).
- Under QEMU (`--runner qemu --runtime <root>`), provide a matching musl root (Alpine provides `riscv64` and `loongarch64`; `powerpc64` requires a big-endian musl root with `/lib/ld-musl-powerpc64.so.1`).
- Static executables on targets with `rustup`'s self-contained musl opt in via `RUSTFLAGS='-C target-feature=+crt-static'` (Rust skips `cdylib` output when `+crt-static` is enabled).

### Sanitizer targets

Sanitizer targets enforce these instrumentation and glibc requirements:

- For `x86_64-unknown-linux-gnumsan`, C and C++ wrappers pass `-fsanitize=memory` so MemorySanitizer tracks native writes into Rust buffers. External native dependencies must also be rebuilt with MemorySanitizer to avoid false positives; `audit` cannot verify instrumentation coverage.
- Rust's prebuilt sanitizer runtimes call `sysconf(_SC_SIGSTKSZ)` to size the alternate signal stack, which can abort before `main` on glibc older than 2.34. `audit --target` warns if a sanitizer triple pins glibc below 2.34. Running on older glibc requires setting `ASAN_OPTIONS=use_sigaltstack=0`, `MSAN_OPTIONS=use_sigaltstack=0`, or `TSAN_OPTIONS=use_sigaltstack=0`.

### OpenHarmony

OpenHarmony targets follow these toolchain and linking rules:

- Requires Clang with the target backend even for pure Rust builds. The `ohos` header pack supplies public C headers, libc symbol lists, startup sources, and LLVM `libunwind` without an OpenHarmony SDK.
- Uses the bare triple without an API suffix.
- Produces dynamic PIE executables and shared libraries targeting the platform libc without a minimum API guarantee. `cargo portable c++ --target x86_64-unknown-linux-ohos hello.cpp -o hello` links libc++, libc++abi and the unwinder statically. Keep C++ objects and exceptions inside one shared library. Static executables and framework libraries are out of scope.
- Never deploy the generated `libc.so` stub; run on a device or supply a real OpenHarmony loader via `--runner qemu --runtime <root>`.

### Haiku

Haiku targets have these requirements and limits:

- Targets `x86_64-unknown-haiku` and `i686-unknown-haiku` (Haiku R1/beta6) on nightly Rust with `rust-src`.
- Pure Rust builds require no Haiku downloads. C builds use Clang and the `haiku` header pack and link `libroot` (including pthreads and math) by default; pass `-lnetwork`, `-lbsd`, or `-lgnu` for supplemental API subsets.
- Static executables and C++ are unsupported. Execution requires Haiku or a full-system QEMU Haiku R1/beta6 image (Linux user-mode QEMU cannot run Haiku binaries).

### RISC-V FreeBSD

On `riscv64gc-unknown-freebsd`, `__clear_cache` cannot guarantee instruction-cache coherency across CPU migrations because `membarrier` only reaches CPUs currently running the process (and falls back to local `fence.i` if denied). JIT engines must pin executing threads to a CPU and execute `fence.i` on that CPU after publishing generated code.
