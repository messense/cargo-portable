---
icon: lucide/file-code
---

# Cross-compile standalone C and C++ projects

Use `cargo portable cc` and `cargo portable c++` from a shell, Make, or CMake. You need no `Cargo.toml` or Rust source. If your build uses `zig cc`, check the [supported short target names and CPU flags](../reference/cli.md#cargo-portable-cc-and-cargo-portable-c) before switching. The [standalone linker](../reference/cli.md#cargo-portable-ld) accepts the same short target names. Cargo builds still use [Rust triples](../reference/targets.md).

## Choose the target and compiler

[Install cargo-portable](../getting-started/installation.md) and a host Rust toolchain through `rustup`. The examples use a POSIX shell and target ARM64 Linux with glibc 2.17. Choose the oldest glibc you need to support. Append that version to the triple for `cargo-portable` only. For a static Linux executable, choose a target such as `aarch64-unknown-linux-musl` instead. The glibc sysroot has no static `libc.a`.

Check the host compiler and target before building:

```sh
rustc -vV
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

On GNU/Linux and macOS, [bundled Clang](../reference/compilers.md#bundled-clang-and-embedded-headers) needs a matching shared LLVM library from the active host Rust toolchain. Check the LLVM version in `rustc -vV`. If the bundle is incompatible or absent, as with a default `cargo install`, install Clang with the target backend or use Zig. Set `CLANG` to the executable path to override discovery. The C++ example needs Clang 16 or newer, Apple Clang 15 or newer, or a compatible Zig.

## Compile and link two executables

In an empty directory, create a C program and build it in one command:

```sh
cat > hello.c <<'EOF'
#include <stdio.h>
int main(void) {
    puts("Hello from C");
    return 0;
}
EOF
cargo portable cc --target aarch64-unknown-linux-gnu.2.17 -O2 hello.c -o hello-c
```

For C++, compile to an object first. Use `c++` for the final link too, even when all inputs are object files, so the driver includes the C++ runtime.

```sh
cat > hello.cpp <<'EOF'
#include <iostream>
int main() {
    std::cout << "Hello from C++\n";
}
EOF
cargo portable c++ --target aarch64-unknown-linux-gnu.2.17 -std=c++17 -c hello.cpp -o hello.o
cargo portable c++ --target aarch64-unknown-linux-gnu.2.17 hello.o -o hello-cxx
```

## Prepare only the tools you need

Direct `-c`, `-S`, and `-E` commands need a compiler and target headers. They skip the linker sysroot and don't need the target's Rust standard library (`rust-std`). Linking uses the host Rust toolchain and usually its `rust-lld` linker.

- For direct macOS, Windows MSVC, Android NDK and [iOS](#compile-c-and-c-for-ios) links, skip `rustup target add`. The SDK or built-in stubs supply the link inputs. [Static Hexagon C links](#build-a-static-hexagon-linux-executable) build their own runtime instead.
- Freestanding WebAssembly links use the host `rust-lld` without target `rust-std` or a default C or C++ runtime.
- To combine sources or objects on ELF, WASI, or portable Android targets without installing `rust-std`, use `-r` without libraries or linker scripts. Portable Android still needs its headers for source files. If you link libraries during a partial link, pass `-L` for their directories, especially on musl and portable Android.
- For a WASI program that supplies its own startup code and runtime, use `-nostdlib` without library requests or linker scripts to skip `rust-std`.
- For other direct links, including the Linux examples and portable Android, `cargo-portable` prepares the Rust target for startup code or runtime libraries. It installs missing published targets automatically. To install the example target yourself, run `rustup target add aarch64-unknown-linux-gnu` without `.2.17`. [Targets without prebuilt std](../reference/targets.md#targets-without-prebuilt-std) require nightly Rust and `rust-src`.
- `cargo portable env` and `cargo portable prepare` also support Rust builds. They prepare the Rust target even when you only use the generated tools for C or C++.

On x86-64, standalone C and C++ drivers also support [glibc 2.12 through 2.16 and FreeBSD 13](../reference/targets.md#standard-targets). Use the version suffix on the direct compiler command, for example `--target=x86_64-linux-gnu.2.13` or `--target=x86_64-unknown-freebsd.13`. Rust builds still require glibc 2.17 or FreeBSD 14 or later.

The first build can download header packs and build `libc++` and `libc++abi` in the cache. To [prepare for offline use](offline-and-cache.md) before compiling or linking prebuilt objects, run this online with the same compiler:

```sh
cargo portable prepare --target aarch64-unknown-linux-gnu.2.17 --cxx --compiler-rt
```

## Check the binaries before deployment

Check both binaries without running them:

```sh
cargo portable audit --target aarch64-unknown-linux-gnu.2.17 hello-c hello-cxx
```

Look for `architecture: aarch64` and `min glibc: 2.17`. The generated stubs only serve the linker. Run the binaries on an ARM64 Linux system with the loader and libraries listed by `audit`, or use QEMU with a matching runtime filesystem. Test on your oldest supported system, especially if you link [prebuilt target libraries](c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix).

## Configure an Autoconf project

If your project accepts compiler commands with arguments, replace `zig cc` and `zig c++` in `CC` and `CXX`. Give `configure` the unversioned host name and keep the glibc floor on both compiler commands:

```sh
CC='cargo-portable cc -target aarch64-linux-gnu.2.17' \
CXX='cargo-portable c++ -target aarch64-linux-gnu.2.17' \
./configure --host=aarch64-linux-gnu
```

## Use a single compiler executable

If a build system expects one path in `CC` or `CXX`, link directly to the installed `cargo-portable` binary.

!!! warning
    Keep target-prefixed links in a dedicated directory like `tools/`. In a directory named `bin/`, they treat `../config` as a generated wrapper configuration if it exists. For example, avoid `~/.cargo/bin` if you have a legacy `~/.cargo/config` file.

For example, from the directory containing `hello.c` and `hello.cpp`:

```sh
mkdir tools
driver=$(command -v cargo-portable)
ln -s "$driver" tools/aarch64-linux-gnu.2.17-cc
ln -s "$driver" tools/aarch64-linux-gnu.2.17-c++
export CC="$PWD/tools/aarch64-linux-gnu.2.17-cc"
export CXX="$PWD/tools/aarch64-linux-gnu.2.17-c++"
"$CC" hello.c -o hello-c
"$CXX" hello.cpp -o hello-cxx
```

Use an absolute path for `driver`. On Windows, copy `cargo-portable.exe` under the same names with `.exe` appended. The prefix acts like `--target`, so a conflicting target or ABI floor is an error. The suffixes `-gcc` and `-clang` also select the C driver. The suffixes `-g++` and `-clang++` select C++.

Use the same prefix for `ar`, `ranlib` and `nm`. For example, `x86_64-windows-gnu-ar` writes GNU indexes for MinGW, while `x86_64-windows-msvc-ar` writes COFF indexes. The generic `portable-ar` defaults to GNU indexes for Windows objects. Pass `--format=coff` for MSVC and specify `--format` for new empty archives.

For a reusable compiler that takes `-target` at invocation time, name the links `portable-cc` and `portable-c++`. Without a target they use the host default. These links need no `cargo portable env` step, but the [usual compiler and link requirements](#prepare-only-the-tools-you-need) still apply.

## Create a static library

Archive the C++ object from the earlier example, inspect the member list, then link the archive with the same target and glibc floor:

```sh
cargo-portable ar rcs libhello.a hello.o
cargo-portable ar t libhello.a
cargo-portable c++ -target aarch64-linux-gnu.2.17 libhello.a -o hello-from-archive
```

`ar rcs` already builds the symbol index. If your build runs a separate indexing step, use `cargo-portable ranlib libhello.a`. For Windows objects, [choose the archive format](../reference/cli.md#cargo-portable-ar-and-cargo-portable-ranlib) explicitly.

## Build with Make

If the Makefile accepts commands with arguments, set all four tools for this build:

```sh
make CC='cargo-portable cc -target aarch64-linux-gnu.2.17' \
     CXX='cargo-portable c++ -target aarch64-linux-gnu.2.17' \
     AR='cargo-portable ar' RANLIB='cargo-portable ranlib'
```

If the Makefile requires one executable path per tool, use the wrappers from [`cargo portable env`](../reference/cli.md#cargo-portable-env). The variable names use the plain triple with underscores. The wrappers already include the glibc floor. Keep the settings local to the target build so host tools still use the host compiler.

```sh
(
  vars=$(cargo portable env --target aarch64-unknown-linux-gnu.2.17) || exit 1
  eval "$vars" || exit 1
  make CC="$CC_aarch64_unknown_linux_gnu" CXX="$CXX_aarch64_unknown_linux_gnu" \
       AR="$AR_aarch64_unknown_linux_gnu" RANLIB="$RANLIB_aarch64_unknown_linux_gnu"
)
```

## Configure CMake

For the two examples above, save this as `CMakeLists.txt` alongside the sources:

```cmake
cmake_minimum_required(VERSION 3.16)
project(hello LANGUAGES C CXX)
add_executable(hello-c hello.c)
add_executable(hello-cxx hello.cpp)
target_compile_features(hello-cxx PRIVATE cxx_std_17)
```

Pass the generated toolchain file on the first configure. Use a fresh build directory when you change targets, ABI floors, or compilers. CMake caches the compiler paths.

```sh
(
  vars=$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --cmake) || exit 1
  eval "$vars" || exit 1
  cmake -S . -B build-arm64 \
    -DCMAKE_TOOLCHAIN_FILE="$CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu" || exit 1
  cmake --build build-arm64
)
```

## Configure Meson

Check [which targets support `--meson`](../reference/cli.md#cargo-portable-env). Put Meson and Ninja on `PATH`. From the directory that contains `meson.build`, pass the generated cross file to `meson setup`. Use a fresh build directory when you change targets or ABI floors.

```sh
(
  vars=$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --meson) || exit 1
  eval "$vars" || exit 1
  meson setup build-arm64 --cross-file "$MESON_CROSS_FILE_aarch64_unknown_linux_gnu" || exit 1
  meson compile -C build-arm64
)
```

Add `--native-prefix <dir>` to `env` to search an installation of target `.pc` files. For scripts that read JSON, pass `--json` and use `env.MESON_CROSS_FILE_aarch64_unknown_linux_gnu`.

## Adapt the build to another platform

Check [C++ runtime support and linker requirements](../reference/compilers.md) before changing targets. Pass one target per invocation. The standalone drivers do not accept `universal2-apple-darwin`.

Follow these platform requirements when targeting macOS, Windows MSVC, or Android:

- For macOS, use the built-in stubs where possible. [Supply a full SDK](macos.md#use-a-full-macos-sdk) for missing headers or frameworks.
- For Windows MSVC, [fetch or select the Microsoft SDK](windows-msvc.md) for the target architecture. C++ uses the Microsoft STL.
- For Android C++, set `ANDROID_NDK_HOME` or, on Linux, `CARGO_PORTABLE_ANDROID_BACKEND=portable`. Run `cargo portable c++ --target aarch64-linux-android.21 hello.cpp -o hello`. See [runtime packaging](../reference/targets.md#android-jni-libraries). Use the NDK's own CMake toolchain instead of `env --cmake`.

## Compile freestanding C and C++ for WebAssembly

Use Clang with a WebAssembly backend and target `wasm32-freestanding` or `wasm32-unknown-unknown` to build a core WebAssembly module. For example, save this as `diff.c` and compile it with `cc`:

```c
#include <stdint.h>
int32_t difference(int32_t a, int32_t b) { return a - b; }
```

```sh
cargo portable cc --target=wasm32-freestanding -O2 diff.c -Wl,--export=difference -o diff.wasm
```

The driver uses `-ffreestanding` and Clang's built-in headers for preprocessing (`-E`), assembly output (`-S`), and compilation (`-c`). Pass `-I` for your own headers instead of setting `CPATH`, `C_INCLUDE_PATH`, or `CPLUS_INCLUDE_PATH`.

To link separately, pass an object instead of `diff.c`. The driver passes `--no-entry` to `rust-lld` by default. Export each function you need explicitly. The driver adds no startup objects, libc, compiler runtime, or target `rust-std`. Supply any required helper functions yourself.

For freestanding C++, save this as `diff.cpp`:

```cpp
template<typename T> T subtract(T a, T b) { return a - b; }
extern "C" int difference(int a, int b) { return subtract(a, b); }
```

```sh
cargo portable c++ --target=wasm32-freestanding -O2 diff.cpp -Wl,--export=difference -o diff.wasm
# Or compile and link separately.
cargo portable c++ --target=wasm32-freestanding -c diff.cpp -o diff.o
cargo portable c++ --target=wasm32-freestanding diff.o -Wl,--export=difference -o diff.wasm
```

Use `extern "C"` for unmangled exports. C++ defaults disable exceptions, RTTI, and thread-safe local static guards. Explicit compiler flags can override these defaults, but you must provide any required runtime helpers. The driver supplies no C++ standard library headers or libc++. Use a WASI target for libc or the C++ standard library.

## Compile C and C++ for iOS

For code that needs only Clang's built-in headers, use `-c`, `-S` or `-E` without an SDK. Choose the [device or simulator triple](../reference/targets.md#ios-static-libraries) and pin the minimum iOS version.

```sh
cargo portable cc --target aarch64-apple-ios.15.0 -c probe.c -o device.o
cargo portable cc --target aarch64-apple-ios-sim.15.0 -c probe.c -o simulator.o
```

For Apple headers or linking, supply the matching SDK from Xcode. Use `iPhoneOS` for devices and `iPhoneSimulator` for simulators. Replace these paths with your SDK paths.

```sh
SDKROOT=/path/to/iPhoneOS.sdk cargo portable cc --target aarch64-apple-ios.15.0 main.c device.o -o device
cargo portable cc --target aarch64-apple-ios-sim.15.0 -isysroot /path/to/iPhoneSimulator.sdk main.c simulator.o -o simulator
```

For C++, supply the matching SDK for both compilation and linking. The driver uses the SDK's libc++ headers and links libc++ by default. Use `-nostdinc++` to omit those headers or `-nostdlib++` to omit the implicit library.

```sh
SDKROOT=/path/to/iPhoneOS.sdk cargo portable c++ --target aarch64-apple-ios.15.0 main.cpp -o device
```

## Build a static Hexagon Linux executable

Use Clang with the Hexagon backend and the musl header pack. Standalone `cc` builds static non-PIE C executables only. You need the host `rust-lld` but not target `rust-std` or Zig.

Run the first link online to download and build musl and compiler-rt. Run the result with QEMU:

```sh
CLANG=clang-20 cargo portable cc -target hexagon-linux-musl hello.c -o hello
qemu-hexagon ./hello
```

To compile an object without building the runtime, pass `-c`:

```sh
CLANG=clang-20 cargo portable cc -target hexagon-linux-musl -c hello.c
```
