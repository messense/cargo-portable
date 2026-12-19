# First steps

This guide walks through checking your host environment, running a cross-compilation build, and auditing the binary.

## Choose a Rust target

Pass the target directly to `cargo portable`. If the selected rustup toolchain publishes the target but it is not installed, `cargo-portable` runs `rustup target add` on first use. The target stays installed for that toolchain, including when you use plain Cargo. Pass `--offline`, or set `CARGO_NET_OFFLINE=true`, to prevent automatic installation.

## Check prerequisites with doctor

Before building, run `cargo portable doctor` for your target spec:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

`doctor` checks `rustc`, `rust-lld`, the Rust target library, deployment baseline, SDKs, and the cache path. It exits nonzero when a blocker is found and suggests fixes. Missing `clang` or incompatible `libc++` support only affects crates with native C or C++ dependencies.

To inspect a Cargo project's native dependencies as well, add `--project`:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17 --project \
  --native-prefix /opt/deps/aarch64 --json
```

Add `--manifest-path path/to/Cargo.toml` with `--project` when running outside the project root.

`doctor --project` runs `cargo metadata --frozen` for the target without executing build scripts. If Cargo needs a lockfile or uncached sources, `doctor` falls back to workspace declarations and warns that the results are incomplete. Run `cargo fetch` to enable the full check.

With `--project`, `doctor` inspects native dependencies, checks the target's `pkg-config` search paths, and flags `bindgen` configuration problems. When you pass `--native-prefix`, it checks headers, library architectures (including ELF objects in static archives), and shared library glibc requirements. These project checks are advisory because Cargo metadata cannot determine which libraries a build script will use.

With or without `--project`, `--json` prints one object with `ok` and a `checks` array. Each entry has a `check` identifier, `message`, `target` (`null` for host checks), and `level` (`ok`, `info`, `optional`, `warning`, or `blocker`). Only blockers set `ok` to `false` and cause a nonzero exit status.

## Discover supported targets

List all supported Rust-to-clang mappings and see which Rust standard libraries are installed:

```sh
cargo portable targets
cargo portable targets --json
```

`targets` lists supported mappings even when the active Rust toolchain lacks the standard library. **Installed** means Rust has the target library directory, not that all SDKs or native tools are ready.

JSON output returns an array of objects with `target`, `installed` (boolean, or `null` if `rustc` could not be queried), and `mappings`. Each mapping has `rust`, `clang`, and `baseline` (a string or `null`). `universal2-apple-darwin` has two mappings. Use `doctor` to see which targets cargo-portable would install. Neither command installs targets.

Neither `targets` nor `doctor` builds the project, prepares a sysroot, writes to the cache, or downloads assets. The cache check inspects directory metadata without a write test. A later build can still download assets such as MinGW libraries or C headers.

## Run a cross-build

Pass `--target` to `cargo portable build` with an optional version suffix to pin the minimum OS runtime version:

```sh
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

You can also audit the produced binary immediately after Cargo finishes:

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
