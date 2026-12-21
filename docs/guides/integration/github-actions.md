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
      - uses: messense/setup-cargo-portable@dfcc66289a2ea28690d5c7132cfdb337d13951ba
        with:
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

Run `messense/setup-cargo-portable` after checkout and Rust toolchain setup so `rust-toolchain.toml` is active when targets are added. The action uses the job's `github.token` to verify the archive's build attestation. It needs no extra permissions or personal token.

## Pinning the release and auditing the binary

The action commit pins the installer code. Pin the tool version and archive SHA-256 separately. This digest is for the **x86_64 GNU/Linux runner**, even though the output runs on ARM64. When changing runner architecture or release, review the matching [release assets](https://github.com/messense/cargo-portable/releases/tag/v0.9.0) and update the digest.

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
      - uses: messense/setup-cargo-portable@dfcc66289a2ea28690d5c7132cfdb337d13951ba
        with:
          version: '0.9.0'
          sha256: 7619751bc72d26ef2bd47695336b42578dc74c053dffb33be2f4d226c5ab32a9
          targets: aarch64-unknown-linux-gnu.2.17
          prepare: 'true'
          cache: 'true'
      - run: cargo fetch --locked
      - run: cargo portable build --frozen --release --target aarch64-unknown-linux-gnu.2.17
      # Replace my-app with the binary name from Cargo.toml.
      - run: cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/my-app
```

The setup and fetch steps need network access. `--frozen` keeps Cargo and cargo-portable offline during the build and requires an up-to-date lockfile. For an air-gapped runner, transfer the verified executable, Rust toolchain including target libraries, Cargo dependencies and [prepared caches](../offline-and-cache.md) before starting the job. Use `prepare: cxx` for bundled libc++.

To embed a dependency inventory, install [cargo-auditable](../building.md#embedding-rust-dependencies-with-cargo-auditable) before going offline and use `cargo portable auditable build --frozen --release --target aarch64-unknown-linux-gnu.2.17`. Keep the separate `cargo portable audit` step for ABI checks. `cargo portable --licenses` prints the tool's bundled third-party notices; collect your application's dependency notices separately.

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
      - uses: messense/setup-cargo-portable@dfcc66289a2ea28690d5c7132cfdb337d13951ba
        with:
          targets: ${{ matrix.target }}
          clang: 'false'
          cache: 'true'
      - run: cargo portable build --release --target "${{ matrix.target }}"
```

## Action inputs

| Input | Default | Description |
| --- | --- | --- |
| `version` | `0.9.0` | Exact stable release version (with or without leading `v`), or `latest` (queries the public GitHub API and skips data packs, drafts, and prereleases). |
| `sha256` | empty | Optional additional trusted SHA-256 digest for the host archive. The action always checks the release `.sha256` sidecar before extraction and verifies the binary version. |
| `attestation` | `true` | Verify provenance against the tagged release workflow using `gh attestation verify`. Versions before 0.7.0 lack attestations. |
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
- **Runner tools**: Bash, `curl`, Python 3.9+ with `lzma` (`python` on Windows, `python3` elsewhere), `rustup`, an active Rust toolchain, and GitHub CLI for attestation verification.
- **Pinned Rust versions**: On GNU/Linux and macOS, [bundled Clang](../c-and-cpp.md#bundled-clang) needs LLVM 23.1 from the active Rust toolchain (Rust 1.99 and 1.100). Check `rustc -vV`. With another LLVM version, select a system compiler such as `clang: '20'` for C dependencies. Pure Rust builds do not require bundled Clang. `clang: 'false'` skips the action's compiler setup; cargo-portable still discovers compilers normally.
- **Third-party SDKs**: configure macOS `SDKROOT` or Windows MSVC SDKs (including license acceptance) in separate steps before building.

See [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) for release compatibility notes and additional examples.
