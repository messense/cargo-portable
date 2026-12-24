# Use cross-language LTO and rebuild `std`

Use linker-plugin link-time optimization (LTO) when you want the linker to optimize across Rust, C and C++ calls. Start with stable Rust and the prebuilt standard library. Add nightly Cargo's `-Zbuild-std` only if you also want to compile the standard library with your release settings.

If you only need LTO across Rust crates, set `lto = "thin"` in `[profile.release]`. That setting alone does not make Clang emit LLVM bitcode.

## Check the compiler and linker

Run these checks with the toolchain you plan to ship. The examples use a Linux host and target ARM64 Linux with glibc 2.17.

```sh
rustc -vV
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

Compare `rustc`'s LLVM version with the Clang version in the `C/C++` line. Prefer the same LLVM major version. The `rust-lld` that ships with Rust must read Clang's bitcode. If you need a different compiler, [set `CLANG`](c-and-cpp.md#override-the-c-and-c-compiler) for both `doctor` and the build.

Keep `rust-lld`. Remove `-fuse-ld=mold`, `-fuse-ld=wild` and external linker paths from your Linux build. On [targets that require an external linker](../reference/compilers.md#targets-requiring-external-linkers), use Rust-only LTO and native C and C++ objects instead. On macOS, linker-plugin LTO falls back from mold to `rust-lld`. On Windows MSVC, keep `rust-lld` and [install the SDK](windows-msvc.md#fetch-the-msvc-runtime-and-windows-sdk).

## Build with ThinLTO on stable Rust

For a crate that compiles native code with `cc-rs`, run this from the project root. Omit `CXXFLAGS` for a C-only dependency or `CFLAGS` for a C++-only dependency.

```sh
RUSTFLAGS='-Clinker-plugin-lto' \
CFLAGS_aarch64_unknown_linux_gnu=-flto=thin \
CXXFLAGS_aarch64_unknown_linux_gnu=-flto=thin \
  cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

Use the Rust triple with underscores for `cc-rs` variables. Leave off the `.2.17` baseline. Keep `--target` so host build scripts and procedural macros build without the target's Rust flags. If you already set target `rustflags` in Cargo config, add `-Clinker-plugin-lto` there instead. `RUSTFLAGS` overrides those settings.

The Rust flag defaults to ThinLTO. If your release profile sets `lto = true` or `"fat"`, switch it to `"thin"` or use `-flto` on the Clang side. For a native build system that ignores `cc-rs` variables, pass the matching flag to its compile steps.

Check the intermediate objects before you compare binary sizes. On Linux, look for `LLVM IR bitcode` next to the C and C++ filenames you expect.

```sh
find target/aarch64-unknown-linux-gnu/release/build -name '*.o' -exec file {} +
```

Assembly and prebuilt machine code can link alongside bitcode. The optimizer cannot inline through those objects. If all your C or C++ objects are native, check the compiler commands with `CC_ENABLE_DEBUG_OUTPUT=1` and `cargo portable build -vv` on a fresh build.

## Rebuild `std` for a size-optimized release

Install nightly Cargo and the matching Rust sources. Check LLVM again if you switch toolchains.

```sh
rustup toolchain install nightly --profile minimal --component rust-src
rustc +nightly -vV
cargo +nightly portable doctor --target aarch64-unknown-linux-gnu.2.17
```

To keep ThinLTO and the default panic behavior, use the same three variables as above and run `cargo +nightly portable build --release --target aarch64-unknown-linux-gnu.2.17 -Zbuild-std`.

For full LTO and a smaller standard library, use the following variant only if you can abort on panic. `panic = "abort"` prevents unwinding and recovery with `catch_unwind`. `-Zbuild-std-features` replaces Cargo's default standard library features, so this example omits backtrace support.

