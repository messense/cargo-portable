# First steps

This guide walks through checking your host environment, running a cross-compilation build, and auditing the resulting binary.

## Choose a Rust target

Pass `--target` directly to `cargo portable`. If the active `rustup` toolchain publishes that target and it is not installed yet, `cargo-portable` runs `rustup target add` automatically on first use. Pass `--offline` or set `CARGO_NET_OFFLINE=true` to disable automatic target installation.

## Check prerequisites with doctor

Before building, run `cargo portable doctor` for your target spec:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

`doctor` checks `rustc`, `rust-lld`, the Rust target library, deployment baseline, SDKs, and the cache path without downloading assets or modifying the cache. It exits nonzero when a blocker is found and suggests fixes. Missing `clang` or `libc++` support only affects crates with native C or C++ dependencies.

To inspect a Cargo project's native dependencies, `pkg-config` search paths, `bindgen` setup, and optional `--native-prefix` libraries as well, add `--project`:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17 --project \
  --native-prefix /opt/deps/aarch64
```

Add `--manifest-path path/to/Cargo.toml` when running outside the project root, or `--json` for machine-readable output. See [`cargo portable doctor`](../reference/cli.md#cargo-portable-doctor) for JSON fields and metadata behavior.

## Discover supported targets

List all supported targets and see which Rust standard libraries are installed in your active toolchain:

```sh
cargo portable targets
```

`targets` lists every supported mapping even when the active toolchain lacks its standard library. **Installed** means Rust has the target library directory, not that optional SDKs or native compilers are ready. Pass `--json` for structured output (see [`cargo portable targets`](../reference/cli.md#cargo-portable-targets)).

## Run a cross-build

Pass `--target` to `cargo portable build` with an optional version suffix to pin the minimum OS runtime version:

```sh
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

Add `--audit` to check the produced binary immediately after Cargo finishes:

```sh
cargo portable build --release --audit --target aarch64-unknown-linux-gnu.2.17
```

## Audit the binary directly

Verify the target architecture and minimum glibc version of any compiled binary on any host:

```console
$ cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/hello
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.17 (GLIBC_2.17 from libc.so.6)
```

## Next steps

- Learn about Cargo subcommands, version pinning, `--isolated`, faster linkers, and emulators in [Building and running](../guides/building.md).
- Configure C and C++ dependencies in [C and C++ dependencies](../guides/c-and-cpp.md).
- Set up CI workflows in [GitHub Actions](../guides/integration/github-actions.md).
