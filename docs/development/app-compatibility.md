---
icon: lucide/flask-conical
---

# Application compatibility

The [application compatibility workflow](https://github.com/messense/cargo-portable/blob/main/.github/workflows/app-compatibility.yml) runs on Mondays at 04:23 UTC and on manual dispatch, separately from pull request CI. It cross-compiles and smoke-tests real published crates from crates.io.

Its GitHub Actions job summary shows each build, target audit, and smoke test result. Download the `app-compatibility` workflow artifact for the full Markdown report, JSON results, and per-command logs.

## Running locally

Reproduce the suite from a repository checkout on x86-64 Ubuntu 24.04 with stable Rust:

```sh
sudo apt-get install clang-20 qemu-user libc6-arm64-cross libgcc-s1-arm64-cross
rustup target add aarch64-unknown-linux-gnu x86_64-unknown-linux-musl aarch64-apple-darwin
cargo build --locked --release -p cargo-portable
CLANG=/usr/bin/clang-20 python3 scripts/check-apps.py
cat target/app-compatibility/report.md
```

## How cases are evaluated

The [case list](https://github.com/messense/cargo-portable/blob/main/scripts/check-apps.py) pins crates.io versions and defines the expected outcome for each case:

- Each case builds with `cargo portable install --locked --debug` using the crate's published lockfile and a fresh install root.
- Linux smoke tests verify runtime behavior, such as a numbered `ripgrep` match, a known BLAKE3 digest, or creating a SQLite database.
- Linux GNU runs audit the binary against the glibc 2.17 baseline and execute under QEMU using the installed AArch64 glibc runtime.
- Linux musl runs execute natively without a target audit.
- macOS cases run a cross-build and Mach-O audit only.

Default `sqlx` requires a target OpenSSL build. The suite expects only its known missing-OpenSSL diagnostic, so a passing default run counts as an improvement. A separate SQLite-only `sqlx` build must pass and does not test TLS, MySQL, or PostgreSQL.

Unexpected failures mark the affected rows as regressions and fail the workflow after all cases finish. Inspect the command logs for transient network or toolchain errors before attributing a failure to `cargo-portable`. Review version pins, smoke checks, and expected outcomes together when updating `scripts/check-apps.py`.
