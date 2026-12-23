# Supported targets

Run `cargo portable targets` to list supported targets and check which Rust standard libraries are installed for your active toolchain. A dash in the Clang column means there is no C/C++ wrapper.

For freestanding WebAssembly, Fortanix SGX and Apple static libraries, `doctor` checks the Rust toolchain. These Rust-only targets have no native wrappers, so `env` and `doctor --project` do not apply.

## Target matrix

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu[.<glibc>]`, `aarch64-unknown-linux-gnu[.<glibc>]`, `{armv7,arm,thumbv7neon}-unknown-linux-gnueabihf[.<glibc>]`, `{armv7,arm,armv5te}-unknown-linux-gnueabi[.<glibc>]`, `{i686,i586}-unknown-linux-gnu[.<glibc>]`, `powerpc64le-unknown-linux-gnu[.<glibc>]`, `s390x-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. Links glibc dynamically. |
| `x86_64-unknown-linux-gnu{asan,msan,tsan}[.<glibc>]` | glibc 2.34 | Rust instruments the build and links its [sanitizer runtime](#sanitizer-targets). MemorySanitizer also instruments C and C++ compiled through the wrappers. |
| `powerpc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. C code uses the secure PLT, as Rust does. |
| `powerpc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Big-endian ELFv1. Supports glibc 2.17 to 2.44. Requires [mold on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild). |
| `powerpc64-unknown-linux-gnuelfv2` | glibc 2.17 | Big-endian ELFv2. [Source-built std](#targets-without-prebuilt-std). Requires an ELFv2 runtime such as ArchPOWER with `/lib64/ld64.so.2`. |
| `{armv4t,armeb}-unknown-linux-gnueabi` | glibc 2.17 | Source-built std. ARMv4T uses Linux kernel helpers. Big-endian ARM requires a BE8 soft-float runtime. |
| `{aarch64,i686,powerpc64,powerpc64le,x86_64}-oe-linux-gnu`, `armv7-oe-linux-gnueabihf`, `riscv64-oe-linux-gnu` | glibc 2.17 (RISC-V: 2.29) | OpenEmbedded/Yocto. Source-built std. Big-endian `powerpc64` uses ELFv1 and requires mold. |
| `{aarch64,x86_64}-vega-linux-gnu`, `armv7-vega-linux-gnueabihf` | glibc 2.35 | Vega OS. Source-built std. Even Rust-only builds need Clang and the Linux headers to build LLVM libunwind from `rust-src`. |
| `sparc-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | 32-bit SPARC V8+. [Source-built std](#targets-without-prebuilt-std). Supports glibc 2.17 to 2.44. Requires [GNU `ld` with `elf32_sparc` on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild). |
| `sparc64-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | SPARC V9. Supports glibc 2.17 to 2.44. Requires [mold on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild). |
| `x86_64-unknown-linux-gnux32` | glibc 2.17 | x86-64 instructions with 32-bit pointers. Requires an x32-enabled kernel and runtime. |
| `{aarch64_be,mips,mipsel}-unknown-linux-gnu`, `{mips64,mips64el}-unknown-linux-gnuabi64` | glibc 2.17 | [Source-built std](#targets-without-prebuilt-std). MIPS uses hard float, O32 or N64. |
| `{mipsisa32r6,mipsisa32r6el}-unknown-linux-gnu`, `{mipsisa64r6,mipsisa64r6el}-unknown-linux-gnuabi64` | glibc 2.23 | Source-built std. Use a Release 6 CPU and NaN-2008 runtime. |
| `riscv32gc-unknown-linux-gnu` | glibc 2.33 | Source-built std, RV32GC with ILP32D. |
| `riscv64gc-unknown-linux-gnu[.<glibc>]` | glibc 2.29 | Supports glibc 2.29 to 2.44. |
| `riscv64a23-unknown-linux-gnu[.<glibc>]` | glibc 2.39 | Supports glibc 2.39 to 2.44. Requires an [RVA23-capable CPU](https://doc.rust-lang.org/rustc/platform-support/riscv64a23-unknown-linux-gnu.html). For QEMU, use `QEMU_CPU=rva23u64` with a version that supports this profile. |
| `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.36 | Supports glibc 2.36 to 2.44. |
| `{x86_64,aarch64,i586,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv5te,armv7}-unknown-linux-musleabi`, `{arm,armv7}-unknown-linux-musleabihf` | Static musl | Static linking via rustup's self-contained musl; `cdylib` and `-C target-feature=-crt-static` binaries link dynamically. |
| `{aarch64_be,mips,mipsel,riscv32gc,s390x}-unknown-linux-musl`, `{mips64,mips64el}-unknown-linux-muslabi64`, `mips64-openwrt-linux-musl` | Dynamic musl | [Source-built std](#targets-without-prebuilt-std). MIPS32 and OpenWrt use soft float. The other MIPS64 targets use hard float. |
| `thumbv7neon-unknown-linux-musleabihf`, `powerpc-unknown-linux-musl`, `powerpc-unknown-linux-muslspe` | Dynamic musl | [Source-built std](#targets-without-prebuilt-std). Thumb needs ARMv7 hard float and NEON. PowerPC SPE needs an SPE runtime with `ld-musl-powerpc-sf.so.1`. |
| `{riscv64gc,loongarch64,powerpc64}-unknown-linux-musl` | Dynamic musl | Rust executables and `cdylib` link dynamically by default. Use `-C target-feature=+crt-static` for static executables. |
| `{aarch64,armv7,x86_64}-unknown-linux-ohos` | [OpenHarmony](#openharmony) | Dynamic Rust and C executables and shared libraries. Requires Clang. |
| `loongarch64-unknown-linux-ohos` | OpenHarmony | Experimental, link-only verified. Requires Clang and [source-built std](#targets-without-prebuilt-std). |
| `x86_64-apple-darwin[.<version>]` | macOS 10.12 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `aarch64-apple-darwin[.<version>]` | macOS 11.0 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `{aarch64,x86_64,i686}-linux-android.<minSdk>`, `{arm,armv7,thumbv7neon}-linux-androideabi.<minSdk>` | Explicit API required | [Rust and C JNI libraries and executables](#android-jni-libraries) with NDK r28+ or the experimental portable backend. |
| `riscv64-linux-android.<minSdk>` | API 35–37 | [Experimental Rust and C builds](#risc-v-android) with nightly Rust and the portable backend. |
| `universal2-apple-darwin[.<version>]` | macOS 11.0 | Builds both macOS targets and merges binaries, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. |
| `aarch64-apple-ios[.<version>]` | iOS 10.0 | ARM64 device, [Rust static libraries only](#ios-static-libraries). |
| `aarch64-apple-ios-sim[.<version>]` | iOS 14.0 | ARM64 simulator, [Rust static libraries only](#ios-static-libraries). |
| `x86_64-apple-ios[.<version>]` | iOS 10.0 | Intel simulator, [Rust static libraries only](#ios-static-libraries). |
| `{aarch64,x86_64}-apple-ios-macabi[.<version>]` | Mac Catalyst 14.0 (ARM64), 13.1 (Intel) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-tvos[-sim][.<version>]` | tvOS 10.0 (device), 14.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-watchos[-sim][.<version>]` | watchOS 26.0 (device), 7.0 (simulator) | [Rust static libraries only](#other-apple-static-libraries). |
| `aarch64-apple-visionos[-sim][.<version>]` | visionOS 1.0 | [Rust static libraries only](#other-apple-static-libraries). |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,i686,aarch64}-pc-windows-gnullvm` | MinGW | `i686-pc-windows-gnullvm` downloads the [LLVM-MinGW UCRT archive](../guides/offline-and-cache.md) once (84 MB). Other targets use `static.rust-lang.org`. `windows-gnu` raw-dylib imports (`windows-sys` 0.60+) use a built-in `dlltool`. |
| `{x86_64,aarch64,arm64ec,i686}-pc-windows-msvc` | MSVC SDK | Requires Microsoft's Visual C++ runtime and Windows SDK via `cargo portable fetch-msvc-sdk` or `CARGO_PORTABLE_MSVC_SDK`. See [Windows MSVC](../guides/windows-msvc.md). |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 | Supports FreeBSD 14 or later. |
| `{armv6,armv7,riscv64gc,powerpc,powerpc64,powerpc64le}-unknown-freebsd[.<release>]` | FreeBSD 14 | [Source-built std](#targets-without-prebuilt-std). Supports FreeBSD 14 or later. |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. |
| `{aarch64,aarch64_be,i586,i686,mipsel,powerpc,sparc64}-unknown-netbsd[.<release>]`, `{armv6,armv7}-unknown-netbsd-eabihf[.<release>]` | NetBSD 10.1 | [Source-built std](#targets-without-prebuilt-std). Supports NetBSD 10.1 or later. `sparc64` requires [mold on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild). |
| `riscv64gc-unknown-netbsd[.<release>]` | NetBSD 11.0 | Source-built std. Supports NetBSD 11.0 or later. |
| `x86_64-unknown-dragonfly` | DragonFly BSD 6.4.2 | Rust and C, dynamically linked. Requires [source-built std](#targets-without-prebuilt-std), Clang and the `dragonfly` pack even for Rust-only builds. No C++. |
| `{x86_64,i686,aarch64,powerpc,powerpc64,riscv64gc,sparc64}-unknown-openbsd[.<release>]` | OpenBSD 8.0 | [Source-built std](#targets-without-prebuilt-std). Supports OpenBSD 7.8 or later, but the current standard library needs 8.0. `sparc64` requires [mold on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild). |
| `x86_64-unknown-hurd-gnu`, `i686-unknown-hurd-gnu` | GNU/Hurd glibc 2.41 | Rust requires nightly with `rust-src`. C includes Mach and Hurd RPC headers. Dynamic linking only, no C++. Run in a Hurd guest, not Linux user-mode QEMU. |
| `{x86_64,i686}-unknown-haiku` | Haiku R1/beta6 | [Source-built std](#targets-without-prebuilt-std). Dynamic Rust and C links only. `i686` uses the modern `x86` libraries on `x86_gcc2h`, not the legacy GCC 2 ABI. No SDK required. C++ is unsupported. |
| `x86_64-unknown-illumos` | illumos sysroot 20210501 | Links against the libraries of the illumos sysroot Rust's own illumos builds use. C only: libc++ does not support illumos. |
| `aarch64-unknown-illumos` | OmniOS Braich 151059 | [Source-built std](#targets-without-prebuilt-std). Dynamic Rust and C executables use source-derived stubs and ARM64 headers. No external SDK or sysroot required. No C++. The experimental ARM64 ABI may change. |
| `x86_64-pc-solaris` | Solaris 11.4 | Uses illumos libraries and headers. C functions illumos added after the fork may be missing at run time. No C++. |
| `sparcv9-sun-solaris` | Solaris 11.4 | Big-endian SPARC V9. Uses the same illumos base with SPARC headers and libc symbols. Requires [mold on `PATH`](../guides/building.md#faster-linking-with-mold-or-wild) and a SPARC-capable Clang for C. No C++. [Tested on OpenIndiana under QEMU](../guides/openindiana.md) with guest workarounds. Oracle Solaris execution is unverified. |
| `x86_64-fortanix-unknown-sgx` | Fortanix SGX | Rust `build` only, one target at a time, without `--audit`, `--isolated` or `--native-prefix`. Convert the resulting ELF with `ftxsgx-elf2sgxs` before [running an enclave](https://doc.rust-lang.org/rustc/platform-support/x86_64-fortanix-unknown-sgx.html). |
| `wasm32-unknown-unknown`, `wasm32v1-none` | [Freestanding WebAssembly](#freestanding-webassembly) | Rust only. `wasm32v1-none` requires `#![no_std]`. |
| `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, `wasm32-wasip1-threads` | WASI | WASIp2 and WASIp3 commands are components. C++ uses `-fno-exceptions` and enables POSIX threads only for `wasip1-threads`. For WASIp3 C/C++ dependencies, use a compiler with cooperative threading support, such as Clang 23. Older Apple Clang lacks the `wasm32` target; use Homebrew LLVM or `zig` on macOS. |

On RISC-V FreeBSD, `__clear_cache` cannot guarantee safe execution after CPU
migration. Even a successful `membarrier` reaches only CPUs currently running
the process. If the kernel denies it, only the calling CPU runs `fence.i`.
JITs must pin each executing thread to a CPU and run `fence.i` there after
publishing new code and before executing it. Keep the affinity while using it.

## Freestanding WebAssembly

For a `.wasm` module, set `crate-type = ["cdylib"]` under `[lib]` in `Cargo.toml`.

```sh
cargo portable build --target wasm32-unknown-unknown
cargo portable build --target wasm32v1-none
```

`wasm32-unknown-unknown` includes Rust's `std`, but OS facilities such as files and threads generally won't work. `wasm32v1-none` targets WebAssembly 1.0 with `core` and `alloc` only. Use `#![no_std]`, supply a panic handler for the final module and provide an allocator if you allocate.

Cargo-portable installs missing rustup packages and leaves linking to rustc. Your host must supply any imports your code declares. Neither target uses WASI or Emscripten. Cargo-portable supplies no C/C++ toolchain, headers, libc or C++ runtime for these targets. Dependencies that compile native code need their own compatible tools and libraries.

Build these targets separately from other platforms. `--isolated` works, but `--native-prefix`, `--audit` and the built-in runners don't apply. For wasi-libc and `--runner wasmtime`, choose a WASI target instead.

## Targets without prebuilt std

If rustup distributes the target for your toolchain, cargo-portable uses the installed library or runs `rustup target add` for that toolchain. A failed installation never triggers a source build. For a supported target that rustc recognizes but rustup doesn't distribute, use nightly with its matching `rust-src`:

```sh
rustup toolchain install nightly --component rust-src
cargo +nightly portable doctor --target mips64-openwrt-linux-musl
cargo +nightly portable build --target mips64-openwrt-linux-musl
```

`doctor` checks prerequisites without building. On first use, cargo-portable runs Cargo's `-Zbuild-std` in a private workspace and caches the Rust libraries by compiler and target. It leaves rustup's installation unchanged. The initial build needs access to Cargo dependencies and a host linker for their build scripts.

For these musl targets, install Clang or Zig even for pure Rust projects. cargo-portable downloads and verifies musl 1.2.5, builds its startup files and generates link stubs. Deploy with the matching musl loader and `libgcc_s.so.1`. These targets lack rustup's static unwinder, so use dynamic linking. For MIPS Release 6 under QEMU, set `QEMU_CPU=mips32r6-generic` or `QEMU_CPU=I6400` for 32 or 64 bits respectively.

## Haiku

Use `cargo +nightly portable build --target x86_64-unknown-haiku` or `--target i686-unknown-haiku`. Pure Rust needs no Haiku downloads. For C, the wrapper uses Clang and the `haiku` header pack. It links `libroot` by default, including pthreads and math. Add `-lnetwork` for sockets, `-lbsd` for BSD extensions or `-lgnu` for GNU extensions. These supplemental stubs cover a subset of Haiku's APIs. C++ and static executables are unsupported.

Run the result on Haiku itself or boot the matching R1/beta6 anyboot image in full-system QEMU. Linux user-mode QEMU cannot run Haiku executables.

## Sanitizer targets

For `gnumsan`, the C and C++ wrappers pass `-fsanitize=memory` so MemorySanitizer can track writes from native code into Rust buffers. Rebuild any external native dependencies with MemorySanitizer too. Uninstrumented libraries can trigger false reports of uninitialized memory. A successful `audit` checks deployment requirements and cannot verify instrumentation coverage.

Rust's prebuilt sanitizer runtimes call `sysconf(_SC_SIGSTKSZ)` to size the alternate signal stack. On glibc older than 2.34 this can abort the program before `main`. The `min glibc` value from `audit` measures symbol versions and cannot detect this dependency. Use the sanitizer triple with `audit --target` to get a warning for an older pin.

If you must test an older system, explicitly pin its glibc version and set `ASAN_OPTIONS=use_sigaltstack=0`, `MSAN_OPTIONS=use_sigaltstack=0` or `TSAN_OPTIONS=use_sigaltstack=0` when running the binary. This disables the alternate signal stack and can impair stack overflow diagnostics.

## OpenHarmony

Install Clang with the target backend even for pure Rust. The `ohos` header pack supplies OpenHarmony's public C headers, libc symbol lists and the sources for startup code and LLVM libunwind. Builds need no OpenHarmony SDK, external sysroot or device image.

```sh
rustup target add aarch64-unknown-linux-ohos
cargo portable build --target aarch64-unknown-linux-ohos
cargo portable cc --target aarch64-unknown-linux-ohos hello.c -o hello
```

Use the bare triple without an API suffix. The linker supports position-independent executables and shared libraries, including `cdylib`. It targets the platform libc, without a minimum API guarantee. Static executables, C++ and other OpenHarmony framework libraries are outside this scope.

Run on a matching device or supply a real OpenHarmony loader with `--runner qemu --runtime <root>`. Never deploy the generated `libc.so` stub. Rust and C probes ran with API 26 loaders on AArch64, x86-64 and ARMv7, and with an API 20 loader on ARMv7. ARMv7 needed a guest kernel because QEMU user mode hung during startup. LoongArch64 has only been linked and audited.

## Dynamic musl targets

Rust and native C dependencies use ILP32D on RV32GC, LP64D on RV64GC and LoongArch, and big-endian ELFv2 on `powerpc64`. Use matching native libraries. Neither little-endian `powerpc64le` nor big-endian ELFv1 objects are compatible with `powerpc64-unknown-linux-musl`.

For [QEMU runs](../guides/building.md), pass `--runtime` a real musl root. Alpine's `riscv64` and `loongarch64` roots supply the corresponding loaders. Alpine only ships little-endian PowerPC64. For `qemu-ppc64`, use a big-endian musl root containing `/lib/ld-musl-powerpc64.so.1`. Upstream musl resolves the `libc.musl-ppc64.so.1` dependency to the loader itself, so no separate file with that name is needed.

For a target with rustup's self-contained musl, skip the runtime by linking statically:

```sh
RUSTFLAGS='-C target-feature=+crt-static' cargo portable run --target powerpc64-unknown-linux-musl --runner qemu
```

Rust skips `cdylib` output with `+crt-static`. Leave the default in place when building shared libraries.

## Version suffixes

These targets accept version suffixes:

- Android: `<triple>.<minSdk>` (required, for example `aarch64-linux-android.24`).
- Linux glibc: `<triple>.<major>.<minor>` (for example `aarch64-unknown-linux-gnu.2.17`).
- Apple targets: `<triple>.<major>.<minor>` or `<triple>.<major>.<minor>.<patch>` (for example `aarch64-apple-darwin.13.0`).
- FreeBSD, NetBSD and OpenBSD: `<triple>.<major>` or `<triple>.<major>.<minor>` (for example `x86_64-unknown-freebsd.15`, `x86_64-unknown-netbsd.10.1`, `x86_64-unknown-openbsd.7.8`).

If you prefer to install the target with `rustup target add`, pass the plain Rust triple without a version suffix.

## Android JNI libraries

Install the [Android NDK](https://developer.android.com/ndk/downloads) r28 or newer and point `ANDROID_NDK_HOME` at its root. Set `crate-type = ["cdylib"]` under `[lib]` in `Cargo.toml`. For example, to build an ARM64 library for an app with `minSdk = 24`:

```sh
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
cargo portable doctor --target aarch64-linux-android.24
cargo portable build --release --target aarch64-linux-android.24
```

The library lands in `target/aarch64-linux-android/release/`. Use `--isolated` to retain builds for different API levels. The suffix selects the minimum API for both native C compilation through `cc-rs` and linking. Use your app's `minSdk`, not its `targetSdk`. It must be at least 21 and within the installed NDK's platform range. Direct imports of newer symbols fail at link time.

`arm-linux-androideabi` and `thumbv7neon-linux-androideabi` use the same NDK libraries as `armv7-linux-androideabi`, and their C code builds for ARMv7, which every Android device at API 21 or later supports. `thumbv7neon-linux-androideabi` also enables NEON. Libraries for all three go in `jniLibs/armeabi-v7a/`.

`cargo-portable` uses the NDK's Clang, archiver, headers and runtime in place. It does not download or redistribute the NDK. The [JNI fixture](https://github.com/messense/cargo-portable/tree/main/tests/fixtures/android) shows how to call C from Rust and link `liblog`. Android support covers Rust and C shared libraries and executables. C++ runtime selection, CMake integration and app packaging are outside this scope.

NDK r28 and newer align 64-bit ELF load segments for [16 KB pages](https://developer.android.com/guide/practices/page-sizes) by default. Check the other native libraries, APK alignment and runtime page-size assumptions separately.

### Experimental Android builds without an NDK

On Linux, select the portable backend to build without an installed NDK. The first build downloads a single SHA-256-verified sysroot for all five ABIs and their supported API levels. `doctor` reports whether the pack is available without downloading it. Use `prepare` to populate the cache ahead of time.

```sh
rustup target add aarch64-linux-android
export CARGO_PORTABLE_ANDROID_BACKEND=portable
cargo portable doctor --target aarch64-linux-android.21
cargo portable prepare --target aarch64-linux-android.21
cargo portable build --release --target aarch64-linux-android.21
```

The default backend (`ndk`) still uses `ANDROID_NDK_HOME`. Neither backend falls back to the other. For C dependencies, use bundled Clang or set `CLANG` to a system Clang.

For [offline builds](../guides/offline-and-cache.md), put [cross-sysroot-android-20261223.tar.xz](https://github.com/messense/cargo-portable/releases/download/android-20261223/cross-sysroot-android-20261223.tar.xz) in `CARGO_PORTABLE_DATA` and run `prepare --offline`. To use your own unpacked sysroot instead, set `CARGO_PORTABLE_ANDROID_SYSROOT` to its absolute path. From the repository root you can build one with `rustup component add llvm-tools` and `CLANG=clang-20 bash scripts/build-android-sysroot.sh /path/to/new-directory`. Use a new directory when rebuilding so Cargo notices the change.

The portable backend links Rust and C JNI shared libraries and executables for ARM, ARM64, x86 and x86-64 at API levels 21–37 and RISC-V 64 at API levels 35–37. This range describes symbol map coverage, not device testing. It includes Bionic headers, JNI, Android logging, startup objects, static LLVM libunwind and link stubs for `libc`, `libm`, `libdl` and `liblog`. **Never package the stubs.** Android supplies those libraries at runtime. Package only your own output and any required third-party dependencies. C++, static executables, CMake and other Android platform libraries are outside this first version.

### RISC-V Android

`riscv64-linux-android` uses the portable backend automatically and rejects `CARGO_PORTABLE_ANDROID_BACKEND=ndk`. The first build downloads the verified pack built from pinned AOSP and LLVM sources. No separate SDK or NDK is required. Use a Clang with RISC-V support, such as Clang 20.

From the repository root, with the updated `cargo-portable` on `PATH`:

```sh
rustup toolchain install nightly --component rust-src
export CLANG=clang-20
cargo +nightly portable build --audit --target riscv64-linux-android.35 \
  --manifest-path tests/fixtures/android/Cargo.toml
```

Rust does not distribute `rust-std` for this target. The first build compiles and caches it from `rust-src`. Use the same nightly for `cargo +nightly portable cc` when linking standalone C programs.

The provisional ABI requires LP64D and `rv64gcv_zba_zbb_zbs`. API 35 C and threaded Rust executables have run with Bionic under Linux user-mode QEMU. This checks native execution only. Android device behavior, ART and JNI calls remain unverified.

## iOS static libraries

You can build a Rust library on Linux without Xcode or an Apple SDK. Set the crate type in `Cargo.toml`:

```toml
[lib]
crate-type = ["staticlib"]
```

Build one target at a time. Keep device and simulator archives separate, even when both use ARM64.

```sh
cargo portable build --lib --release --target aarch64-apple-ios.15.0
cargo portable build --lib --release --target aarch64-apple-ios-sim.15.0
cargo portable build --lib --release --target x86_64-apple-ios.15.0
```

Use `target/<triple>/release/lib<name>.a` for the matching device or simulator. The version suffix overrides `IPHONEOS_DEPLOYMENT_TARGET`; otherwise the defaults in the table apply. Set the consuming app's minimum version at least as high as the library's. Cargo-portable checks the archive members' architecture, platform, and deployment versions. Use `--isolated` to keep outputs for multiple versions. If passing `--message-format`, use JSON so cargo-portable can find the archives.

Only `build` (`b`) supports iOS. Native dependencies that use Apple headers or `xcrun` may need the matching Xcode SDK even for a static library. Link binaries, dynamic libraries, and required frameworks such as CoreFoundation in Xcode. The macOS stubs and `fetch-macos-sdk` do not provide iOS SDKs. Cargo-portable does not package XCFrameworks; see [Apple's XCFramework instructions](https://developer.apple.com/documentation/xcode/creating-a-multi-platform-binary-framework-bundle) to package the archives with your C headers.

## Other Apple static libraries

Use the same `staticlib` crate type as for iOS. Install the exact Rust target with `rustup target add <triple>`, then build one target at a time:

```sh
cargo portable build --lib --release --audit --target x86_64-apple-ios-macabi.14.0
cargo portable build --lib --release --audit --target aarch64-apple-tvos.15.0
cargo portable build --lib --release --audit --target aarch64-apple-watchos.26.0
cargo portable build --lib --release --audit --target aarch64-apple-visionos-sim.2.0
```

A version suffix takes precedence over `IPHONEOS_DEPLOYMENT_TARGET` for Mac Catalyst, `TVOS_DEPLOYMENT_TARGET` for tvOS, `WATCHOS_DEPLOYMENT_TARGET` for watchOS and `XROS_DEPLOYMENT_TARGET` for visionOS. Without either setting, the defaults in the table apply. The ARM64 watchOS device target starts at 26.0. It does not cover older `arm64_32` watches.

Pure Rust archives can be built on Linux without an Apple SDK. Keep device, simulator and Catalyst outputs separate. These targets support `build` and archive `audit` only. Use Xcode and the matching SDK for native dependencies that need Apple headers, final linking and runtime testing.
