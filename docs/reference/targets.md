# Supported targets

Run `cargo portable targets` to list supported targets and check which Rust standard libraries are installed for your active toolchain. A dash in the Clang column means there is no C/C++ wrapper.

For freestanding WebAssembly, Fortanix SGX, and Apple static libraries, `doctor` checks the Rust toolchain only. These Rust-only targets have no native wrappers, so `env` and `doctor --project` do not apply.

## Standard targets

These targets have prebuilt standard libraries distributed by `rustup` (installed automatically on first use).

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu[.<glibc>]`, `aarch64-unknown-linux-gnu[.<glibc>]`, `{armv7,arm,thumbv7neon}-unknown-linux-gnueabihf[.<glibc>]`, `{armv7,arm,armv5te}-unknown-linux-gnueabi[.<glibc>]`, `{i686,i586}-unknown-linux-gnu[.<glibc>]`, `powerpc64le-unknown-linux-gnu[.<glibc>]`, `s390x-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. Links glibc dynamically. |
| `x86_64-unknown-linux-gnu{asan,msan,tsan}[.<glibc>]` | glibc 2.34 | Links Rust's [sanitizer runtime](#sanitizer-targets). MemorySanitizer also instruments C and C++ compiled through the wrappers. |
| `powerpc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. C code uses the secure PLT, matching Rust. |
| `powerpc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Big-endian ELFv1. Supports glibc 2.17 to 2.44. Requires [mold on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld). |
| `sparc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | SPARC V9. Supports glibc 2.17 to 2.44. Requires [mold on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld). |
| `x86_64-unknown-linux-gnux32` | glibc 2.17 | x86-64 instructions with 32-bit pointers. Requires an x32-enabled kernel and runtime. |
| `riscv64gc-unknown-linux-gnu[.<glibc>]` | glibc 2.29 | Supports glibc 2.29 to 2.44. |
| `riscv64a23-unknown-linux-gnu[.<glibc>]` | glibc 2.39 | Supports glibc 2.39 to 2.44. Requires an [RVA23-capable CPU](https://doc.rust-lang.org/rustc/platform-support/riscv64a23-unknown-linux-gnu.html) (`QEMU_CPU=rva23u64` under QEMU). |
| `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.36 | Supports glibc 2.36 to 2.44. |
| `{x86_64,aarch64,i586,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv5te,armv7}-unknown-linux-musleabi`, `{arm,armv7}-unknown-linux-musleabihf` | Static musl | Static linking via `rustup`'s self-contained musl; `cdylib` and `-C target-feature=-crt-static` link dynamically. |
| `{riscv64gc,loongarch64,powerpc64}-unknown-linux-musl` | [Dynamic musl](#dynamic-musl-targets) | Rust executables and `cdylib` link dynamically by default. Pass `-C target-feature=+crt-static` for static executables. |
| `{aarch64,armv7,x86_64}-unknown-linux-ohos` | [OpenHarmony](#openharmony) | Dynamic Rust and C executables and shared libraries. Requires Clang. |
| `x86_64-apple-darwin[.<version>]` | macOS 10.12 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `aarch64-apple-darwin[.<version>]` | macOS 11.0 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `universal2-apple-darwin[.<version>]` | macOS 11.0 | Builds both macOS targets and merges binaries, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. |
| `{aarch64,x86_64,i686}-linux-android.<minSdk>`, `{arm,armv7,thumbv7neon}-linux-androideabi.<minSdk>` | Explicit API required | [Rust and C JNI libraries and executables](#android-jni-libraries) with NDK r28+ or the experimental portable backend. |
| `aarch64-apple-ios[.<version>]` | iOS 10.0 | ARM64 device, [Rust static libraries only](#ios-static-libraries). |
| `aarch64-apple-ios-sim[.<version>]` | iOS 14.0 | ARM64 simulator, [Rust static libraries only](#ios-static-libraries). |
| `x86_64-apple-ios[.<version>]` | iOS 10.0 | Intel simulator, [Rust static libraries only](#ios-static-libraries). |
| `{aarch64,x86_64}-apple-ios-macabi[.<version>]` | Mac Catalyst 14.0 (ARM64), 13.1 (Intel) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-tvos[-sim][.<version>]` | tvOS 10.0 (device), 14.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-watchos[-sim][.<version>]` | watchOS 26.0 (device), 7.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-visionos[-sim][.<version>]` | visionOS 1.0 | [Rust static libraries only](#other-apple-static-libraries). |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,i686,aarch64}-pc-windows-gnullvm` | MinGW | `i686-pc-windows-gnullvm` downloads the [LLVM-MinGW UCRT archive](../guides/offline-and-cache.md#target-specific-offline-assets) once (84 MB). Other targets use `static.rust-lang.org`. `windows-gnu` raw-dylib imports (`windows-sys` 0.60+) use a built-in `dlltool`. |
| `{x86_64,aarch64,arm64ec,i686}-pc-windows-msvc` | MSVC SDK | Requires Microsoft's Visual C++ runtime and Windows SDK via `cargo portable fetch-msvc-sdk` or `CARGO_PORTABLE_MSVC_SDK`. See [Windows MSVC](../guides/windows-msvc.md). |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 | Supports FreeBSD 14 or later. |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. |
| `x86_64-unknown-illumos` | illumos sysroot 20210501 | Links against the illumos sysroot libraries used by Rust's illumos builds. C only (`libc++` does not support illumos). |
| `x86_64-pc-solaris` | Solaris 11.4 | Uses illumos libraries and headers. C functions added by illumos after the fork may be missing at runtime. No C++. |
| `sparcv9-sun-solaris` | Solaris 11.4 | Big-endian SPARC V9. Requires [mold on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld) and a SPARC-capable Clang for C. No C++. Verified under [OpenIndiana QEMU](../development/openindiana.md); Oracle Solaris execution is unverified. |
| `x86_64-fortanix-unknown-sgx` | Fortanix SGX | Rust `build` only, one target at a time, without `--audit`, `--isolated`, or `--native-prefix`. Convert the ELF with `ftxsgx-elf2sgxs` before [running an enclave](https://doc.rust-lang.org/rustc/platform-support/x86_64-fortanix-unknown-sgx.html). |
| `wasm32-unknown-unknown`, `wasm32v1-none` | [Freestanding WebAssembly](#freestanding-webassembly) | Rust only. `wasm32v1-none` requires `#![no_std]`. |
| `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, `wasm32-wasip1-threads` | WASI | WASIp2 and WASIp3 commands are components. C++ uses `-fno-exceptions` and enables POSIX threads only for `wasip1-threads`. WASIp3 C/C++ needs a compiler with cooperative threading support (such as Clang 23). On macOS, use Homebrew LLVM or `zig` if Apple Clang lacks `wasm32`. |

## Targets without prebuilt std

For targets that `rustc` recognizes but `rustup` does not distribute as prebuilt packages, install nightly Rust with `rust-src`:

```sh
rustup toolchain install nightly --component rust-src
cargo +nightly portable doctor --target mips64-openwrt-linux-musl
cargo +nightly portable build --target mips64-openwrt-linux-musl
```

On first use, `cargo-portable` builds `std` with `-Zbuild-std` in a private workspace and caches the result by compiler and target without modifying `rustup`. The initial build needs access to Cargo dependencies and a host linker for build scripts. A failed `rustup target add` on a published target never falls back to a source build.

For source-built musl targets, install Clang or Zig even for pure Rust projects: `cargo-portable` downloads and verifies musl 1.2.5, builds its startup files, and generates link stubs. Deploy with the matching musl loader and `libgcc_s.so.1` (dynamic linking only). For MIPS Release 6 under QEMU, set `QEMU_CPU=mips32r6-generic` (32-bit) or `QEMU_CPU=I6400` (64-bit).

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `powerpc64-unknown-linux-gnuelfv2` | glibc 2.17 | Big-endian ELFv2. Requires an ELFv2 runtime such as ArchPOWER with `/lib64/ld64.so.2`. |
| `{armv4t,armeb}-unknown-linux-gnueabi` | glibc 2.17 | ARMv4T uses Linux kernel helpers. Big-endian ARM requires a BE8 soft-float runtime. |
| `{aarch64,i686,powerpc64,powerpc64le,x86_64}-oe-linux-gnu`, `armv7-oe-linux-gnueabihf`, `riscv64-oe-linux-gnu` | glibc 2.17 (RISC-V: 2.29) | OpenEmbedded/Yocto. Big-endian `powerpc64` uses ELFv1 and requires `mold`. |
| `{aarch64,x86_64}-vega-linux-gnu`, `armv7-vega-linux-gnueabihf` | glibc 2.35 | Vega OS. Even Rust-only builds need Clang and Linux headers to build LLVM `libunwind` from `rust-src`. |
| `sparc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | 32-bit SPARC V8+. Supports glibc 2.17 to 2.44. Requires [GNU `ld` with `elf32_sparc` on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld). |
| `{aarch64_be,mips,mipsel}-unknown-linux-gnu`, `{mips64,mips64el}-unknown-linux-gnuabi64` | glibc 2.17 | MIPS uses hard float, O32 or N64. |
| `{mipsisa32r6,mipsisa32r6el}-unknown-linux-gnu`, `{mipsisa64r6,mipsisa64r6el}-unknown-linux-gnuabi64` | glibc 2.23 | Requires a Release 6 CPU and NaN-2008 runtime. |
| `riscv32gc-unknown-linux-gnu` | glibc 2.33 | RV32GC with ILP32D. |
| `{aarch64_be,mips,mipsel,riscv32gc,s390x}-unknown-linux-musl`, `{mips64,mips64el}-unknown-linux-muslabi64`, `mips64-openwrt-linux-musl` | Dynamic musl | MIPS32 and OpenWrt use soft float; other MIPS64 targets use hard float. |
| `thumbv7neon-unknown-linux-musleabihf`, `powerpc-unknown-linux-musl`, `powerpc-unknown-linux-muslspe` | Dynamic musl | Thumb requires ARMv7 hard float and NEON. PowerPC SPE requires an SPE runtime with `ld-musl-powerpc-sf.so.1`. |
| `loongarch64-unknown-linux-ohos` | [OpenHarmony](#openharmony) | Experimental, link-tested only. Requires Clang. |
| `riscv64-linux-android.<minSdk>` | API 35 to 37 | [Experimental Rust and C builds](#risc-v-android) using the portable backend. |
| `{armv6,armv7,riscv64gc,powerpc,powerpc64,powerpc64le}-unknown-freebsd[.<release>]` | FreeBSD 14 | Supports FreeBSD 14 or later. See [RISC-V FreeBSD note](#risc-v-freebsd) for JITs. |
| `{aarch64,aarch64_be,i586,i686,mipsel,powerpc,sparc64}-unknown-netbsd[.<release>]`, `{armv6,armv7}-unknown-netbsd-eabihf[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. `sparc64` requires [mold on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld). |
| `riscv64gc-unknown-netbsd[.<release>]` | NetBSD 11.0 | Supports NetBSD 11.0 or later. |
| `x86_64-unknown-dragonfly` | DragonFly BSD 6.4.2 | Dynamic Rust and C. Requires Clang and the `dragonfly` pack even for Rust-only builds. No C++. |
| `{x86_64,i686,aarch64,powerpc,powerpc64,riscv64gc,sparc64}-unknown-openbsd[.<release>]` | OpenBSD 8.0 | Supports OpenBSD 7.8 or later; the current standard library requires 8.0. `sparc64` requires [mold on `PATH`](../guides/building.md#targets-that-require-mold-or-gnu-ld). |
| `x86_64-unknown-hurd-gnu`, `i686-unknown-hurd-gnu` | GNU/Hurd glibc 2.41 | Dynamic linking only, no C++. C includes Mach and Hurd RPC headers. Run in a Hurd guest, not Linux user-mode QEMU. |
| `{x86_64,i686}-unknown-haiku` | Haiku R1/beta6 | [Dynamic Rust and C only](#haiku). `i686` uses modern `x86` libraries on `x86_gcc2h`, not legacy GCC 2. No SDK required. No C++. |
| `aarch64-unknown-illumos` | OmniOS Braich 151059 | Dynamic Rust and C using source-derived stubs and ARM64 headers. No external SDK. No C++. Experimental ABI. |

## Version suffixes

These target families accept version suffixes on `--target`:

- **Android**: `<triple>.<minSdk>` (required, for example `aarch64-linux-android.24`).
- **Linux glibc**: `<triple>.<major>.<minor>` (for example `aarch64-unknown-linux-gnu.2.17`).
- **Apple targets**: `<triple>.<major>.<minor>` or `<triple>.<major>.<minor>.<patch>` (for example `aarch64-apple-darwin.13.0`).
- **FreeBSD, NetBSD, and OpenBSD**: `<triple>.<major>` or `<triple>.<major>.<minor>` (for example `x86_64-unknown-freebsd.15`, `x86_64-unknown-netbsd.10.1`, `x86_64-unknown-openbsd.7.8`).

When running `rustup target add` manually, omit the version suffix.

## Platform notes

### Android JNI libraries

Install [Android NDK](https://developer.android.com/ndk/downloads) r28 or newer and point `ANDROID_NDK_HOME` at its root. Set `crate-type = ["cdylib"]` under `[lib]` in `Cargo.toml`:

```sh
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
cargo portable doctor --target aarch64-linux-android.24
cargo portable build --release --target aarch64-linux-android.24
```

- Output lands in `target/aarch64-linux-android/release/`. Use `--isolated` to keep outputs for multiple API levels.
- Set the suffix to your app's `minSdk`, not `targetSdk` (at least 21 and within the NDK's supported range). Direct imports of newer symbols fail at link time.
- `arm-linux-androideabi`, `armv7-linux-androideabi`, and `thumbv7neon-linux-androideabi` all build C for ARMv7 and map to `jniLibs/armeabi-v7a/`.
- `cargo-portable` uses the NDK's Clang, archiver, headers, and runtime in place without redistributing the NDK. Scope covers Rust and C shared libraries and executables (C++ runtime selection, CMake integration, and APK packaging are out of scope).
- NDK r28+ aligns 64-bit ELF load segments for [16 KB pages](https://developer.android.com/guide/practices/page-sizes) by default.

#### Experimental Android builds without an NDK

On Linux, set `CARGO_PORTABLE_ANDROID_BACKEND=portable` to build without an installed NDK. The first build downloads a single SHA-256-verified sysroot covering ARM, ARM64, x86, and x86-64 at API levels 21 to 37 and RISC-V 64 at API levels 35 to 37:

```sh
rustup target add aarch64-linux-android
export CARGO_PORTABLE_ANDROID_BACKEND=portable
cargo portable doctor --target aarch64-linux-android.21
cargo portable prepare --target aarch64-linux-android.21
cargo portable build --release --target aarch64-linux-android.21
```

- The `ndk` and `portable` backends never fall back to each other. For C dependencies under `portable`, use bundled Clang or set `CLANG`.
- The sysroot includes Bionic headers, JNI, Android logging, startup objects, static LLVM `libunwind`, and link stubs for `libc`, `libm`, `libdl`, and `liblog`. **Never package the link stubs**; Android provides those libraries at runtime. C++, static executables, CMake, and other platform libraries are outside this backend's scope.
- For [offline builds](../guides/offline-and-cache.md), put [cross-sysroot-android-20261223.tar.xz](https://github.com/messense/cargo-portable/releases/download/android-20261223/cross-sysroot-android-20261223.tar.xz) in `CARGO_PORTABLE_DATA` and run `prepare --offline`, or point `CARGO_PORTABLE_ANDROID_SYSROOT` at an unpacked directory. To build your own sysroot from source, see [Packaging and releases](../development/packaging-and-releases.md#portable-android-sysroot-and-audit-table).

#### RISC-V Android

`riscv64-linux-android` selects the portable backend automatically and rejects `CARGO_PORTABLE_ANDROID_BACKEND=ndk`. Use nightly Rust with `rust-src` and a Clang with RISC-V support (such as Clang 20):

```sh
rustup toolchain install nightly --component rust-src
export CLANG=clang-20
cargo +nightly portable build --audit --target riscv64-linux-android.35
```

Use the same nightly toolchain for `cargo +nightly portable cc`. The provisional ABI requires LP64D and `rv64gcv_zba_zbb_zbs`. Native execution has been tested under Linux user-mode QEMU with Bionic; Android devices, ART, and JNI calls are unverified.

### iOS static libraries

Pure Rust iOS static libraries can be built on Linux without Xcode or an Apple SDK. Set `crate-type = ["staticlib"]` under `[lib]` in `Cargo.toml` and build one target at a time, keeping device and simulator archives separate:

```sh
cargo portable build --lib --release --target aarch64-apple-ios.15.0
cargo portable build --lib --release --target aarch64-apple-ios-sim.15.0
cargo portable build --lib --release --target x86_64-apple-ios.15.0
```

- Output is `target/<triple>/release/lib<name>.a`. The version suffix overrides `IPHONEOS_DEPLOYMENT_TARGET`; otherwise the table default applies. Set the consuming app's minimum iOS version at least as high as the library's.
- Only `build` (`b`) supports iOS. If passing `--message-format`, use JSON so `cargo-portable` can locate and verify the archive.
- Native dependencies requiring Apple headers or `xcrun`, final linking, and [XCFramework packaging](https://developer.apple.com/documentation/xcode/creating-a-multi-platform-binary-framework-bundle) require Xcode and the matching iOS SDK. `fetch-macos-sdk` does not provide iOS SDKs.

### Other Apple static libraries

Mac Catalyst, tvOS, watchOS, and visionOS use the same `staticlib` workflow as iOS. Install the Rust target and build one target at a time:

```sh
cargo portable build --lib --release --audit --target x86_64-apple-ios-macabi.14.0
cargo portable build --lib --release --audit --target aarch64-apple-tvos.15.0
cargo portable build --lib --release --audit --target aarch64-apple-watchos.26.0
cargo portable build --lib --release --audit --target aarch64-apple-visionos-sim.2.0
```

Version suffixes override `IPHONEOS_DEPLOYMENT_TARGET` (Mac Catalyst), `TVOS_DEPLOYMENT_TARGET` (tvOS), `WATCHOS_DEPLOYMENT_TARGET` (watchOS), and `XROS_DEPLOYMENT_TARGET` (visionOS). The ARM64 watchOS device target starts at 26.0 and does not cover `arm64_32`. Only `build` and archive `audit` are supported; use Xcode for Apple headers, final linking, and runtime testing.

### Freestanding WebAssembly

For a `.wasm` module, set `crate-type = ["cdylib"]` under `[lib]` in `Cargo.toml`:

```sh
cargo portable build --target wasm32-unknown-unknown
cargo portable build --target wasm32v1-none
```

- `wasm32-unknown-unknown` includes `std` (without working OS facilities such as files or threads). `wasm32v1-none` targets WebAssembly 1.0 with `core` and `alloc` only (`#![no_std]` with your own panic handler and optional allocator).
- `cargo-portable` installs missing `rustup` targets and leaves linking to `rustc`. It supplies no C/C++ toolchain, libc, or WASI runtime. Build separately from other platforms; `--isolated` works, while `--native-prefix`, `--audit`, and `--runner` do not apply. Choose a WASI target if you need `wasi-libc` or `--runner wasmtime`.

### Dynamic musl targets

`riscv64gc-unknown-linux-musl`, `loongarch64-unknown-linux-musl`, and `powerpc64-unknown-linux-musl` link dynamically by default. Native C dependencies must match the target ABI (ILP32D on RV32GC, LP64D on RV64GC and LoongArch, big-endian ELFv2 on `powerpc64`).

- For [QEMU runs](../guides/building.md#running-cross-compiled-programs-and-tests), pass `--runtime` a matching musl root (Alpine provides `riscv64` and `loongarch64`; `powerpc64` needs a big-endian musl root with `/lib/ld-musl-powerpc64.so.1`).
- For static executables on targets with `rustup`'s self-contained musl, opt into static CRT linking (note that Rust skips `cdylib` output with `+crt-static`):

```sh
RUSTFLAGS='-C target-feature=+crt-static' cargo portable run --target powerpc64-unknown-linux-musl --runner qemu
```

### Sanitizer targets

For `x86_64-unknown-linux-gnumsan`, C and C++ wrappers pass `-fsanitize=memory` so MemorySanitizer tracks native writes into Rust buffers. Rebuild external native dependencies with MemorySanitizer as well to avoid false positives; `audit` cannot verify instrumentation coverage.

Rust's prebuilt sanitizer runtimes call `sysconf(_SC_SIGSTKSZ)` to size the alternate signal stack, which can abort before `main` on glibc older than 2.34. `audit --target` warns if you pin an older glibc on a sanitizer triple. If you must run on older glibc, pin the version explicitly and set `ASAN_OPTIONS=use_sigaltstack=0`, `MSAN_OPTIONS=use_sigaltstack=0`, or `TSAN_OPTIONS=use_sigaltstack=0`.

### OpenHarmony

Install Clang with the target backend even for pure Rust builds. The `ohos` header pack supplies public C headers, libc symbol lists, startup sources, and LLVM `libunwind` with no OpenHarmony SDK required:

```sh
rustup target add aarch64-unknown-linux-ohos
cargo portable build --target aarch64-unknown-linux-ohos
cargo portable cc --target aarch64-unknown-linux-ohos hello.c -o hello
```

Use the bare triple without an API suffix. Builds produce dynamic PIE executables and shared libraries (`cdylib`) targeting the platform libc without a minimum API guarantee. Static executables, C++, and framework libraries are out of scope. Run on a device or supply a real OpenHarmony loader via `--runner qemu --runtime <root>` (never deploy the generated `libc.so` stub).

### Haiku

Build with `cargo +nightly portable build --target x86_64-unknown-haiku` or `--target i686-unknown-haiku`. Pure Rust needs no Haiku downloads; C builds use Clang and the `haiku` header pack, linking `libroot` (including pthreads and math) by default. Pass `-lnetwork`, `-lbsd`, or `-lgnu` for supplemental API subsets. Static executables and C++ are unsupported. Run on Haiku or a full-system QEMU Haiku R1/beta6 image (Linux user-mode QEMU cannot run Haiku binaries).

### RISC-V FreeBSD

On `riscv64gc-unknown-freebsd`, `__clear_cache` cannot guarantee instruction-cache coherency across CPU migrations because `membarrier` only reaches CPUs currently running the process (and falls back to local `fence.i` if denied). JIT engines must pin executing threads to a CPU and execute `fence.i` on that CPU after publishing generated code.
