---
icon: lucide/plug
---

# Integrate plain Cargo, maturin, and napi-rs

When an external build tool invokes `cargo` directly, export `cargo-portable`'s target-scoped environment variables with `cargo portable env` instead of wrapping the command with `cargo portable`.

For all `cargo portable env` flags, shell formats, and `--json` output fields, see [`cargo portable env`](../reference/cli.md#cargo-portable-env). For why wrappers bake compiler and cache paths at export time, see [Wrapper baking in `cargo portable env`](../explanation/how-it-works.md#wrapper-baking-in-cargo-portable-env).

## Export environment variables for plain Cargo

Evaluate `cargo portable env` in your shell before invoking `cargo`:

```sh
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
cargo build --release --target aarch64-unknown-linux-gnu
```

Add `--cmake`, `--meson`, `--bindgen`, or `--native-prefix <dir>` if your project uses CMake, Meson, `bindgen`, or prebuilt target libraries. Pass `--shell fish` or `--shell powershell` for non-POSIX shells.

After changing `CLANG`, switching Rust toolchains, cleaning the cache, or editing a `--native-prefix` directory, rerun `cargo portable env` in a fresh shell before rebuilding.

To prepare a sysroot and print its cached path without exporting environment variables:

```sh
cargo portable sysroot --target aarch64-unknown-linux-gnu.2.17
```

## Consume `env --json` from a build script

Use `--json` instead of parsing shell output when orchestrating builds from Python or another scripting language:

```python
import json
import os
import subprocess

target = "aarch64-unknown-linux-gnu"
config = json.loads(subprocess.check_output(
    ["cargo", "portable", "env", "--json", "--target", target + ".2.17"]
))
env = {**os.environ, **config["env"]}
env["PATH"] = os.pathsep.join([
    *config["path_prepend"], *os.get_exec_path(), *config["path_append"]
])
subprocess.run(["cargo", "build", "--target", target], env=env, check=True)
```

## Build Python wheels with `maturin`

### Build manylinux wheels (glibc)

Build a `manylinux2014` (glibc 2.17) wheel for `aarch64` from any host:

```sh
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
maturin build --release --target aarch64-unknown-linux-gnu --compatibility manylinux2014
```

### Build musllinux wheels and musl shared libraries

On static-default musl targets such as `x86_64`, disable static CRT linking so `rustc` emits a `cdylib` (the [dynamic-default targets](../reference/targets.md#dynamic-musl-targets) already link dynamically). Dynamic musl links against `libc.musl-<arch>.so.1` while keeping the unwinder static, so wheels need no bundled `libgcc_s`:

```sh
eval "$(cargo portable env --target x86_64-unknown-linux-musl)"
RUSTFLAGS="-C target-feature=-crt-static" \
  maturin build --release --target x86_64-unknown-linux-musl --compatibility musllinux_1_2
```

Linking a shared library through `cargo portable cc -shared` also links musl dynamically, while C executables remain static.

## Build Node.js addons with `napi-rs`

Pass the glibc version suffix to `cargo portable env` and the plain Rust triple to `napi build` (`napi` runs `cargo metadata` directly, so setting `CARGO=cargo-portable` alone does not strip a version suffix there):

```sh
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
napi build --platform --release --target aarch64-unknown-linux-gnu
```

For static-default musl targets, disable static CRT linking so `rustc` can build the addon `cdylib`:

```sh
eval "$(cargo portable env --target x86_64-unknown-linux-musl)"
RUSTFLAGS="-C target-feature=-crt-static" \
  napi build --platform --release --target x86_64-unknown-linux-musl
```

For `windows-gnu` targets, `napi-rs` may also require `LIBNODE_PATH` pointing to a directory containing `libnode.dll` and a matching `libnode.dll.a` import library. Scope ELF linker flags such as `-Wl,-z,nodelete` to Linux in `.cargo/config.toml` because `cfg(target_env = "gnu")` matches MinGW targets too.
