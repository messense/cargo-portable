---
icon: lucide/wifi-off
---

# Prepare offline builds and manage the cache

Warm `cargo-portable`'s cache ahead of time so cross-builds run without network access in air-gapped environments, Docker image builds, or cached CI jobs, and inspect, verify, or clean cached assets.

For pinned archive URLs and environment variable overrides, see [Offline and custom asset overrides](../reference/environment.md#offline-and-custom-asset-overrides). For how checksum verification and `cache verify` work, see [Trust, verification, and SDK policy](../explanation/trust-and-sdks.md).

## Warm the cache before going offline

1. Fetch Cargo dependencies for your project:

```sh
cargo fetch --locked
```

2. Run `cargo portable prepare` with the same target specs, Rust toolchain, and C/C++ compiler you will use offline (`prepare` requires no Cargo project):

```sh
cargo portable prepare \
  --target aarch64-unknown-linux-gnu.2.17 \
  --target x86_64-unknown-linux-musl --cxx
```

3. Build offline:

```sh
cargo portable build --offline --target aarch64-unknown-linux-gnu.2.17
```

Additional preparation options:

- Pass `--cxx` to compile and cache `libc++` and `libc++abi` with Clang or Zig.
- Pass `--compiler-rt` if linking prebuilt C/C++ objects without compiling sources, or after cleaning the cache while Cargo kept native objects.
- For Windows MSVC targets, run `cargo portable fetch-msvc-sdk --arch <arch>` separately (or set `CARGO_PORTABLE_MSVC_SDK`).
- For macOS targets that need a full SDK instead of built-in stubs, run `cargo portable fetch-macos-sdk` (or set `SDKROOT`) before going offline.
- For Rust-only targets (iOS, freestanding WebAssembly, Fortanix SGX), `prepare` installs only the Rust standard library; omit `--cxx` and `--compiler-rt`.
- Because `rustup` installs target standard libraries inside the active toolchain directory, transfer both the Rust toolchain and `cargo-portable`'s cache when provisioning an air-gapped machine.

## Run offline and frozen builds

Pass `--offline` or `--frozen` to Cargo build commands (or set `net.offline = true` in `.cargo/config.toml` or `--config net.offline=true`) to disable network downloads during setup and inside compiler and linker wrappers.

For standalone subcommands or wrappers exported by `cargo portable env`, export `CARGO_NET_OFFLINE=true`.

When you invoke `cargo-portable cc` or `cargo-portable c++` directly, system Clang can compile with local or cached headers even if `.cargo/config.toml` is malformed. Before downloading missing headers, the driver reads Cargo's `net.offline` setting unless `--offline` or `CARGO_NET_OFFLINE` already sets the policy. A config error stops the download. Links and embedded Clang builds that need Rust still read Cargo config to select `rustc`, even offline.

GitHub release binaries embed the Linux and macOS C header packs, so builds using those headers work offline even with an empty cache. Source builds download header packs on demand unless you supply local files or a mirror.

## Use local assets or an internal mirror

To warm a cache without internet access using `cargo portable prepare --offline`, supply local archives or point at an internal mirror:

- **Local header packs (`CARGO_PORTABLE_DATA`):** Point at a directory containing pinned `.tar.xz` header pack parts (or unpacked part directories). Pinned tarballs populate the standard cache; keep `CARGO_PORTABLE_DATA` set when using custom or unpacked packs.
- **Internal mirror (`CARGO_PORTABLE_DATA_URL`):** Set one or more comma-separated base URLs. `cargo-portable` verifies pinned SHA-256 digests and falls back to the next URL on mismatch. Set `CARGO_PORTABLE_DATA_UNVERIFIED=1` only when hosting custom modified header packs.
- **Target-specific archives:** For Windows MinGW, source-built musl, OpenHarmony, and portable Android, see [Pinned offline assets](../reference/environment.md#pinned-offline-assets).

## Inspect, verify, and clean the cache

All sysroots, unpacked Clang, header packs, compiled `libc++` libraries, and fetched SDKs live under one cache root (the platform cache directory by default, or `CARGO_PORTABLE_CACHE_DIR`).

Wait for all builds using the cache to finish before deleting entries. After an upgrade, preview what `prune` would remove. If you still use older versions offline, keep the packs they need.

```sh
cargo portable cache dir      # print the cache root directory
cargo portable cache list     # list managed cache entries
cargo portable cache verify   # check SHA-256 fingerprints against local metadata
cargo portable cache prune --dry-run  # preview obsolete entries and file sizes
```

Run `cargo portable cache prune` to delete the [obsolete entries](../reference/cli.md#cargo-portable-cache) without confirmation. Run it again later if it skipped locked entries. Use `cargo portable cache clean` only to remove all managed entries, including fetched SDKs.

When sharing a cache, follow these guidelines:

- Set `CARGO_PORTABLE_CACHE_DIR` to isolate or share a cache in CI.
- If you relocate or restore a cache at a different path while using `cargo portable env`, rerun `cargo portable env` in a fresh shell because exported wrappers embed absolute cache paths.
