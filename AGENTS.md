# Agent guidance

`cargo-portable` cross-compiles Rust and C/C++ dependencies for Linux, macOS, Windows, BSDs, illumos, Solaris, WASI, iOS, and Android using only `rustup`, with no Docker, `gcc`, or prebuilt cross sysroots. Read the relevant section of `ARCHITECTURE.md` before changing a target family, and update it when behavior or module paths change. Add a line under `## Unreleased` in `CHANGELOG.md` for user-facing changes.

## Commands

Checks from the `lint` job in `.github/workflows/ci.yml`:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked                      # set CARGO_PORTABLE_DATA=<pack dir> for C/C++ tests
cargo test --locked -p cross-sysroot --examples
cargo test --locked -p cargo-portable --features self-update self_update
python3 -I scripts/test-macos-runtime.py
```

- Run additional CI checks when touching their areas: `python -m zensical build --clean --strict` (`docs`), `python3 -I scripts/test-publish-header-pack.py` (`pack`), `cargo check --workspace --locked` on the MSRV in `Cargo.toml` (`msrv`), `bash scripts/ci-android.sh` (`android`), and optional Cargo features (`self-update`, `embedded-clang`, `embedded-headers`, `embedded-notices`).
- Run one integration suite with `cargo test -p cargo-portable --test <suite> [filter]`. Missing `rustup` targets or `clang` cause many tests to return early, so verify which tests ran instead of trusting a green pass.
- End-to-end fixture tests require a release build (`cargo build --release --locked`) and `scripts/ci-test.sh build|run` (see the script header for narrowing env vars, and `.agents/setup` for Debian provisioning).

## Workspace layout

- Keep the workspace at two crates: `crates/cross-sysroot` (sysroot generation and caching, where `build.rs` hashes `src/` to invalidate stale caches automatically) and `crates/cargo-portable` (library API, CLI, and multi-call wrapper binary dispatched by `argv[0]`).
- Export only target-scoped env vars during builds so host build scripts and proc macros keep the host toolchain.
- `tests/fixtures/` and `tests/corpus/` are standalone Cargo projects excluded from the workspace.

## Engineering rules

- **Keep entrypoints thin and modules focused.** Place new CLI flags, subcommands, target-family logic, and integration tests in focused submodules instead of growing large files. Split a module when it takes on a second responsibility.
- **Keep one source of truth.** Share config loading, binary and archive parsing, linker selection, and audit checks across code paths rather than duplicating them. Separate format parsing from policy rules and CLI presentation. Confine process-wide environment mutation to single-threaded CLI startup.
- **Respect crate and dependency boundaries.** Keep library code free of CLI output and exit codes. Centralize shared dependencies and lints in the root `Cargo.toml` and shared env var names in each crate's `env_vars` module. Prefer workspace parsers over hand-rolled ones. Preserve existing public library re-exports, CLI flags, output formats, and wrapper config compatibility.
- **Write cross-host code and tests.** Support Linux, macOS, and Windows. Avoid OS-specific tool paths, handle case-insensitive filesystems and paths with spaces, and probe compiler target support rather than assuming a full-backend Clang.
- **Regenerate pinned data with scripts.** Never hand-edit vendored ABI data, stub tables, or checksum-pinned assets. Use the scripts under `scripts/`, and publish new header packs before updating pins.
