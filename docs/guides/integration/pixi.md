---
icon: lucide/package
---

# Manage native dependencies with Pixi

Use [Pixi](https://pixi.sh/) to install target libraries from conda-forge and pass their installation directory to cargo-portable with [`--native-prefix`](../c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix). This example builds a Rust project that uses OpenSSL and ALSA for both x86-64 and ARM64 Linux.

Start on x86-64 Linux with Bash, Pixi 0.87.0 or later, rustup and [cargo-portable](../../getting-started/installation.md). Run the commands from the directory that contains `Cargo.toml`.

## Separate host tools from target libraries

Create `pixi.toml` next to `Cargo.toml`. Replace the packages under `[dependencies]` with the native libraries your project needs. Keep the environment names `x64` and `arm64` aligned with the named platforms so each target gets its own installation directory.

```toml
[workspace]
name = "portable-demo"
requires-pixi = ">=0.87.0"
channels = ["conda-forge"]
platforms = [
  "linux-64",
  { name = "x64", subdir = "linux-64", glibc = "2.17", linux = "5.10" },
  { name = "arm64", subdir = "linux-aarch64", glibc = "2.17", linux = "5.10" },
]

[dependencies]
openssl = ">=3,<4"
alsa-lib = "*"

[environments]
x64 = { platforms = ["x64"] }
arm64 = { platforms = ["arm64"] }

[environments.default]
no-default-feature = true
platforms = ["linux-64"]
dependencies = { pkg-config = "*", jq = "*" }

[environments.default.tasks]
build = "bash build.sh"
```

## Build from the host environment

Keep the default environment active so `pkg-config` and `jq` run on the host. Install the target environment without activating it. Running `pixi run -e arm64` on x86-64 can put ARM64 executables on the host's `PATH` and cause `Exec format error`.

Save this task as `build.sh` next to `pixi.toml`. It reads the target prefix and glibc version from Pixi so you don't need to hard-code the installation path or repeat the version in the build command.

```bash
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  x64) arch=x86_64 ;;
  arm64) arch=aarch64 ;;
  *) echo 'usage: pixi run --locked build x64|arm64' >&2; exit 2 ;;
esac

"$PIXI_EXE" install --locked -e "$1" --platform "$1"
info=$("$PIXI_EXE" info --json | jq -ec --arg name "$1" '
  .environments_info[] | select(.name == $name and .selected_platform.name == $name)')
prefix=$(jq -er '.prefix' <<< "$info")
glibc=$(jq -er '.selected_platform.virtual_packages[] |
  capture("^glibc=(?<v>[0-9]+[.][0-9]+)$").v' <<< "$info")
# Bypass the conda-forge wrapper because it adds host directories to PKG_CONFIG_LIBDIR.
export "PKG_CONFIG_${arch}_unknown_linux_gnu=$CONDA_PREFIX/bin/pkg-config.bin"
exec cargo portable build --locked --target "$arch-unknown-linux-gnu.$glibc" \
  --native-prefix "$prefix"
```

Install the Rust targets and generate the Pixi lock. If your project has no `Cargo.lock` yet, run `cargo generate-lockfile` first.

```sh
rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
pixi lock
```

Commit `pixi.toml`, `pixi.lock`, `build.sh` and `Cargo.lock`. Run either build locally or in CI without updating the locks.

```sh
pixi run --locked build arm64
pixi run --locked build x64
```

Run `pixi lock` again after changing native dependencies. Review the changes to `pixi.lock` before committing them.

## Prepare the runtime

Provide matching shared libraries on the target machine. `--native-prefix` does not bundle them with your executable. [Audit the binary](../auditing.md) and test it on the oldest system you support. The glibc setting alone cannot guarantee that every prebuilt library runs there.
