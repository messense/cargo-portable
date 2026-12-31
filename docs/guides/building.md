---
icon: lucide/hammer
---

# Build and pin targets

Run Cargo commands through `cargo portable` with `--target` to cross-compile, pin OS runtime baselines, keep versioned build outputs separate, audit outputs during builds, and embed dependency inventories. For full flag syntax, see the [CLI reference](../reference/cli.md#cargo-build-subcommands).

## Run Cargo build commands

Pass `--target` to any built-in Cargo build command (`build`, `check`, `clippy`, `test`, `run`, `rustc`, `doc`, `install`, or `bench`):

```sh
cargo portable build --release --target x86_64-unknown-linux-gnu.2.17
cargo portable check --target aarch64-unknown-linux-musl
cargo portable test --no-run --target aarch64-apple-darwin
cargo portable build --release --target universal2-apple-darwin
```

To use a third-party Cargo subcommand such as `cargo nextest`, place `--target` after the subcommand words:

```sh
cargo portable nextest run --target x86_64-unknown-linux-gnu.2.17
```

To select a specific `rustup` toolchain (for example nightly for [targets without prebuilt `std`](../reference/targets.md#targets-without-prebuilt-std)), place the toolchain selector before `portable`:

```sh
cargo +nightly portable build --target mips64-openwrt-linux-musl
```

To cross-compile and install a crate from crates.io or a local path, run `cargo portable install` from any directory:

```sh
cargo portable install --target x86_64-unknown-linux-musl ripgrep
```

## Check, lint, and compile tests without running them

Choose a target that supports test executables. [Apple static-library-only targets](../reference/targets.md#ios-static-libraries) support only `cargo portable build`.

```sh
TARGET=aarch64-unknown-linux-musl

cargo portable check --target "$TARGET" --tests
cargo portable clippy --target "$TARGET" --all-targets -- -D warnings
cargo portable test --target "$TARGET" --no-run
```

Use `check --tests` to type-check test code without linking test binaries. Use `clippy --all-targets` to lint all Cargo targets in the selected packages, including examples and benchmarks, for the same platform. `-D warnings` makes warnings fail the check.

Both commands still run build scripts on the host. Native dependencies may need a C or C++ compiler, target headers, or an SDK even at this stage.

Use `test --no-run` to compile and link the test binaries without a runner. To execute them, omit `--no-run` on a compatible host or [configure a runner](emulators.md).

## Pin minimum OS runtime versions

Append a version suffix to `--target` to target an older OS release:

```sh
# Linux glibc 2.17 (manylinux2014)
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17

# FreeBSD 15 and NetBSD 10.1
cargo portable build --release --target x86_64-unknown-freebsd.15
cargo portable build --release --target x86_64-unknown-netbsd.10.1

# OpenBSD 8.0 (requires nightly and rust-src)
cargo +nightly portable build --release --target x86_64-unknown-openbsd.8.0

# macOS 13.0
cargo portable build --release --target aarch64-apple-darwin.13.0
```

Without a suffix, `cargo-portable` uses each target's default minimum baseline. See [Supported targets](../reference/targets.md#version-suffixes) for every supported suffix format and default baseline, and [Portability baselines and audit limits](../explanation/portability-and-abi.md) for what version pins guarantee.

## Inspect prerequisites for a project

Before running a cross-build in a repository with native crates, run `cargo portable doctor --project` to inspect Cargo metadata, `pkg-config` search paths, `bindgen` setup, and optional `--native-prefix` libraries:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17 --project \
  --native-prefix /opt/deps/aarch64
```

Add `--manifest-path path/to/Cargo.toml` when running outside the project root, or `--json` for CI scripts.

## Keep versioned builds isolated

By default, Cargo writes every version of a target to `target/<triple>/`, so building `.2.17` after `.2.34` overwrites previous artifacts. Pass `--isolated` to keep outputs separated by target spec:

```sh
cargo portable build --isolated --audit --target x86_64-unknown-linux-gnu.2.17
cargo portable build --isolated --audit --target x86_64-unknown-linux-gnu.2.34
```

The first build lands under `target/cargo-portable/isolated/x86_64-unknown-linux-gnu.2.17/x86_64-unknown-linux-gnu/debug/`. `--target-dir` or `CARGO_TARGET_DIR` replaces the leading `target/`. When you pass multiple targets in one command, they share a directory keyed by the sorted set of deployment targets. Run separate commands for different version pins of the same triple.

## Audit outputs during builds

Pass `--audit` to verify every executable and shared library Cargo reports after the build succeeds, including cached outputs and merged `universal2` binaries:

```sh
cargo portable build --release --audit --target aarch64-unknown-linux-gnu.2.17
```

`--audit` skips host build scripts, proc macros, and static archives except for [iOS and Apple static libraries](auditing.md#audit-ios-and-apple-static-archives) (which are always checked during `build`).

If you ship prebuilt Linux shared libraries that Cargo doesn't report, [check their glibc requirements separately](auditing.md#check-prebuilt-linux-libraries-without-a-sysroot).

Diagnostics go to stderr, and failed checks return a nonzero exit status. With `--message-format=json`, stdout remains Cargo's JSON stream, so check the command exit status in CI even when Cargo reports `build-finished` success. See [Audit binaries for portability](auditing.md) for standalone, recursive, and diff auditing.

## Embed Rust dependencies with `cargo-auditable`

Install [cargo-auditable](https://crates.io/crates/cargo-auditable) and run `auditable build` to embed the Rust dependency tree in a cross-compiled binary:

```sh
cargo install cargo-auditable
cargo portable auditable build --release --target aarch64-unknown-linux-gnu.2.17
```

Run `cargo portable audit` as a separate step to check architecture and glibc requirements. Passing `--audit` to `auditable build` forwards it to `cargo build`, which rejects it:

```sh
cargo portable audit --target aarch64-unknown-linux-gnu.2.17 \
  target/aarch64-unknown-linux-gnu/release/hello
```

## Resolve strict linker warnings

`rustc` reports linker wrapper notes through the `linker_messages` lint, so `RUSTFLAGS=-Dlinker-messages` or `CARGO_BUILD_WARNINGS=deny` can fail a build when a wrapper prints a note. Keep `CARGO_PORTABLE_VERBOSE` unset and fix the source of the note:

- **32-bit ARM with glibc before 2.23:** The wrapper rewrites `-z now` to lazy binding to prevent a loader crash. Set `-Crelro-level=partial` and remove explicit `-z now`, or target glibc 2.23 or newer for full RELRO.
- **MinGW targets:** The wrapper ignores ELF-only flags (`-z nodelete`, `-z now`, `-z relro`, `-z noexecstack`) with a warning. Scope them to Linux ELF targets because `cfg(target_env = "gnu")` also matches Windows GNU.
- **Linker fallback notes:** Remove an unsupported `-fuse-ld=` flag or choose a linker supported by that target.

## Related guides

Continue with these guides to speed up linking or run cross-compiled outputs:

- Speed up linking with `mold` or `wild` or build with PGO in [Use faster linkers and PGO](linkers-and-pgo.md).
- Execute cross-compiled binaries and tests under QEMU, Wine, or Wasmtime in [Run and test under emulators](emulators.md).
