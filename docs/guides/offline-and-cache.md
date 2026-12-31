---
icon: lucide/wifi-off
---

# Prepare offline builds and manage the cache

Warm `cargo-portable`'s cache ahead of time so cross-builds run without network access in air-gapped environments, Docker image builds, or cached CI jobs. You can also inspect, verify, prune, or clean cached assets.

For pinned archive URLs and environment variable overrides, see [Offline and custom asset overrides](../reference/environment.md#offline-and-custom-asset-overrides). For how checksum verification and `cache verify` work, see [Trust, verification, and SDK policy](../explanation/trust-and-sdks.md).

## Warm the cache before going offline

Follow these steps on a connected machine before moving to an offline environment:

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

Use these options when preparing C++ libraries, SDKs, or Rust-only targets:

- Pass `--cxx` to compile and cache `libc++` and `libc++abi` with Clang or Zig.
- Pass `--compiler-rt` if linking prebuilt C/C++ objects without compiling sources, or after cleaning the cache while Cargo kept native objects.
- For Windows MSVC targets, run `cargo portable fetch-msvc-sdk --arch <arch>` separately or set `CARGO_PORTABLE_MSVC_SDK`. Online `prepare` also fetches missing MSVC SDKs automatically when you set `CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true`.
- For macOS targets that need a full SDK instead of built-in stubs, run `cargo portable fetch-macos-sdk` (or set `SDKROOT`) before going offline.
- For Rust-only targets (iOS, Mac Catalyst, tvOS, watchOS, visionOS, freestanding WebAssembly, and Fortanix SGX), `prepare` installs only the Rust standard library. Omit `--cxx` and `--compiler-rt`.
- Because `rustup` installs target standard libraries inside the active toolchain directory, transfer both the Rust toolchain and `cargo-portable`'s cache when provisioning an air-gapped machine.

For a [Linux runtime SBOM](../explanation/trust-and-sdks.md#linux-runtime-provenance), include `--compiler-rt` during online preparation and run `cargo portable sbom --runtime --strict --target <spec>` before transferring the cache. Online preparation collects Rust distribution evidence for prebuilt musl and Vega. `prepare --offline` cannot fill in missing evidence.

## Run offline and frozen builds

Pass `--offline` or `--frozen` to Cargo build commands (or set `net.offline = true` in `.cargo/config.toml` or `--config net.offline=true`) to disable network downloads during setup and inside compiler and linker wrappers.

For standalone subcommands or wrappers exported by `cargo portable env`, export `CARGO_NET_OFFLINE=true`.

When you invoke `cargo-portable cc` or `cargo-portable c++` directly, system Clang can compile with local or cached headers even if `.cargo/config.toml` is malformed. Before downloading missing headers, the driver reads Cargo's `net.offline` setting unless `--offline` or `CARGO_NET_OFFLINE` already sets the policy. A config error stops the download. Links and embedded Clang builds that need Rust still read Cargo config to select `rustc`, even offline.

GitHub release binaries embed the Linux and macOS C header packs, so builds using those headers work offline even with an empty cache. Source builds download header packs on demand unless you supply local files or a mirror.

## Verify a Linux release and header pack offline

Use this example on an x86-64 GNU/Linux host for a locked Rust project with C dependencies and a glibc 2.28 floor. It uses a separate Linux pack so you can check its digest independently. If you use the embedded pack instead, omit the pack download, its checksum line and the `CARGO_PORTABLE_DATA` export.

On a connected host, stage the release and Linux header pack from the [GitHub Releases page](https://github.com/messense/cargo-portable/releases) in an empty directory. Replace `<version>` and `<pack-date>` with the release tags you want to pin (see [Pinned offline assets](../reference/environment.md#pinned-offline-assets) for target-specific offline archives). Run these commands from the project root:

```sh
set -eu
mkdir inputs
gh release download v<version> -R messense/cargo-portable -D inputs -p cargo-portable-x86_64-unknown-linux-gnu.tar.xz
gh release download data-<pack-date> -R messense/cargo-portable -D inputs -p cross-sysroot-data-<pack-date>-linux.tar.xz
cargo fetch --locked
```

Transfer the project, archives, pinned Rust toolchain with target `rust-std`, and populated Cargo home to the offline runner. Keep the expected SHA-256 digests from the release `.sha256` sidecars in trusted CI configuration, and replace each `<sha256>` placeholder below with the matching digest. Use a clean project checkout and a trusted `inputs` directory containing only the archives. An unpacked `parts/linux` marker takes precedence over the tarball.

```sh
set -eu
sha256sum -c <<'EOF'
<sha256>  inputs/cargo-portable-x86_64-unknown-linux-gnu.tar.xz
<sha256>  inputs/cross-sysroot-data-<pack-date>-linux.tar.xz
EOF
work=$(mktemp -d)
tar -xJf inputs/cargo-portable-x86_64-unknown-linux-gnu.tar.xz -C "$work"
export PATH="$work/cargo-portable-x86_64-unknown-linux-gnu:$PATH"
unset CARGO_PORTABLE_DATA CARGO_PORTABLE_DATA_URL CARGO_PORTABLE_DATA_UNVERIFIED
export CARGO_PORTABLE_DATA="$PWD/inputs"
export CARGO_PORTABLE_CACHE_DIR="$work/cache"
export CARGO_NET_OFFLINE=true
target=x86_64-unknown-linux-gnu.2.28
cargo portable prepare --offline --target "$target"
cargo portable build --frozen --release --target "$target"
```

Audit the executable with `cargo portable audit --target "$target" target/x86_64-unknown-linux-gnu/release/my-app`. Replace `my-app` with your binary name. Review [Linux runtime provenance](../explanation/trust-and-sdks.md#linux-runtime-provenance) before packaging it. Enforce network isolation on the runner if build scripts must also stay offline.

## Use local assets or an internal mirror

Supply local archives for `prepare --offline`. To use an internal mirror, warm the cache while the mirror is reachable without `--offline`.

Choose the override that matches how you distribute offline assets:

- **Local header packs (`CARGO_PORTABLE_DATA`).** Verify local files yourself. The loader accepts custom tarballs and unpacked parts. Pinned tarballs populate the standard cache. Keep `CARGO_PORTABLE_DATA` set when using custom or unpacked packs.
- **Internal mirror (`CARGO_PORTABLE_DATA_URL`).** Set one or more comma-separated base URLs. `cargo-portable` verifies pinned SHA-256 digests and falls back to the next URL on mismatch. Set `CARGO_PORTABLE_DATA_UNVERIFIED=1` only when hosting custom modified header packs.
- **Target-specific archives.** For Windows MinGW, source-built musl, OpenHarmony, and portable Android, see [Pinned offline assets](../reference/environment.md#pinned-offline-assets).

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
