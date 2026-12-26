---
icon: lucide/cpu
---

# Compilers, hosts, and C++ runtimes

Reference for supported host platforms, bundled Clang availability, compiler discovery order, C++ standard library selection, and target linker or Windows build tool requirements.

## Supported host platforms

Prebuilt [GitHub release archives](https://github.com/messense/cargo-portable/releases) are published for these hosts. The targets you cross-compile to are independent of the host.

| Host | Architectures | Host baseline and notes |
| --- | --- | --- |
| Linux (glibc) | `x86_64`, `i686`, `aarch64`, `armv7` (hard float), `arm` (soft and hard float), `loongarch64`, `powerpc64le`, `riscv64gc`, `s390x` | Requires glibc 2.17 or later, except `riscv64gc` (2.29) and `loongarch64` (2.36). |
| Linux (static musl) | `x86_64`, `i686`, `aarch64`, `armv7` and `arm` (hard float), `loongarch64`, `powerpc64`, `powerpc64le`, `riscv64gc` | Static binaries. Omit bundled Clang. |
| macOS | `x86_64`, `aarch64` | Universal or per-arch host binaries. |
| Windows (MSVC) | `x86_64`, `i686`, `aarch64` | Shell/PowerShell and MSI installers available. |

## Bundled Clang and embedded headers

GitHub release archives unpack bundled assets into the managed cache on first use. Source builds (including `cargo install`) omit both bundled Clang and embedded header packs unless built with optional Cargo features.

| Host release | Bundled Clang | Embedded C header packs |
| --- | --- | --- |
| GNU/Linux (`x86_64`, `aarch64`) | Clang 23, dynamically linked against the active `rustc` toolchain's shared LLVM 23.1 library (Rust 1.99 and 1.100; check `rustc -vV`) | Linux (glibc, musl, Linux UAPI) and macOS |
| macOS (`x86_64`, `aarch64`) | Clang 23, dynamically linked against the active `rustc` toolchain's shared LLVM 23.1 library (Rust 1.99 and 1.100) | Linux (glibc, musl, Linux UAPI) and macOS |
| Windows MSVC (`x86_64`, `aarch64`) | Standalone Clang 22 with LLVM linked in | Linux (glibc, musl, Linux UAPI) and macOS |
| Other release hosts (Linux musl, Windows `i686`, other Linux architectures) | None (install system Clang or Zig for C/C++) | Linux (glibc, musl, Linux UAPI) and macOS |
| Source builds (`cargo install`) | None by default (`embedded-clang` feature) | None by default (`embedded-headers` feature); all packs download on demand |

If the shared LLVM library on GNU/Linux or macOS is missing or incompatible with bundled Clang, builds warn and fall back to system Clang or Zig. Explicit `CARGO_PORTABLE_DATA` and `CARGO_PORTABLE_DATA_URL` settings take precedence over embedded header packs.

## Compiler discovery order

`cargo-portable` searches for a C and C++ compiler in this order:

1. `CLANG` environment variable (a single executable name or path to `clang`, or to `zig` run as `zig clang`; relative paths resolve from the working directory). If `CLANG` fails `--version`, setup fails even for pure Rust projects.
2. Bundled Clang, when present and compatible with the active Rust toolchain.
3. Newest versioned `clang-NN` on `PATH`.
4. `clang` on `PATH`.
5. `zig` on `PATH`.
6. The `ziglang` Python package (`pip install ziglang`).

The default Android `ndk` backend ignores this search order and always uses the NDK's Clang.

## C++ standard library selection

| Target family | Default C++ runtime | Compiler requirement / version mapping |
| --- | --- | --- |
| Linux, macOS, FreeBSD, NetBSD, OpenBSD, Windows MinGW, WASI | Bundled `libc++` and `libc++abi` (compiled and cached once per target and compiler version) | Clang 16 to 19 or Apple Clang 15 to 16 selects `libc++` 18. Clang 20 or newer or Apple Clang 17 or newer selects `libc++` 22. Zig uses its bundled Clang version. |
| GNU/Linux with `CARGO_PORTABLE_GXX` or `-stdlib=libstdc++` | Static `libstdc++.a` and headers from the selected `g++` | Clang compiles the code. Do not mix `-lc++` or `-lc++abi`. The `libstdc++.a` archive must target your glibc baseline or older. |
| Windows MSVC (`*-pc-windows-msvc`) | Microsoft STL from fetched MSVC SDK | Visual C++ runtime `14.51` (default) supports Clang 20 and newer. Runtime `14.52` and later require Clang 22. |
| Android | NDK libc++ or static bundled libc++ with `portable` | [Android backend and runtime selection](targets.md#android-jni-libraries) |
| OpenHarmony | Static bundled libc++ and libc++abi | Same Clang version mapping as Linux. |
| illumos, Solaris, DragonFly BSD, GNU/Hurd, Haiku | Not supported | C and Rust only. |

## Linkers by target

Most targets link with `rust-lld` by default.

### Optional fast linkers on Linux

| Linker | Supported Linux targets | Restrictions |
| --- | --- | --- |
| `mold` | All Linux targets except PowerPC profile runtime replacement | Does not link LLVM bitcode (`-Clinker-plugin-lto` requires `rust-lld`). |
| `wild` | `x86_64`, `aarch64`, `riscv64gc`, `loongarch64` | Does not link LLVM bitcode (`-Clinker-plugin-lto` requires `rust-lld`). |

Flags accepted in `rustflags` or linker arguments: `-fuse-ld=mold`, `-fuse-ld=wild`, `-fuse-ld=/path/to/linker`, and Clang's `--ld-path=/path/to/linker` (`--ld-path=` takes precedence over `-fuse-ld=`). Unsupported linker requests fall back to `rust-lld` with a note.

### Optional linker for macOS

`aarch64-apple-darwin` and `x86_64-apple-darwin` support mold's beta Mach-O linker. `-fuse-ld=mold` selects `ld64.mold` from mold 3.1.0 or newer on the host's `PATH`. An explicit path to `mold` selects `ld64.mold` in the same directory. A missing or incompatible driver fails the link. Linker-plugin LTO requests fall back to `rust-lld` with a note.

### Optional linker for Windows MSVC

`x86_64-pc-windows-msvc` supports the beta PE/COFF driver from mold 3.1.0 or newer. `-fuse-ld=mold` selects `mold-link` (`mold-link.exe` on Windows) on the host's `PATH`. `--ld-path=` takes precedence over `-fuse-ld=`. A path to `mold` selects `mold-link` in the same directory. A missing or incompatible driver fails the link.

The MSVC SDK remains required. `i686`, `aarch64`, `arm64ec` and MinGW targets fall back to `rust-lld` with a note. `rust-lld` remains the default and supports linker-plugin LTO without a separate LLVM library.

### Targets requiring external linkers

These targets lack `rust-lld` support and require an external linker on `PATH`:

| Required linker | Targets | Version and compatibility notes |
| --- | --- | --- |
| `mold` on `PATH` | `powerpc64-unknown-linux-gnu`, `powerpc64-oe-linux-gnu`, `sparc64-unknown-linux-gnu`, `sparc64-unknown-netbsd`, `sparc64-unknown-openbsd`, `sparcv9-sun-solaris` | Cross-language LTO is unavailable. For SPARC64 C/C++ builds, use `mold` 2.41.0 or newer (older versions such as 2.30.0 can reject `R_SPARC_UA64` relocations). |
| GNU `ld` with `elf32_sparc` on `PATH` | `sparc-unknown-linux-gnu` | Accepts `sparc-linux-gnu-ld`, `sparc64-linux-gnu-ld` (for example from `binutils-sparc64-linux-gnu`), or multiarch `ld.bfd`. `--ld-path=/path/to/ld` overrides the final linker; sysroot generation still requires a compatible linker on `PATH`. |

## Windows MSVC auxiliary tools

| Task | Tool lookup / override |
| --- | --- |
| Embedding application manifests (`/manifestinput`) | `rust-lld` uses `mt.exe` or an alias to `llvm-mt`. `mold-link` requires `llvm-mt`. Both accept versioned `llvm-mt-NN` installations. |
| Compiling `.rc` resource files in CMake builds | `llvm-rc`, `llvm-rc-NN`, or `rc` on `PATH`. Override with `CMAKE_RC_COMPILER` or `RC`. |
| Assembling `.asm` files in `cc-rs` | Set `CC_MASM_ASM_<target>` to `llvm-ml` (for example `llvm-ml-20`), because `ml64.exe` is unavailable on non-Windows hosts. |
| CMake generator | `cmake-rs` uses Ninja and may require both `llvm-mt` and `llvm-rc` during compiler checks. |
