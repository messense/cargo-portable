# Offline builds and cache

Warm `cargo-portable`'s cache ahead of time so cross-builds run without network access in air-gapped environments, Docker image builds, or cached CI jobs.

## Warming the cache with prepare

Fetch your project's Cargo crates first. Then run `cargo portable prepare` using the same target specs, Rust toolchain, and C/C++ compiler you plan to use offline:

```sh
cargo fetch --locked
cargo portable prepare --target aarch64-unknown-linux-gnu.2.17 \
  --target x86_64-unknown-linux-musl --cxx
cargo portable build --offline --target aarch64-unknown-linux-gnu.2.17
```

`prepare` requires no Cargo project. For each `--target`, it builds or caches the sysroot (including `rust-mingw` where required) and C headers. It runs `rustup target add` for missing published targets. Rustup installs these libraries in the selected toolchain, so copying only cargo-portable's cache to another machine won't transfer them.

- Pass `--cxx` to also compile and cache the matching `libc++` and `libc++abi` with `clang` or `zig`.
- For Windows MSVC targets, run `cargo portable fetch-msvc-sdk --arch <arch>` and accept the license separately, or set `CARGO_PORTABLE_MSVC_SDK`.
- For macOS targets, `prepare` uses the built-in stubs. If your build needs a full SDK, fetch it with `cargo portable fetch-macos-sdk` or set `SDKROOT` before building offline.
- For [OpenHarmony](../reference/targets.md#openharmony), run `cargo portable prepare --target aarch64-unknown-linux-ohos` with Clang available. Repeat for each target to build its startup objects and unwinder from the shared `ohos` part.
- For [portable Android](../reference/targets.md#experimental-android-builds-without-an-ndk), `CARGO_PORTABLE_ANDROID_BACKEND=portable cargo portable prepare --target aarch64-linux-android.21` caches one sysroot covering ARM, ARM64, x86 and x86-64 at API levels 21–37 and RISC-V 64 at API levels 35–37. Install the Rust standard library for each target separately.

## Offline and frozen builds

Cargo's `--offline` and `--frozen` flags disable `cargo-portable` network downloads during setup and inside compiler and linker wrappers. You can also set `net.offline = true` in `.cargo/config.toml` or pass `--config net.offline=true` to a Cargo build.

For standalone subcommands or wrappers exported by `cargo portable env`, set `CARGO_NET_OFFLINE=true`. Local sysroot generation still works offline. Install published targets before going offline. For Rust-only targets such as iOS and freestanding WebAssembly, `prepare` installs only the Rust standard library. Omit `--cxx` and `--compiler-rt` for those targets.

GitHub release binaries include [Linux and macOS C headers](c-and-cpp.md#header-packs-and-libc-caching), so builds using those headers can start with an empty `cargo-portable` cache. Source builds omit them by default. Explicit `CARGO_PORTABLE_DATA` and `CARGO_PORTABLE_DATA_URL` settings take precedence. Prepare `libc++` with `--cxx` or provide a full macOS SDK separately if needed.

To warm a cache without network access from pre-downloaded assets, run `cargo portable prepare --offline` with local inputs:

- Set `CARGO_PORTABLE_DATA` to a directory containing the pinned header pack `.tar.xz` parts (or unpacked part directories). Pinned tarballs populate the same cache as online downloads. Keep `CARGO_PORTABLE_DATA` set when using custom or unpacked header packs.
- For musl targets without prebuilt std, set `CARGO_PORTABLE_MUSL_SOURCE` to a local [musl-1.2.5.tar.gz](https://musl.libc.org/releases/musl-1.2.5.tar.gz). You still need nightly, `rust-src` and the cached Cargo dependencies for building std.
- Set `CARGO_PORTABLE_RUST_MINGW` to a local `rust-mingw-*.tar.xz` tarball for MinGW targets except `i686-pc-windows-gnullvm`.
- For `i686-pc-windows-gnullvm`, set `CARGO_PORTABLE_RUST_MINGW` to the [LLVM-MinGW UCRT 20261215 archive](https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz). Use this exact archive on every host. Cargo-portable verifies its checksum and extracts only i686 libraries and startup objects.
- For `i686-pc-windows-gnu`, use [rust-mingw 1.99.0](https://static.rust-lang.org/dist/rust-mingw-1.99.0-i686-pc-windows-gnu.tar.xz) and set `CARGO_PORTABLE_I686_RUST_STD` to the local [rust-std 1.99.0 archive](https://static.rust-lang.org/dist/rust-std-1.99.0-i686-pc-windows-gnu.tar.xz). It supplies the 32-bit `crt2.o` and `dllcrt2.o` missing from the MinGW archive. Keep your active Rust toolchain and install its i686 target as usual.
- To serve header packs from an internal mirror, set `CARGO_PORTABLE_DATA_URL` to one or more comma-separated base URLs. Pinned SHA-256 verification still runs against each mirror, falling back to the next URL on mismatch. Set `CARGO_PORTABLE_DATA_UNVERIFIED=1` only when hosting a custom modified header pack.

## Managing the cache

`cargo-portable` stores sysroots, unpacked Clang, downloaded header packs, compiled `libc++` libraries, and fetched SDKs in a single cache directory (the platform cache directory by default, or `CARGO_PORTABLE_CACHE_DIR`).

```sh
cargo portable cache dir      # print the cache root directory
cargo portable cache list     # list managed cache entries
cargo portable cache verify   # verify SHA-256 fingerprints of managed entries
cargo portable cache clean    # remove managed entries, including fetched SDKs
```

### Verification and security

When selecting bundled Clang, `cargo-portable` checks for the driver, `stddef.h`, `stdarg.h`, and the shared LLVM link where needed. It re-extracts incomplete managed entries under a lock. For other damage, run `cargo portable cache verify` and clean the cache between builds.

`cargo portable cache verify` checks each managed entry's SHA-256 fingerprint against the metadata recorded when it was created, without contacting a server. Mutable wrapper directories receive an ownership check only. Verification detects accidental local corruption. It does not authenticate untrusted caches. Only restore caches from trusted sources.

### Cleaning the cache

Run `cargo portable cache clean` **between builds**, not while a build is active. It deletes managed entries, including fetched macOS and MSVC SDKs, while leaving lock files, unmarked directories from older versions, unrelated files, Cargo outputs, and `rustup` toolchains untouched.

Use `CARGO_PORTABLE_CACHE_DIR` to isolate a cache directory for a specific job or to save and restore it in CI.

Portable Android compilers exported by `cargo portable env` keep using the original sysroot and runtime paths even if you change `CARGO_PORTABLE_CACHE_DIR`. If you move the cache or restore it at a different path, rerun `cargo portable env` with the new cache directory and use the new exports.
