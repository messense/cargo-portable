---
icon: lucide/workflow
---

# Cross-compile in GitHub Actions

Use [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) to install a verified `cargo-portable` release, add Rust targets, configure Clang, and cache sysroots in GitHub Actions workflows.

For the full list of action inputs, outputs, cache key fields, and runner requirements, see [GitHub Action (`setup-cargo-portable`) reference](../reference/github-action.md).

## Cross-compile a Linux ARM64 binary

Run `messense/setup-cargo-portable` after `actions/checkout` and Rust toolchain setup so `rust-toolchain.toml` is active when the action adds targets.

Save this workflow as `.github/workflows/cross-build.yml` to build for Linux ARM64 pinned to glibc 2.17 on an Ubuntu runner:

```yaml
name: Cross-build Linux ARM64
on: [push, pull_request]
permissions:
  contents: read
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v6
      - uses: dtolnay/rust-toolchain@stable
      - uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
        with:
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

## Prepare Windows MSVC targets

!!! warning
    Leave action caching off (`cache: 'false'`) unless you can store the fetched Microsoft SDK in the GitHub Actions cache under Microsoft's license terms.

The action runs `prepare` before the next workflow step. A later SDK install comes too late. If you accept the [Visual Studio Build Tools license](https://go.microsoft.com/fwlink/?LinkId=2327714), set consent on the action step only. Use `cargo-portable` 0.11.2 or newer.

```yaml
- uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
  env:
    CARGO_PORTABLE_ACCEPT_MSVC_LICENSE: 'true'
  with:
    version: latest
    targets: |
      x86_64-unknown-linux-gnu.2.28
      x86_64-pc-windows-msvc
      aarch64-pc-windows-msvc
    prepare: 'true'
```

For older releases or pinned SDK versions, keep all targets and set `prepare: 'false'`. If you accept the license, run these commands after setup and before building:

```sh
cargo portable fetch-msvc-sdk --accept-license --arch x86_64,aarch64
cargo portable prepare --target x86_64-unknown-linux-gnu.2.28 \
  --target x86_64-pc-windows-msvc --target aarch64-pc-windows-msvc
```

To [reuse an existing SDK](../guides/windows-msvc.md#reuse-an-existing-xwin-sdk), set `CARGO_PORTABLE_MSVC_SDK` for both preparation and builds instead.

## Pin the release checksum and audit the binary

Pin the action commit, `cargo-portable` version, and host archive SHA-256 separately, then build with `--frozen` and audit the resulting executable. The `sha256` digest below matches the **x86_64 GNU/Linux runner** even though the output targets ARM64. Replace `<version>` and `<host-archive-sha256>` with values from the [GitHub Releases page](https://github.com/messense/cargo-portable/releases) when changing runner architecture or version (see [GitHub Action (`setup-cargo-portable`) reference](../reference/github-action.md)).

```yaml
name: Build and audit Linux ARM64
on: [push, pull_request]
permissions:
  contents: read
jobs:
  build:
    runs-on: ubuntu-24.04
    steps:
      - uses: actions/checkout@v6
      - uses: dtolnay/rust-toolchain@stable
      - uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
        with:
          version: '<version>'
          sha256: <host-archive-sha256>
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo fetch --locked
      - run: cargo portable build --frozen --release --target aarch64-unknown-linux-gnu.2.17
      # Replace my-app with the binary name from Cargo.toml.
      - run: cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/my-app
```

Adjust the workflow for C++, dependency auditing, or air-gapped runners as needed:

- Set `prepare: cxx` if your crates compile C++ dependencies with bundled `libc++`.
- To embed a Rust dependency inventory, install [`cargo-auditable`](../guides/building.md#embed-rust-dependencies-with-cargo-auditable) before building offline, run `cargo portable auditable build --frozen --release --target ...`, and keep the separate `cargo portable audit` step.
- For air-gapped runners, transfer the verified `cargo-portable` binary, Rust toolchain with target libraries, Cargo dependencies, and [prepared caches](../guides/offline-and-cache.md) before the job starts.

## Build a pure Rust cross-build matrix

Build Linux musl, macOS `universal2`, and Windows GNU binaries from one Ubuntu runner while skipping Clang setup with `clang: 'false'`:

```yaml
name: Cross-compile pure Rust
on: [push, pull_request]
permissions:
  contents: read
jobs:
  build:
    runs-on: ubuntu-24.04
    strategy:
      matrix:
        target:
          - x86_64-unknown-linux-musl
          - universal2-apple-darwin
          - x86_64-pc-windows-gnu
    steps:
      - uses: actions/checkout@v6
      - uses: dtolnay/rust-toolchain@stable
      - uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
        with:
          targets: ${{ matrix.target }}
          clang: 'false'
          cache: 'true'
      - run: cargo portable build --release --target "${{ matrix.target }}"
```

Cache Cargo dependencies separately (for example with `Swatinem/rust-cache`). The `setup-cargo-portable` `cache` input caches only `CARGO_PORTABLE_CACHE_DIR`.
