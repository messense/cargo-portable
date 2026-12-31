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

Run the build task in the default environment so `pkg-config` and `jq` run on the host. Install the target environment without activating it. On x86-64, Pixi rejects `pixi run -e arm64` as an unsupported platform. Forcing `--platform arm64` can put ARM64 executables on the host's `PATH` and cause `Exec format error`.

Save this task as `build.sh` next to `pixi.toml`. It reads the target prefix and glibc version from Pixi so you don't need to hard-code the installation path or repeat the version in the build command.

```bash
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
  x64) arch=x86_64 ;;
  arm64) arch=aarch64 ;;
  *) echo 'usage: pixi run --locked build x64|arm64 [cargo args...]' >&2; exit 2 ;;
esac

"$PIXI_EXE" install --locked -e "$1" --platform "$1"
info=$("$PIXI_EXE" info --json | jq -ec --arg name "$1" '
  .environments_info[] | select(.name == $name and .selected_platform.name == $name)')
prefix=$(jq -er '.prefix' <<< "$info")
shift
# The selected platform can omit Pixi's default glibc version.
glibc=$(jq -er 'first(.resolved_platform.virtual_packages[]? |
  capture("^glibc=(?<v>[0-9]+[.][0-9]+)$").v) // error("No resolved glibc version")' <<< "$info")

triple=$arch-unknown-linux-gnu
suffix=${triple//-/_}
# Remove inherited search paths, including the overrides that pkg-config-rs reads.
clean=()
for key in PKG_CONFIG_PATH PKG_CONFIG_LIBDIR PKG_CONFIG_SYSROOT_DIR; do
  clean+=(-u "$key" -u "HOST_$key" -u "TARGET_$key" -u "${key}_$triple" -u "${key}_$suffix")
done
# Bypass the conda-forge wrapper because it adds host directories to PKG_CONFIG_LIBDIR.
exec env "${clean[@]}" -u "PKG_CONFIG_$triple" "PKG_CONFIG_$suffix=$CONDA_PREFIX/bin/pkg-config.bin" \
  cargo portable build --locked --audit --target "$triple.$glibc" --native-prefix "$prefix" "$@"
```

Install the Rust targets and generate the Pixi lock. If your project has no `Cargo.lock` yet, run `cargo generate-lockfile` first.

```sh
rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
pixi lock
```

Commit `pixi.toml`, `pixi.lock`, `build.sh` and `Cargo.lock`. Run either build locally or in CI without updating the locks. Pass Cargo options after the environment name. Both commands [audit the build outputs](../auditing.md) against the resolved glibc version.

```sh
pixi run --locked build arm64 --release
pixi run --locked build x64 --release
```

Run `pixi lock` again after changing native dependencies. Review the changes to `pixi.lock` before committing them.

## Prepare the runtime

`--native-prefix` does not bundle shared libraries with your executable. Provide the matching OpenSSL and ALSA libraries and their dependencies on the target, including `libgcc_s.so.1` if required. Use the target environment from the same `pixi.lock` to reproduce the library versions.

Test the binary on the oldest system you support. The build audit checks the binary's ABI requirements. It does not verify which libraries the runtime loader selects or whether every prebuilt library supports that system.
