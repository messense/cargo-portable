---
icon: lucide/package
---

# Manage native dependencies with Pixi

Use [Pixi](https://pixi.sh/) to install target libraries from conda-forge and pass their installation directory to cargo-portable with [`--native-prefix`](../guides/c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix). Install Pixi 0.87.0 or later, rustup and [cargo-portable](../getting-started/installation.md). Pixi supplies Python and `pkgconf` for your host.

Choose an example by the system that will run your binary. Both examples build for ARM64 and x86-64:

- [Build for Linux with OpenSSL and ALSA](#build-for-linux-with-openssl-and-alsa) from macOS (Apple Silicon or Intel), x86-64 Linux or x64 Windows.
- [Build for macOS with Zstandard](#build-for-macos-with-zstandard) from macOS or x86-64 Linux.

## Build for Linux with OpenSSL and ALSA

Start in the directory that contains your project's `Cargo.toml` on macOS (Apple Silicon or Intel), x86-64 Linux, or x64 Windows.

### Separate host tools from target libraries

Create `pixi.toml` next to `Cargo.toml`. Replace the packages under `[dependencies]` with the native libraries your project needs. Keep the environment names `x64` and `arm64` aligned with the named platforms so each target gets its own installation directory.

```toml
[workspace]
name = "portable-demo"
requires-pixi = ">=0.87.0"
channels = ["conda-forge"]
platforms = [
  "linux-64", "win-64", "osx-arm64", "osx-64",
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
platforms = ["linux-64", "win-64", "osx-arm64", "osx-64"]
dependencies = { python = "3.12.*", pkgconf = "*" }

[environments.default.tasks]
build = "python build.py"
```

### Run Linux tests with a locked Pixi environment

On Linux, install QEMU user mode and `pkg-config` on the host. Create the lockfile once and commit it with `pixi.toml`.

```sh
pixi lock
cargo portable test --target aarch64-unknown-linux-gnu.2.17 --runner qemu --pixi
```

The command installs `arm64` without activating it. Cargo uses the environment's headers and libraries for the target build. QEMU loads the shared libraries from the same prefix. You do not need the Python task below for this command.

To lock the ARM64 runtime with your libraries, replace the `arm64` entry under `[environments]` with the following line and run `pixi lock` again.

```toml
arm64 = { platforms = ["arm64"], dependencies = { sysroot_linux-aarch64 = "==2.17", libgcc = "*" } }
```

Run the same test command. With a matching sysroot, cargo-portable skips the pinned runtime download. Pass `--runtime <root>` to override both sources.

If several environments match, pass `--pixi=arm64`. After changing dependencies, run `pixi lock` again and review the changes. To repeat a test with cached packages and runtime files, add `--offline`.

### Build from the host environment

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
# Bypass the Linux and macOS wrappers because they add host directories to PKG_CONFIG_LIBDIR.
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

### Build and audit the Linux binary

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

If the task prints a mapping such as `libssl.so -> libssl.so.3`, it uses `cargo portable rustc` to pass the temporary directory to the linker. [Audit the output](../guides/auditing.md) separately in this case. Replace `my-app` with your binary name and use the glibc version from your Pixi platform. When no mappings are necessary, the task runs `cargo portable build --audit` automatically.

```sh
cargo portable audit --target aarch64-unknown-linux-gnu.2.17 target/aarch64-unknown-linux-gnu/release/my-app
cargo portable audit --target x86_64-unknown-linux-gnu.2.17 target/x86_64-unknown-linux-gnu/release/my-app
```

Run `pixi lock` again after changing native dependencies. Review `pixi.lock` and the filenames in `build.py` together before committing them.

### Prepare the runtime

`--native-prefix` does not bundle shared libraries with your executable. Provide the matching OpenSSL and ALSA libraries and their dependencies on the target, including `libgcc_s.so.1` if required. Use the target environment from the same `pixi.lock` to reproduce the library versions.

Test the binary on the oldest system you support. The build audit checks the binary's ABI requirements. It does not verify which libraries the runtime loader selects or whether every prebuilt library supports that system.

## Build for macOS with Zstandard

Start a separate project on macOS or x86-64 Linux. This example links against the Zstandard library from conda-forge and places it beside the executable in a relocatable directory. You can move that directory to a Mac without installing Pixi there.

!!! note
    Check that Pixi can install your chosen macOS packages on the build host. For example, Pixi 0.87.0 tries to run `/usr/bin/codesign` after it rewrites paths in the macOS OpenSSL 3.6.5 library. That step fails on Linux before Cargo starts. The Zstandard packages in this example do not require that step.

```sh
cargo new --bin mac-zstd
cd mac-zstd
cargo add zstd-sys@2.2 --no-default-features --features pkg-config
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

Replace `src/main.rs` with a call that reports the version of the library loaded at runtime.

```rust
fn main() {
    let version = unsafe { zstd_sys::ZSTD_versionNumber() };
    println!("Zstandard {version}");
}
```

Save this `pixi.toml` next to `Cargo.toml`. Set `osx` to the [oldest macOS version you support](../guides/macos.md#pin-the-macos-deployment-target). Use a separate environment for each architecture so the linker sees only matching libraries.

```toml
[workspace]
name = "mac-zstd"
requires-pixi = ">=0.87.0"
channels = ["conda-forge"]
platforms = [
  "linux-64", "osx-64", "osx-arm64",
  { name = "mac-arm64", subdir = "osx-arm64", osx = "11.0" },
  { name = "mac-x64", subdir = "osx-64", osx = "11.0" },
]

[dependencies]
zstd = ">=1.6,<2"

[environments]
mac-arm64 = { platforms = ["mac-arm64"] }
mac-x64 = { platforms = ["mac-x64"] }

[environments.default]
no-default-feature = true
platforms = ["linux-64", "osx-64", "osx-arm64"]
dependencies = { python = "3.12.*", pkgconf = "*" }

[environments.default.tasks]
build = "python build.py"
```

Save the following task as `build.py`. It reads the deployment target from Pixi's resolved `macos` virtual package. The linker records `@executable_path/../lib` so the macOS loader can find `@rpath/libzstd.1.dylib` relative to the executable.

```python
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

if sys.argv[1:] not in (["mac-arm64"], ["mac-x64"]):
    sys.exit("usage: pixi run --locked build mac-arm64|mac-x64")
name = sys.argv[1]
pixi = os.environ["PIXI_EXE"]
subprocess.run([pixi, "install", "--locked", "-e", name, "--platform", name], check=True)
info = json.loads(subprocess.check_output([pixi, "info", "--json"]))
env = next(e for e in info["environments_info"] if e["name"] == name)
prefix = Path(env["prefix"])
platform = env["resolved_platform"]
arch = {"osx-arm64": "aarch64", "osx-64": "x86_64"}[platform["subdir"]]
triple = arch + "-apple-darwin"
version = next(v[6:] for v in platform["virtual_packages"] if v.startswith("macos="))
target = f"{triple}.{version}"

# Run the host tool against the target prefix, even on a Mac with Homebrew.
suffix = triple.replace("-", "_")
for key in ("PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR", "PKG_CONFIG_SYSROOT_DIR"):
    for k in (key, "HOST_" + key, "TARGET_" + key, key + "_" + triple, key + "_" + suffix):
        os.environ.pop(k, None)
os.environ.pop("PKG_CONFIG_" + triple, None)
os.environ["PKG_CONFIG_" + suffix] = str(Path(os.environ["CONDA_PREFIX"]) / "bin/pkgconf.bin")

subprocess.run([
    "cargo", "portable", "rustc", "--locked", "--release", "--target", target,
    "--native-prefix", str(prefix), "--target-dir", "target", "--",
    "-C", "link-arg=-Wl,-rpath,@executable_path/../lib",
], check=True)

out = Path("dist") / name
for directory in ("bin", "lib"):
    (out / directory).mkdir(parents=True, exist_ok=True)
shutil.copy2(Path("target") / triple / "release/mac-zstd", out / "bin/mac-zstd")
shutil.copy2(prefix / "lib/libzstd.1.dylib", out / "lib/libzstd.1.dylib")
for item in (out / "bin/mac-zstd", out / "lib/libzstd.1.dylib"):
    subprocess.run(["cargo", "portable", "audit", "--target", target, item], check=True)
```

Generate `pixi.lock` and build both architectures. Each task audits the executable and the copied library against the same deployment target. Commit both lockfiles with the project.

```sh
pixi lock
pixi run --locked build mac-arm64
pixi run --locked build mac-x64
```

Copy the entire `dist/mac-arm64` or `dist/mac-x64` directory to a matching Mac. From inside that directory, run the following command. Check that the loader reports your copy of `lib/libzstd.1.dylib`. Zstandard 1.6.0 prints `Zstandard 10600`.

```sh
DYLD_PRINT_LIBRARIES=1 bin/mac-zstd
```

### Combine both architectures on a Mac

For a universal build, bring both output directories to a Mac with Xcode Command Line Tools. Run `lipo` from the directory containing `dist`. Combine the library as well as the executable so both architectures can load it.

```sh
mkdir -p universal/bin universal/lib
for f in bin/mac-zstd lib/libzstd.1.dylib; do
  lipo -create "dist/mac-arm64/$f" "dist/mac-x64/$f" -output "universal/$f"
done
```

On Apple Silicon with Rosetta, run both slices locally.

```sh
arch -arm64 universal/bin/mac-zstd
arch -x86_64 universal/bin/mac-zstd
```

Before distributing the result, review the library's license, include the required notices and follow Apple's signing and notarization requirements.
