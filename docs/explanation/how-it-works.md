---
icon: lucide/cog
---

# How cargo-portable works

`cargo-portable` cross-compiles Rust and C/C++ crates without Docker, cross-GCC, or prebuilt target sysroots. Instead of shipping full operating system images, it generates minimal link-time sysroots on demand and pairs them with `rust-lld` and Clang.

## Link stubs instead of runtime sysroots

A linker does not need real target shared libraries to produce an executable or shared library. It only needs to know which symbols exist, their ABI versions, and the target's startup object files.

`cargo-portable` uses `rustc` (`--emit=obj` with `global_asm!`) as a cross-assembler to generate target startup objects and minimal shared-library stubs from vendored ABI symbol tables, then links with `rust-lld` (or `mold` and GNU `ld` on targets where `rust-lld` lacks support). `cargo-portable` caches generated sysroots by target and baseline so later builds reuse them.

Because these stubs contain symbol metadata without executable code, a generated sysroot is only valid at link time:

- **Never deploy files from the generated sysroot.** Target systems provide their own C library and dynamic loader at runtime.
- **Do not pass the generated sysroot to QEMU (`--runtime`) or recursive audits (`audit --recursive --sysroot`).** Both require a real target filesystem containing executable libraries and the target loader.

## Host and target isolation

A Cargo build compiles two kinds of code at the same time. Build scripts (`build.rs`) and procedural macros run on your host machine, while crate code and native dependencies run on the target.

To keep those two worlds separate, `cargo-portable` exports only target-scoped environment variables such as `CARGO_TARGET_<TRIPLE>_LINKER`, `CC_<target>`, `CXX_<target>`, `AR_<target>`, and `CMAKE_TOOLCHAIN_FILE_<target>`. Unprefixed host variables stay untouched so host build scripts and proc macros keep using the host toolchain.

The same boundary applies to dependency discovery:

- **`pkg-config`:** For cross targets and all Linux glibc targets, `cargo-portable` sets a target-scoped `PKG_CONFIG_LIBDIR_<target>` to an empty value unless you override it. This stops `pkg-config` from linking host system libraries into target binaries.
- **CMake:** Generated toolchain files restrict CMake's `find_path` and `find_library` to the target sysroot and any `--native-prefix` directory.
- **Autotools:** `cargo-portable` prepends target-prefixed wrappers such as `aarch64-unknown-linux-gnu-gcc` to `PATH`, while unprefixed `gcc` remains the host compiler.
- **Global search paths:** Variables such as `CPATH`, `LIBRARY_PATH`, and `CMAKE_PREFIX_PATH` apply to every compiler invocation and can leak host headers into a cross-build. `cargo portable doctor` flags them as `host-search-path` warnings.

## Wrapper baking in `cargo portable env`

When you run `cargo portable build`, `cargo-portable` resolves the compiler, sysroot, and target paths fresh for that invocation.

When you run `cargo portable env`, `cargo-portable` generates wrapper binaries and config files that record the selected compiler, cache paths, and optional `--native-prefix` inside the wrapper configuration. External tools such as plain `cargo`, `maturin`, and `napi-rs` then invoke those wrappers directly.

Because those paths are baked at setup time, changing `CLANG`, switching Rust toolchains, cleaning the cache, or moving `CARGO_PORTABLE_CACHE_DIR` does not update an already exported shell environment. Rerun `cargo portable env` in a fresh shell after any of those changes.

## Compiler and C++ runtime strategy

Pure Rust builds for standard targets need only `rustup`, because `rustc` and `rust-lld` already target every architecture.

C and C++ dependencies need a C compiler and target headers. Official release archives on `x86_64` and `aarch64` GNU/Linux, macOS, and Windows bundle Clang along with Linux and macOS C header packs. On GNU/Linux and macOS, bundled Clang links dynamically against the active `rustc` toolchain's shared LLVM library to keep the binary small. If you use a Rust toolchain with a different LLVM version, `cargo-portable` warns and falls back to system Clang or Zig.

For C++, `cargo-portable` builds and caches LLVM's `libc++` and `libc++abi` once per target and compiler version. `libc++` avoids requiring a target GCC installation and keeps C++ runtime versions predictable across Linux distributions. When you link against prebuilt C++ libraries that expose GCC's `std::string` or other `libstdc++` types across their ABI, switch to `CARGO_PORTABLE_GXX` or `-stdlib=libstdc++` so Clang compiles against `g++`'s headers and links `libstdc++.a` statically.
