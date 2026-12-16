# GitHub Actions

Use [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) in GitHub Actions to verify and install a `cargo-portable` release, add Rust targets to your active toolchain, configure Clang, and warm and cache sysroots.

## Basic workflow

Save this workflow as `.github/workflows/cross-build.yml` to cross-compile for Linux ARM64 with a glibc 2.17 baseline on an Ubuntu runner:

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
      - uses: messense/setup-cargo-portable@main
        with:
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

Run `messense/setup-cargo-portable` after `actions/checkout` and Rust toolchain setup so `rust-toolchain.toml` is active when targets are added. No GitHub token is required.

## Pinning the release and auditing the binary

Pin both the `cargo-portable` version and the host archive SHA-256 digest, then audit the compiled binary in CI:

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
      - uses: messense/setup-cargo-portable@main
        with:
          version: '0.5.1'
          sha256: 5e771e6d217f6344d596f542dd4ff801535d089e6cd4af7dcbd0c3df0979bf69
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
      # Replace my-app with the binary name from Cargo.toml.
      - run: cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/my-app
```

## Cross-build matrix

Build pure Rust targets across Linux musl, macOS universal2, and Windows GNU from a single Ubuntu runner, skipping Clang setup with `clang: 'false'`:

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
      - uses: messense/setup-cargo-portable@main
        with:
          targets: ${{ matrix.target }}
          clang: 'false'
          cache: 'true'
      - run: cargo portable build --release --target "${{ matrix.target }}"
```

## Action inputs

| Input | Default | Description |
| --- | --- | --- |
| `version` | `0.5.1` | Exact stable release version (with or without leading `v`), or `latest` (queries the public GitHub API and skips data packs, drafts, and prereleases). |
| `sha256` | empty | Optional additional trusted SHA-256 digest for the host archive. The action always checks the release `.sha256` sidecar before extraction and verifies the binary version. |
| `targets` | empty | Comma-, space-, or newline-separated `cargo-portable` target specs. Deployment suffixes are stripped for `rustup target add`, and `universal2-apple-darwin` installs both macOS targets. |
| `clang` | `auto` | Compiler selection: `auto` checks `CLANG`, then versioned Clang 24 down to 16, then `clang`; pass a major version such as `20` for `clang-20`, an executable path, or `false` to leave the environment unchanged. Missing default or numbered packages are installed via `apt` where available (requires root or passwordless `sudo`). |
| `prepare` | `false` | Requires `targets` when enabled. `true` picks the best available preparation mode; `sysroot` warms sysroots only; `headers` and `cxx` require native `prepare` support and fail if unavailable. |
| `cache` | `false` | Restores `CARGO_PORTABLE_CACHE_DIR` before preparation and saves it after a successful job via `actions/cache` v5. Only use trusted caches. |

## Action outputs and environment

`setup-cargo-portable` exports these outputs:

| Output | Value |
| --- | --- |
| `version` | Installed `cargo-portable` version without a leading `v`. |
| `path` | Absolute path to the installed `cargo-portable` binary. |
| `cache-dir` | `CARGO_PORTABLE_CACHE_DIR` path configured for subsequent steps. |
| `cache-hit` | Exact `actions/cache` hit (`true` on exact hit, empty on miss or when `cache` is disabled). |

Subsequent job steps inherit `PATH`, `CARGO_PORTABLE_CACHE_DIR`, and `CLANG` (when managed by the action).

The cache key includes the host OS and architecture, archive digest, `cargo-portable` version, `rustc` identity, managed compiler, sorted target specs, and preparation mode. It excludes Cargo dependencies, `target/` build outputs, and `rustup` toolchains, so cache Cargo dependencies separately (for example with `Swatinem/rust-cache`).

## Host requirements and SDKs

- **Supported runners**: x64 and ARM64 on glibc Linux, macOS, and Windows.
- **Runner tools**: Bash, `curl`, Python 3.9+ with `lzma` (`python` on Windows, `python3` elsewhere), `rustup`, and an active Rust toolchain.
- **Third-party SDKs**: configure macOS `SDKROOT` or Windows MSVC SDKs (including license acceptance) in separate steps before building.

See [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) for release compatibility notes and additional examples.
