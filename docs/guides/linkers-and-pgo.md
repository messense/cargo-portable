---
icon: lucide/zap
---

# Use faster linkers and PGO

Switch Linux, macOS or x64 Windows MSVC targets to `mold`, use `wild` on Linux, configure targets that require an external linker, or build with profile-guided optimization (PGO) and LLVM coverage.

## Opt into `mold` or `wild` on Linux

Most targets link with `rust-lld` by default. On supported Linux targets, configure `.cargo/config.toml` to use [mold](https://github.com/rui314/mold) or [wild](https://github.com/davidlattimore/wild) while keeping the generated sysroot and glibc version pin:

```toml
# .cargo/config.toml
[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

You can pass `-fuse-ld=mold`, `-fuse-ld=wild`, an explicit linker path (`-fuse-ld=/path/to/mold`), or Clang's `--ld-path=/path/to/mold` (`--ld-path=` takes precedence over `-fuse-ld=`).

Check supported architectures and LTO restrictions in [Linkers by target](../reference/compilers.md#linkers-by-target). Neither `mold` nor `wild` links LLVM bitcode, so [cross-language LTO](cross-language-lto.md) (`-Clinker-plugin-lto`) requires `rust-lld`.

## Opt into `mold` for macOS

You can use mold's beta Mach-O linker even when you build on Linux. For cross-language LTO, keep the default `rust-lld`.

1. Install [mold 3.1.0 or newer](https://github.com/rui314/mold/releases/tag/v3.1.0) on the build host.
2. If you used `cargo install mold` on Unix, create the driver alias with `ln -s mold ~/.cargo/bin/ld64.mold`.
3. Run `ld64.mold -v` and check for `mold-macho`.

To select mold for both macOS architectures, add this to `.cargo/config.toml`:

```toml
[target.'cfg(target_os = "macos")']
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

For `cargo portable cc` or `cargo portable c++`, pass `-fuse-ld=mold` directly. To use a specific installation, pass `--ld-path=/path/to/ld64.mold` instead.

## Opt into `mold` for Windows MSVC

Use the beta `mold-link` driver for x86-64 Windows MSVC targets. For linker-plugin LTO, keep the default `rust-lld`.

1. [Set up the MSVC runtime and Windows SDK](windows-msvc.md#fetch-the-msvc-runtime-and-windows-sdk).
2. Install [mold 3.1.0 or newer](https://github.com/rui314/mold/releases/tag/v3.1.0) on the build host. Add its `bin` directory to `PATH`.
3. Run `mold-link --version` and check for `compatible with link.exe`.

Add this to `.cargo/config.toml` to keep cargo-portable's SDK search paths:

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

For `cargo portable cc` or `cargo portable c++`, pass `-fuse-ld=mold` directly. For a CMake target that uses the generated toolchain, use `target_link_options(myapp PRIVATE -fuse-ld=mold)`. To select a specific installation, replace `-fuse-ld=mold` with `--ld-path=/path/to/mold-link`.

## Build targets that require `mold` or GNU `ld`

A small set of big-endian PowerPC and SPARC targets lack `rust-lld` support and pick up `mold` or GNU `ld` from `PATH` automatically.

1. Install the required linker on `PATH` (for SPARC64 builds with C or C++ dependencies, install `mold` 2.41.0 or newer; for `sparc-unknown-linux-gnu`, install GNU `ld` with `elf32_sparc` support).
2. Verify the detected linker and version with `doctor`:

```sh
cargo portable doctor --target sparc64-unknown-linux-gnu.2.17
```

3. Build as usual with no extra linker flags:

```sh
cargo portable build --release --target sparc64-unknown-linux-gnu.2.17
```

To select a specific GNU `ld` binary for the final link on `sparc-unknown-linux-gnu`, pass `--ld-path=/path/to/ld` in link arguments (sysroot generation still requires a compatible linker on `PATH`). See [Targets requiring external linkers](../reference/compilers.md#targets-requiring-external-linkers) for the full target list.

## Build with profile-guided optimization

`-C profile-generate` and `-C instrument-coverage` link LLVM's profile runtime (`profiler_builtins`). When a target's `rustup` standard library omits `profiler_builtins`, `cargo-portable` compiles one automatically with Clang and the selected `rustc`, caches it, and passes `-L all=` to `rustc` without modifying `rustup`.

1. Install `llvm-tools` for the same Rust toolchain so `llvm-profdata` matches `rustc`:

```sh
rustup component add llvm-tools
```

2. Build an instrumented binary:

```sh
RUSTFLAGS="-C profile-generate=/tmp/pgo" \
  cargo portable build --release --target armv7-unknown-linux-musleabihf
```

3. Run the instrumented binary on the target or under an emulator to collect profile data:

```sh
qemu-arm target/armv7-unknown-linux-musleabihf/release/app
```

4. Merge the profile files and rebuild with `-C profile-use`:

```sh
llvm-profdata merge -o /tmp/pgo.profdata /tmp/pgo
RUSTFLAGS="-C profile-use=/tmp/pgo.profdata" \
  cargo portable build --release --target armv7-unknown-linux-musleabihf
```

### Profile C and C++ dependencies

`RUSTFLAGS` instruments only Rust code. The bundled Clang writes to the same profile runtime, so you can profile C and C++ dependencies in the same run. If you [set `CLANG`](c-and-cpp.md#override-the-c-and-c-compiler), pick a Clang with the LLVM major version that `rustc -vV` prints.

1. Add `-fprofile-generate` to the instrumented build. For crates that use `cc-rs`, set `CFLAGS_<target>` and `CXXFLAGS_<target>`:

```sh
CFLAGS_armv7_unknown_linux_musleabihf=-fprofile-generate \
CXXFLAGS_armv7_unknown_linux_musleabihf=-fprofile-generate \
RUSTFLAGS="-C profile-generate=/tmp/pgo" \
  cargo portable build --release --target armv7-unknown-linux-musleabihf
```

2. Run the binary and merge the profiles as before. One merged file covers all languages.
3. Pass that file to Clang and `rustc` in the final build:

```sh
CFLAGS_armv7_unknown_linux_musleabihf=-fprofile-use=/tmp/pgo.profdata \
CXXFLAGS_armv7_unknown_linux_musleabihf=-fprofile-use=/tmp/pgo.profdata \
RUSTFLAGS="-C profile-use=/tmp/pgo.profdata" \
  cargo portable build --release --target armv7-unknown-linux-musleabihf
```

Assembly sources stay without a profile.

### Notes for PGO builds

- Automatic profile runtime builds support Linux, FreeBSD, NetBSD, illumos, and Solaris targets on toolchains using LLVM 23 (check `rustc -vV`).
- When integrating with plain Cargo or `maturin`, set `RUSTFLAGS` before calling `cargo portable env`. Scope those exports to the build when `CARGO_ENCODED_RUSTFLAGS` is emitted (used for global flags or paths with spaces), because encoded flags override per-target flags.
- On `powerpc-unknown-linux-gnu`, `cargo-portable` replaces `rustup`'s profile runtime with a Clang-built copy via `rust-lld` for PIE binaries to prevent a startup crash (do not switch to `mold` for that build).
- If an instrumented `powerpc-unknown-linux-gnu` binary built with `lto = "fat"` crashes at startup, add `-C relocation-model=static` to the instrumented build only. Profile counters can push its global offset table past the 64 KiB that LLVM's 32-bit PowerPC code reaches ([LLVM issue 254718](https://github.com/llvm/llvm-project/issues/254718)).
