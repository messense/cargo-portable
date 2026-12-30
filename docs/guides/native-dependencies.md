---
icon: lucide/package
---

# Lock native dependencies

Use `Portable.lock` to build a Rust project against the same target libraries on your laptop and in CI. You can share one OpenSSL requirement across targets and add ALSA only on Linux. You don't need to assemble a target prefix or install host `pkg-config`.

!!! note "Experimental"
    Use an [official binary or a source build with `native-lock`](../getting-started/installation.md#install-from-source) to generate locks. Builds can use an existing lock without that feature. If you need static archives or already maintain a target SDK with your dependencies, [supply a manual prefix](c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix) instead.

## Declare the libraries your build scripts request

Keep Rust crates such as `openssl` and `alsa` in their usual Cargo dependency tables. In the workspace root `Cargo.toml`, add the following table. For a standalone package without a workspace, add an empty `[workspace]` table first.

```toml
[workspace.metadata.portable.native]
targets = [
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "powerpc64le-unknown-linux-gnu",
    "riscv64gc-unknown-linux-gnu.2.39",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin.11.0",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
]
modules.openssl = ">=3,<4"
target.linux.modules.alsa = "*"
target.macos.modules.libuv = "*"
target.aarch64-unknown-linux-gnu.modules.libuv = "*"
```

Keep only the targets you build. Remove any `target` settings that no longer match a target. This example adds libuv on both Macs and on ARM64 Linux. Use the same version suffix in your build command. The RISC-V example requests glibc 2.39 because the available OpenSSL 3 packages require it.

Use the `pkg-config` module name, usually the filename without `.pc`. List every module a build script probes directly, even if another library depends on it. For example, add `modules.zlib = "*"` if a crate probes `zlib` directly. A private dependency can supply headers without supplying a library for your project to link.

## Generate and review the lock

Run the following commands from the workspace root with network access.

```sh
cargo portable native lock
cargo portable build --target aarch64-unknown-linux-gnu
```

Review the target entries, conda-forge package filenames and SHA-256 hashes in `Portable.lock`. Commit it alongside `Cargo.lock`. Builds read the lock without updating it. Run one target per invocation.

Before building for Windows, [install the MSVC SDK](windows-msvc.md#fetch-the-msvc-runtime-and-windows-sdk). Supply the shared libraries on the machine that runs your program. For example, the Linux build needs compatible OpenSSL 3 and ALSA libraries at runtime if it links both.

## Reuse the lock offline

On each build machine, run the build online once to cache the target headers, libraries, Rust crates and toolchain inputs. Then repeat the build with the same target and cache.

```sh
cargo portable build --frozen --target aarch64-unknown-linux-gnu
```

If you restore the cache at a different path, run the online build again. Some headers contain absolute paths. See [Prepare offline builds and manage the cache](offline-and-cache.md) for other prerequisites.

## Refresh one target or change a provider

To pick up newer compatible packages for just one target, run the following command.

```sh
cargo portable native lock --target aarch64-unknown-linux-gnu
```

After changing shared declarations, run `cargo portable native lock` without `--target`. It updates missing or stale entries and keeps current pins.

If discovery finds no provider or several providers, name the conda-forge package that contains the `.pc` file. For example, add this declaration under `[workspace.metadata.portable.native]` for a project that needs `libxml-2.0` on Linux. Quote the module name so TOML treats the dot as part of the name.

```toml
target.linux.modules."libxml-2.0" = { package = "libxml2-devel" }
```

To constrain an explicit provider, use a declaration such as `modules.libcrypto = { package = "openssl", version = ">=3.5,<4" }`. The version applies to the package, which can differ from the version reported by `pkg-config`.

For GLib on ARM64 or x86-64 Linux, declare `modules."glib-2.0" = "*"`. The solver looks for matching packages that supply the missing include directory and linker alias. Do not add `glib-tools` as a module. If you link GObject directly, also declare `modules."gobject-2.0" = "*"`.

If the solver reports a missing development input or an unsupported flag in a `.pc` file, select another provider or constrain its version. Regenerate the lock. If no compatible build exists, remove the affected target from the lock declarations and [supply a manual prefix](c-and-cpp.md#link-prebuilt-target-libraries-with-native-prefix).

## Resolve conflicts with local tools

Use `cargo portable doctor --project --target aarch64-unknown-linux-gnu` to check the project declaration against the lock. If the build still reports a conflict, check the following settings.

- Remove `--native-prefix` and `PKG_CONFIG` overrides for the locked target.
- Unset conflicting OpenSSL paths such as `OPENSSL_DIR`. Check target-prefixed variables and Cargo's `[env]` table too.
- For MSVC links, unset `LINK` and `_LINK_`. For `clang-cl` links, also unset `CL` and `_CL_`. Pass the flags explicitly so the wrappers can inspect them.

The lock pins the build inputs that `cargo-portable` supplies. Check build scripts separately for vendored libraries or other discovery tools. On MSVC, the wrappers cannot verify implicit library requests embedded in object files.
