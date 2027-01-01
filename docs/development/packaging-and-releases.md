---
icon: lucide/package
---

# Packaging and releases

This page covers building `cargo-portable` from a repository checkout with embedded assets, updating release compilers, and regenerating pinned target assets. End users installing prebuilt releases do not need these steps.

## Embedding header packs from source

GitHub release binaries embed the Linux (glibc, musl, and Linux UAPI) and macOS C header packs. Source builds download all packs on demand by default.

Follow these steps to embed both packs from a checkout:

1. Install the GitHub CLI (`gh`).
2. Download the pinned header packs:

    ```sh
    python3 scripts/download-headers.py
    ```

3. Build `cargo-portable` with `embedded-headers` and `CARGO_PORTABLE_HEADER_DIR` set to the absolute path of `.cache/headers`:

    ```sh
    CARGO_PORTABLE_HEADER_DIR="$PWD/.cache/headers" \
      cargo build --release --features embedded-headers
    ```

This feature is independent of `embedded-clang`.

## Embedding Clang from source

Source builds omit Clang by default. To build a bundled Clang archive from a checkout, run [`scripts/build-clang.sh`](https://github.com/messense/cargo-portable/blob/main/scripts/build-clang.sh) in an empty directory with the host triple as its argument:

```sh
mkdir /tmp/build-clang && cd /tmp/build-clang
bash /path/to/cargo-portable/scripts/build-clang.sh x86_64-unknown-linux-gnu
```

Each host platform has its own build requirements:

- **Unix**: CMake, Ninja, Python, and a C++ compiler. Shared-LLVM hosts also need `rustup`.
- **GNU/Linux**: Clang, `patchelf`, `unzip`, and `zstd`. The script first builds `cargo-portable` without embedded Clang, then uses its compiler wrappers targeting glibc 2.17 with checksum-pinned GCC 13.4.0 headers and static `libstdc++` from conda-forge (no Conda installation required). Native `x86_64` and `aarch64` GNU/Linux release builds with `cargo-dist` pin glibc 2.17, audit the ELF output, and verify execution with the CentOS 7 loader. Other GNU/Linux release targets pin glibc 2.17 by default, except `riscv64gc` (glibc 2.29) and `loongarch64` (glibc 2.36).
- **Windows**: Run Git Bash from a native x64 or ARM64 Visual Studio developer shell with CMake, Ninja and Python. The build links LLVM and the MSVC runtime statically into `libclang.dll`.

Ninja compiles one translation unit per available CPU in parallel and runs one link at a time. Set `CMAKE_BUILD_PARALLEL_LEVEL` to a positive integer to override the compile job limit.

Set `CARGO_PORTABLE_CLANG_ARCHIVE` to the absolute path of the resulting `clang.tar.xz` and build with `embedded-clang`:

```sh
CARGO_PORTABLE_CLANG_ARCHIVE="/tmp/build-clang/clang.tar.xz" \
  cargo build --release --features embedded-clang
```

The archive contains `bin/clang` (`bin/clang.exe` on Windows), `lib/clang/<major>/include`, and one library shared by the launcher and bindgen: `lib/libclang.so`, `lib/libclang.dylib`, or `bin/libclang.dll`. Older driver-only archives still work but cannot supply libclang to bindgen.

## Updating the release compilers

For hosts that bundle Clang, the Release workflow downloads the archive pinned in [`scripts/clang-manifest.json`](https://github.com/messense/cargo-portable/blob/main/scripts/clang-manifest.json) for both pull requests and tags. It verifies the SHA-256 digest and GitHub build attestation before embedding the archive. Missing or unverified compilers fail packaging.

The [Nightly workflow](https://github.com/messense/cargo-portable/blob/main/.github/workflows/nightly.yml) checks `rustc +beta -vV` daily. When beta changes LLVM major or minor version, update these files together:

- Rust fork and toolchain pins in `scripts/build-clang.sh`
- Shared library checks in `crates/cross-sysroot/src/clang/embedded.rs`
- The Clang, Release, and Nightly workflows

Test the new driver with beta on GNU/Linux and macOS, and plan the application release around the Rust stable transition. Older toolchains fall back to system Clang or Zig once the bundle switches.

Follow these steps to publish a new bundled compiler revision:

1. Land the build recipe on `main`.
2. Trigger the [Clang workflow](https://github.com/messense/cargo-portable/blob/main/.github/workflows/clang.yml) on `main` with a new positive revision number. The workflow builds the combined library and launcher, tests both with the bindgen fixture, then publishes `clang-<revision>` as a prerelease without changing the latest application release.
3. Download `clang-manifest.json` from that prerelease into `scripts/`.
4. Verify the manifest's `source` commit against the workflow run and check the target list and hashes.
5. Submit the manifest change for review. Packaging verifies each archive against the pinned commit, `refs/heads/main`, and `.github/workflows/clang.yml` on GitHub-hosted runners.

To reproduce the download and attestation check locally, run with an authenticated GitHub CLI and `jq`:

```sh
bash scripts/download-clang.sh <host-triple>
```

## Portable Android sysroot and audit table

Use a new output directory each time you rebuild so Cargo detects the change. Run these commands from a checkout to build an unpacked portable Android sysroot:

```sh
rustup component add llvm-tools
CLANG=clang-20 bash scripts/build-android-sysroot.sh /path/to/new-directory
```

Point `CARGO_PORTABLE_ANDROID_SYSROOT` at the resulting absolute path.

When updating the portable Android pack, regenerate the offline Android audit symbol table from the unpacked sysroot:

```sh
python3 scripts/android-api.py <unpacked-sysroot> > crates/cargo-portable/src/audit/elf/android_symbols.rs
```

## Build-time environment variables

These variables apply only when building `cargo-portable` itself from source with optional Cargo features.

| Variable | Feature | Effect |
| --- | --- | --- |
| `CARGO_PORTABLE_CLANG_ARCHIVE` | `embedded-clang` | Absolute path to `clang.tar.xz` embedded into the binary. |
| `CARGO_PORTABLE_HEADER_DIR` | `embedded-headers` | Absolute path to the directory containing `linux.tar.xz` and `darwin.tar.xz` from `scripts/download-headers.py`. The versioned pack filenames used by `CARGO_PORTABLE_DATA` do not work here. |
| `CARGO_PORTABLE_RUST_NOTICES` | `embedded-notices` | Absolute path to the compressed Rust dependency notices generated by `CARGO_PORTABLE_RUST_NOTICES="$PWD/.cache/rust-notices.xz" python3 -I scripts/rust-notices.py TARGET` (`.cache/rust-notices.xz` in release builds). |
