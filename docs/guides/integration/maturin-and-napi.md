# Plain Cargo, maturin, and napi-rs

When an external tool invokes `cargo` directly, export `cargo-portable`'s target-scoped environment variables with `cargo portable env` instead of wrapping the command with `cargo portable`.

## Exporting environment variables

`cargo portable env` prepares the sysroot and wrappers and prints shell commands to configure plain `cargo`, CMake, `bindgen`, and Autotools:

```sh
cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell | --json] [--cmake] [--bindgen] [--manifest-path <path>]
```

Evaluate the output in your shell before running `cargo` or a wrapper tool:

```sh
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
cargo build --release --target aarch64-unknown-linux-gnu
```

`env` runs `rustup target add` for missing published targets before printing the environment variables.

The wrappers keep the compiler selected at setup. After changing `CLANG`, switching Rust toolchains, or cleaning the cache, rerun `cargo portable env` in a fresh shell and evaluate its output before rebuilding. Changing `CLANG` alone does not invalidate Cargo's native build outputs.

Supported shell formats are `sh` (default), `fish`, and `powershell` (`pwsh`).

- Pass `--cmake` to export `CMAKE_TOOLCHAIN_FILE_<target>` for `cmake-rs`, preventing CMake's `find_path` and `find_library` from selecting host headers or libraries.
- Pass `--bindgen` to export `BINDGEN_EXTRA_CLANG_ARGS_<target>` with the target and header pack flags for `bindgen`.
- Pass `--native-prefix <dir>` to add a target dependency installation (`include`, `lib`, `lib64`, and `pkgconfig` directories) without modifying the generated sysroot.
- For Autotools projects that run `configure --host=$TARGET`, `cargo portable env` (except MSVC and WASI) prepends target-prefixed tools such as `aarch64-unknown-linux-gnu-gcc` to `PATH`. Unprefixed tools such as `gcc` still build for the host.

To prepare a sysroot and print its cached path without exporting environment variables, run:

```sh
cargo portable sysroot --target aarch64-unknown-linux-gnu.2.17
```

## Using JSON from a script

Use `--json` instead of parsing shell commands. For example, this Python script keeps the caller's tools on `PATH` and applies the changes only to the build:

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

## Python wheels with maturin

### manylinux wheels (glibc)

Build a `manylinux2014` (`glibc 2.17`) wheel for `aarch64` from any host:

```sh
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
maturin build --release --target aarch64-unknown-linux-gnu --compatibility manylinux2014
```

### musl shared libraries and musllinux wheels

On static-default musl targets such as `x86_64`, disable static CRT linking so `rustc` emits a `cdylib`. The [dynamic-default targets](../../reference/targets.md#dynamic-musl-targets) (`riscv64gc`, `loongarch64`, `powerpc64`) already use this mode. Dynamic links use `libc.musl-<arch>.so.1` and executables load `/lib/ld-musl-<arch>.so.1`. The unwinder still links statically, so wheels need no bundled `libgcc_s`:

```sh
eval "$(cargo portable env --target x86_64-unknown-linux-musl)"
RUSTFLAGS="-C target-feature=-crt-static" \
  maturin build --release --target x86_64-unknown-linux-musl --compatibility musllinux_1_2
```

Linking a shared library through `cargo portable cc -shared` also links musl dynamically, while C executables remain static.

## Node.js addons with napi-rs

Pass the glibc version suffix to `cargo portable env` and pass the plain Rust triple to `napi build`. The `napi` CLI invokes `cargo metadata` directly, so setting `CARGO=cargo-portable` alone does not strip a version suffix there:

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
