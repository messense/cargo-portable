---
icon: lucide/circle-play
---

# GitHub Action (`setup-cargo-portable`)

Reference for inputs, outputs, environment variables, cache keys, and runner requirements of [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable). For workflow examples, see [Cross-compile in GitHub Actions](../integrations/github-actions.md).

## Inputs

| Input | Default | Description |
| --- | --- | --- |
| `version` | `0.11.1` | Exact stable release version (with or without leading `v`), or `latest` (queries the public GitHub API and skips data packs, drafts, and prereleases). |
| `sha256` | empty | Optional additional trusted SHA-256 digest for the host archive. The action always checks the release `.sha256` sidecar before extraction and verifies the binary version. |
| `attestation` | `true` | Verify provenance against the tagged release workflow using `gh attestation verify`. Releases before 0.7.0 lack attestations. |
| `targets` | empty | Comma-, space-, or newline-separated `cargo-portable` target specs. Deployment suffixes are stripped for `rustup target add`, and `universal2-apple-darwin` installs both macOS targets. |
| `clang` | `auto` | Selects the compiler. `auto` checks `CLANG`, then versioned Clang 24 down to 16, then `clang`. Pass a major version such as `20` for `clang-20`, an executable path, or `false` to leave the environment unchanged. Missing default or numbered packages are installed via `apt` where available (requires root or passwordless `sudo`). |
| `prepare` | `false` | Requires `targets` when enabled. `true` selects the best available preparation mode; `sysroot` warms sysroots only; `headers` and `cxx` require native `prepare` support and fail if unavailable. |
| `cache` | `false` | Restores `CARGO_PORTABLE_CACHE_DIR` before preparation and saves it after a successful job via `actions/cache` v5. Use only with trusted caches. |

## Outputs

| Output | Value |
| --- | --- |
| `version` | Installed `cargo-portable` version without a leading `v`. |
| `path` | Absolute path to the installed `cargo-portable` binary. |
| `cache-dir` | `CARGO_PORTABLE_CACHE_DIR` path configured for subsequent steps. |
| `cache-hit` | Exact `actions/cache` hit (`true` on exact hit, empty on miss or when `cache` is disabled). |

## Exported environment

Subsequent job steps inherit:

- `PATH` (prepended with the directory containing `cargo-portable`)
- `CARGO_PORTABLE_CACHE_DIR`
- `CLANG` (when managed by the action)

## Cache key composition

When `cache: 'true'` is set, the cache key includes:

- Host OS and architecture
- Archive digest
- `cargo-portable` version
- `rustc` identity
- Managed compiler
- Sorted target specs
- Preparation mode

The cache excludes Cargo dependencies, `target/` build outputs, and `rustup` toolchains. Cache Cargo dependencies separately (for example with `Swatinem/rust-cache`).

## Runner requirements

Workflows using `setup-cargo-portable` have these runner requirements:

- **Supported runners:** `x64` and `ARM64` on glibc Linux, macOS, and Windows.
- **Required tools on runner:** Bash, `curl`, Python 3.9+ with `lzma` (`python` on Windows, `python3` elsewhere), `rustup`, an active Rust toolchain, and GitHub CLI (`gh`) for attestation verification.
- **Authentication:** Uses the job's default `github.token` to verify build attestations. Needs no extra permissions or personal token.
- **Bundled Clang and pinned Rust versions:** On GNU/Linux and macOS, [bundled Clang](compilers.md#bundled-clang-and-embedded-headers) requires LLVM 23.1 from the active Rust toolchain (Rust 1.99 and 1.100). With another LLVM version, pass a system compiler such as `clang: '20'` for C/C++ builds. Pure Rust builds do not require Clang.
- **Third-party SDKs:** Configure macOS `SDKROOT` before building. MSVC targets require an SDK before preparation unless the installed CLI supports `CARGO_PORTABLE_ACCEPT_MSVC_LICENSE` and you set it to `true` on the action step. This opt-in applies to native `prepare` modes (`true`, `headers`, `cxx`), never `sysroot`.