```sh
CARGO_PROFILE_RELEASE_PANIC=abort \
CARGO_PROFILE_RELEASE_LTO=fat \
RUSTFLAGS='-Clinker-plugin-lto' \
CFLAGS_aarch64_unknown_linux_gnu=-flto \
CXXFLAGS_aarch64_unknown_linux_gnu=-flto \
  cargo +nightly portable build --release --target aarch64-unknown-linux-gnu.2.17 \
    -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size
```

Look for `Compiling core` and `Compiling std` from `rust/library` on the first build. Repeat the `-Z` options on each Cargo invocation for that configuration. Pin a working nightly date in CI because [Cargo's build-std options](https://doc.rust-lang.org/cargo/reference/unstable.html#build-std) are unstable.

For [targets without prebuilt `std`](../reference/targets.md#targets-without-prebuilt-std), `cargo-portable` already builds and caches a standard library in a private workspace. You do not need to add `-Zbuild-std` to your project just to enable those targets.

## Keep Rust source lines in macOS releases

Use a `cargo-portable` build that includes the [Darwin LTO object fix](https://github.com/messense/cargo-portable/commit/772d63b2ecc6fa079654bea122eeee56eb7136a1). Version 0.11.0 predates the fix. Put `dsymutil`, `llvm-ar` and `llvm-dwarfdump` on the host's `PATH`.

For `cc-rs` archives of Darwin bitcode, use `env` with the hyphenated target name to select `llvm-ar`. This takes precedence over the underscore form that `cargo-portable` sets. Without a bitcode-aware archive index, `rust-lld` can report undefined symbols even when the archive contains the functions.

```sh
env AR_aarch64-apple-darwin=llvm-ar \
  CFLAGS_aarch64_apple_darwin=-flto=thin \
  CXXFLAGS_aarch64_apple_darwin=-flto=thin \
  RUSTFLAGS='-Clinker-plugin-lto -Cdebuginfo=1 -Csplit-debuginfo=packed' \
  cargo portable build --release --target aarch64-apple-darwin
```

Replace `lto-demo` with your binary name and `main.rs` with a source file from your application. Check that the UUIDs match and that the line table includes your file. A `.dSYM` directory alone does not prove that Rust source lines survived.

```sh
bin=target/aarch64-apple-darwin/release/lto-demo
llvm-dwarfdump --uuid "$bin" "$bin.dSYM"
llvm-dwarfdump --debug-line "$bin.dSYM" | grep '"main.rs"'
```

If lines are missing, remove explicit linker stripping (`-s`) and check any custom `-object_path_lto`. By default, `cargo-portable` keeps native LTO objects in a per-output `.lto` directory so `dsymutil` can read them after linking. Leave these files in place until the build finishes. Package the binary and its matching `.dSYM`. You can discard the `.lto` directory afterward.

## Diagnose a release build

- If the linker rejects bitcode or reports an unknown LLVM attribute, align Clang with `rustc`'s LLVM version. Rebuild native dependencies in a fresh `--target-dir` to rule out stale archives.
- If Cargo rejects `-Z`, put `+nightly` before `portable`. If Cargo cannot find the standard library sources, run `rustup component add rust-src --toolchain nightly` for that same toolchain.
- If the build runs out of memory, try ThinLTO on both sides before you drop cross-language optimization. Compare size and runtime with a non-LTO build on the same target.

The Linux examples ran under QEMU with Rust calling both C and C++ functions. The builds used Clang 20 with Rust 1.100.1 and nightly 2026-12-24, both on LLVM 23. Older Clang versions can work, but this pairing produced warnings about ignored CPU features on Apple Silicon.

For a larger release check, Linux cross-builds of [cargo-binstall 1.31.0](https://github.com/cargo-bins/cargo-binstall/tree/084e279bc06bd1ba266eb0ccc07bc04de1cf58e3) used `cargo-portable` in place of the project's macOS linker wrapper. With full LTO and rebuilt `std`, the packaged Intel and Apple Silicon binaries both matched their dSYM UUIDs and resolved an address to `main_impl.rs:15`. This check covered packaging and symbolization, not execution on macOS.
