# Offline builds and cache

Warm `cargo-portable`'s cache ahead of time so cross-builds run without network access in air-gapped environments, Docker image builds, or cached CI jobs.

## Warming the cache with prepare

Fetch your project's Cargo crates first. Then run `cargo portable prepare` with the same target specs, Rust toolchain, and C/C++ compiler you will use offline:

```sh
cargo fetch --locked
cargo portable prepare --target aarch64-unknown-linux-gnu.2.17 \
  --target x86_64-unknown-linux-musl --cxx
cargo portable build --offline --target aarch64-unknown-linux-gnu.2.17
```

`prepare` requires no Cargo project. For each `--target`, it builds or caches the sysroot (including `rust-mingw` where required) and C headers, and runs `rustup target add` for missing published targets. Because `rustup` installs target libraries inside the active toolchain, copying `cargo-portable`'s cache alone to another machine does not transfer them.

- Pass `--cxx` to compile and cache `libc++` and `libc++abi` with `clang` or `zig`.
- For Windows MSVC targets, run `cargo portable fetch-msvc-sdk --arch <arch>` separately (or set `CARGO_PORTABLE_MSVC_SDK`).
- For macOS targets that need a full SDK instead of built-in stubs, run `cargo portable fetch-macos-sdk` (or set `SDKROOT`) before going offline.
- For Rust-only targets such as iOS and freestanding WebAssembly, `prepare` installs only the Rust standard library. Omit `--cxx` and `--compiler-rt`.

## Offline and frozen builds

Cargo's `--offline` and `--frozen` flags disable `cargo-portable` network downloads during setup and inside compiler and linker wrappers. You can also set `net.offline = true` in `.cargo/config.toml` or pass `--config net.offline=true`.

For standalone subcommands or wrappers exported by `cargo portable env`, set `CARGO_NET_OFFLINE=true`. Local sysroot generation still works offline once published Rust targets are installed.

GitHub release binaries embed the [Linux and macOS C header packs](c-and-cpp.md#header-packs-and-libc-caching), so builds using those headers work offline even with an empty cache. Source builds omit embedded headers by default. Explicit `CARGO_PORTABLE_DATA` and `CARGO_PORTABLE_DATA_URL` settings take precedence over embedded packs.

### Internal mirrors and pre-downloaded assets

To warm a cache offline with `cargo portable prepare --offline`, supply local assets or point at an internal mirror:

- **Header packs (`CARGO_PORTABLE_DATA`)**: directory containing the pinned `.tar.xz` header pack parts (or unpacked part directories). Pinned tarballs populate the standard cache; keep `CARGO_PORTABLE_DATA` set when using custom or unpacked packs.
- **Internal mirror (`CARGO_PORTABLE_DATA_URL`)**: one or more comma-separated base URLs. Pinned SHA-256 verification runs against each mirror, falling back to the next URL on mismatch. Set `CARGO_PORTABLE_DATA_UNVERIFIED=1` only when hosting custom modified header packs.

### Target-specific offline assets

| Target | Requirement for offline `prepare` |
| --- | --- |
| Windows MinGW (except `i686-pc-windows-gnullvm`) | Set `CARGO_PORTABLE_RUST_MINGW` to a local `rust-mingw-*.tar.xz` archive. |
| `i686-pc-windows-gnu` | Use [rust-mingw 1.99.0](https://static.rust-lang.org/dist/rust-mingw-1.99.0-i686-pc-windows-gnu.tar.xz) for `CARGO_PORTABLE_RUST_MINGW` and set `CARGO_PORTABLE_I686_RUST_STD` to [rust-std 1.99.0](https://static.rust-lang.org/dist/rust-std-1.99.0-i686-pc-windows-gnu.tar.xz) for 32-bit `crt2.o` and `dllcrt2.o` (keep your active Rust toolchain). |
| `i686-pc-windows-gnullvm` | Set `CARGO_PORTABLE_RUST_MINGW` to the exact [LLVM-MinGW UCRT 20261215 archive](https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-ubuntu-22.04-x86_64.tar.xz) on every host. |
| Musl targets without prebuilt `std` | Set `CARGO_PORTABLE_MUSL_SOURCE` to [musl-1.2.5.tar.gz](https://musl.libc.org/releases/musl-1.2.5.tar.gz). Nightly, `rust-src`, and cached Cargo dependencies are also required. |
| [OpenHarmony](../reference/targets.md#openharmony) | Run `cargo portable prepare --target <triple>` with Clang available for each architecture to build startup objects and LLVM `libunwind` from the shared `ohos` pack. |
| [Portable Android](../reference/targets.md#experimental-android-builds-without-an-ndk) | Run `CARGO_PORTABLE_ANDROID_BACKEND=portable cargo portable prepare --target aarch64-linux-android.21` (or place the pinned Android sysroot archive in `CARGO_PORTABLE_DATA`). One cached sysroot covers all five Android ABIs; install each Rust target separately. |

## Managing the cache

`cargo-portable` stores sysroots, unpacked Clang, downloaded header packs, compiled `libc++` libraries, and fetched SDKs in one cache directory (the platform cache directory by default, or `CARGO_PORTABLE_CACHE_DIR`):

```sh
cargo portable cache dir      # print the cache root directory
cargo portable cache list     # list managed cache entries
cargo portable cache verify   # verify SHA-256 fingerprints of managed entries
cargo portable cache clean    # remove managed entries, including fetched SDKs
```

### Verification and security

When selecting bundled Clang, `cargo-portable` checks for the driver, `stddef.h`, `stdarg.h`, and the shared LLVM link where needed, re-extracting incomplete managed entries under a lock.

`cargo portable cache verify` checks each managed entry's SHA-256 fingerprint against recorded local metadata without contacting a server (mutable wrapper directories receive an ownership check only). Verification detects accidental local corruption, not tampering. Only restore caches from trusted sources.

### Cleaning and relocating the cache

Run `cargo portable cache clean` **between builds**, not while a build is active. It removes managed entries (including fetched macOS and MSVC SDKs) while leaving lock files, older unmarked directories, unrelated files, Cargo outputs, and `rustup` toolchains untouched.

Use `CARGO_PORTABLE_CACHE_DIR` to isolate or share a cache in CI. Portable Android compilers exported by `cargo portable env` embed absolute sysroot and runtime paths, so rerun `cargo portable env` after moving or restoring the cache at a different path.
