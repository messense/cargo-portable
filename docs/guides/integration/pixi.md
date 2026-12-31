---
icon: lucide/package
---

# Manage native dependencies with Pixi

Use [Pixi](https://pixi.sh/) to install target libraries from conda-forge and pass their installation directory to cargo-portable with [`--native-prefix`](../c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix). This example builds a Rust project that uses OpenSSL and ALSA for both x86-64 and ARM64 Linux.

Start on x86-64 Linux or Windows with Pixi 0.87.0 or later, rustup and [cargo-portable](../../getting-started/installation.md). Pixi supplies Python and `pkgconf` for your host. Run the commands from the directory that contains `Cargo.toml`.

## Separate host tools from target libraries

Create `pixi.toml` next to `Cargo.toml`. Replace the packages under `[dependencies]` with the native libraries your project needs. Keep the environment names `x64` and `arm64` aligned with the named platforms so each target gets its own installation directory.

```toml
[workspace]
name = "portable-demo"
requires-pixi = ">=0.87.0"
channels = ["conda-forge"]
platforms = [
  "linux-64", "win-64",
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
platforms = ["linux-64", "win-64"]
dependencies = { python = "3.12.*", pkgconf = "*" }

[environments.default.tasks]
build = "python build.py"
```

## Build from the host environment

Run the task in the default environment. Install the Linux target environment without activating it so Linux executables stay off your host's `PATH`.

On Windows, Pixi can skip Linux symlinks such as `libssl.so` even when it installs `libssl.so.3`. The task gives the linker a temporary script for each missing name. It leaves the Pixi environment untouched and requires no symlink privileges.

Save this task as `build.py` next to `pixi.toml`. Adjust `libraries` to match the versioned files in your target's `lib` directory if you change packages. The example covers the final link of one Rust binary. It cannot replace missing header symlinks or supply libraries to separate link steps in build scripts.

```python
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

libraries = ("libssl.so.3", "libcrypto.so.3", "libasound.so.2.0.0")
if sys.argv[1:2] not in (["arm64"], ["x64"]):
    sys.exit("usage: pixi run --locked build arm64|x64 [cargo args...]")
name = sys.argv[1]
pixi = os.environ["PIXI_EXE"]
subprocess.run([pixi, "install", "--locked", "-e", name, "--platform", name], check=True)
info = json.loads(subprocess.check_output([pixi, "info", "--json"]))
env = next(e for e in info["environments_info"] if e["name"] == name)
if env["selected_platform"]["name"] != name:
    sys.exit(f"Expected Pixi platform {name}")
prefix = Path(env["prefix"])
platform = env["resolved_platform"]
arch = {"linux-64": "x86_64", "linux-aarch64": "aarch64"}[platform["subdir"]]
triple = arch + "-unknown-linux-gnu"
glibc = next(v[6:] for v in platform["virtual_packages"] if v.startswith("glibc="))

# Clear inherited search paths, including the overrides that pkg-config-rs reads.
suffix = triple.replace("-", "_")
for key in ("PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR", "PKG_CONFIG_SYSROOT_DIR"):
    for k in (key, "HOST_" + key, "TARGET_" + key, key + "_" + triple, key + "_" + suffix):
        os.environ.pop(k, None)
# Bypass the Linux wrapper because it adds host directories to PKG_CONFIG_LIBDIR.
tool = "Library/bin/pkgconf.exe" if os.name == "nt" else "bin/pkgconf.bin"
os.environ.pop("PKG_CONFIG_" + triple, None)
os.environ["PKG_CONFIG_" + suffix] = str(Path(os.environ["CONDA_PREFIX"]) / tool)

with tempfile.TemporaryDirectory() as tmp:
    scripts = Path(tmp)
    for filename in libraries:
        alias = filename.split(".so.")[0] + ".so"
        if (prefix / "lib" / alias).is_file():
            continue
        source = prefix / "lib" / filename
        if not source.is_file():
            sys.exit(f"Missing {source}. Check libraries in build.py against pixi.lock.")
        path = source.as_posix()
        if any(c in path for c in '"\n\r\\'):
            sys.exit(f"Unsupported linker script path: {path!r}")
        (scripts / alias).write_text(f'INPUT ( "{path}" )\n', encoding="utf-8")
        print(f"{alias} -> {filename}", flush=True)

    args = ["--locked", "--target", f"{triple}.{glibc}", "--native-prefix", str(prefix), *sys.argv[2:]]
    if any(scripts.iterdir()):
        args = ["rustc", *args, "--", "-L", f"native={scripts}"]
    else:
        args = ["build", "--audit", *args]
    sys.exit(subprocess.call(["cargo", "portable", *args]))
```

## Build and audit the Linux binary

Install the Rust targets and generate the Pixi lock. If your project has no `Cargo.lock` yet, run `cargo generate-lockfile` first.

```sh
rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
pixi lock
```

Commit `pixi.toml`, `pixi.lock`, `build.py` and `Cargo.lock`. Run either build locally or in CI without updating the locks. If your project has multiple binaries, append `--bin` and the binary name to select one.

```sh
pixi run --locked build arm64 --release
pixi run --locked build x64 --release
```

If the task prints a mapping such as `libssl.so -> libssl.so.3`, it uses `cargo portable rustc` to pass the temporary directory to the linker. [Audit the output](../auditing.md) separately in this case. Replace `my-app` with your binary name and use the glibc version from your Pixi platform. When no mappings are necessary, the task runs `cargo portable build --audit` automatically.

```sh
cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/my-app
cargo portable audit --target x86_64-unknown-linux-gnu.2.17 target/x86_64-unknown-linux-gnu/release/my-app
```

Run `pixi lock` again after changing native dependencies. Review `pixi.lock` and the filenames in `build.py` together before committing them.

## Prepare the runtime

`--native-prefix` does not bundle shared libraries with your executable. Provide the matching OpenSSL and ALSA libraries and their dependencies on the target, including `libgcc_s.so.1` if required. Use the target environment from the same `pixi.lock` to reproduce the library versions.

Test the binary on the oldest system you support. The build audit checks the binary's ABI requirements. It does not verify which libraries the runtime loader selects or whether every prebuilt library supports that system.
