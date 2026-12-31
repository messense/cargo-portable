---
icon: lucide/command
---

# Cross-compile for macOS

Build `x86_64-apple-darwin`, `aarch64-apple-darwin`, and `universal2-apple-darwin` binaries from Linux, macOS, or Windows, pin macOS deployment targets, and switch to a full Apple SDK when needed.

For the full list of built-in framework and `/usr/lib` stubs, deployment minimums, and crate compatibility notes, see [macOS stubs and API compatibility](../reference/macos-stubs.md).

## Pin the macOS deployment target

Append `.major.minor` or `.major.minor.patch` to a Darwin `--target` to set the oldest macOS release your binary supports:

```sh
cargo portable build --target aarch64-apple-darwin.13.0
cargo portable build --release --target universal2-apple-darwin.12.0
cargo portable audit --target universal2-apple-darwin.12.0 \
  target/universal2-apple-darwin/release/hello
```

The suffix overrides `MACOSX_DEPLOYMENT_TARGET` for `rustc`, native tools, the linker, and `cargo portable env`. Cargo and `rustup` continue using the plain Rust triple, including in output paths.

Without a suffix, builds inherit `MACOSX_DEPLOYMENT_TARGET` or fall back to the architecture defaults (`10.12` on `x86_64`, `11.0` on `aarch64` and `universal2`). Use the same version suffix for every Darwin target in one Cargo command.

## Build a `universal2` binary

Pass `--target universal2-apple-darwin` to build both `x86_64-apple-darwin` and `aarch64-apple-darwin` and merge executables, dylibs, and `.a` archives into `target/universal2-apple-darwin/`:

```sh
cargo portable build --release --target universal2-apple-darwin
```

`cargo-portable` installs any missing Rust target libraries automatically.

## Use a full macOS SDK

By default, Darwin builds link against the built-in stub SDK (even on macOS hosts). Switch to a full macOS SDK via `SDKROOT` when a crate needs:

- Frameworks outside the [built-in stub list](../reference/macos-stubs.md#built-in-framework-stubs) (such as CoreData or CloudKit).
- Framework headers (such as `Cocoa/Cocoa.h`) or Objective-C compilation against AppKit.
- C headers absent from Zig's macOS header subset (such as `sys/syscall.h` for `jemalloc`).

When a compile or link fails for a missing SDK symbol or header, `cargo-portable` prints a note suggesting `SDKROOT`.

!!! note
    Setting `SDKROOT` bypasses built-in stub filtering and post-link deployment floor checks. Run `cargo portable audit --target ...` afterward to check known strong imports against your deployment target.

### Use Xcode or Command Line Tools on macOS

Set `SDKROOT` to the active macOS SDK path reported by `xcrun`:

```sh
SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" \
  cargo portable build --release --target x86_64-apple-darwin
```

### Fetch a macOS SDK without Xcode

Download Apple's Command Line Tools macOS SDK from Apple's public Software Update catalog using `cargo portable fetch-macos-sdk`:

```sh
# List available SDK releases
cargo portable fetch-macos-sdk --list

# Fetch the latest SDK into the cache and build with it
SDKROOT="$(cargo portable fetch-macos-sdk)" \
  cargo portable build --release --target aarch64-apple-darwin

# Fetch a pinned SDK version
SDKROOT="$(cargo portable fetch-macos-sdk --version 15.2)" \
  cargo portable build --release --target aarch64-apple-darwin
```

Pass `--catalog-url <url>` to override Apple's Software Update catalog URL.

## Archive static libraries with `libtool` on Linux

On Linux hosts without `xcrun`, Darwin builds provide an `xcrun libtool -static` fallback automatically. For external build systems that invoke `libtool` directly instead of `xcrun libtool`, point `AR_<target>` at the wrapper located beside the target `ar`:

```sh
eval "$(cargo portable env --target aarch64-apple-darwin)"
export AR_aarch64_apple_darwin="${AR_aarch64_apple_darwin%/*}/libtool"
cargo build --target aarch64-apple-darwin
```

Install `llvm-libtool-darwin` on `PATH` if your build requires LLVM bitcode (LTO) archiving. See [Linux `xcrun` and `libtool` fallback](../reference/macos-stubs.md#linux-xcrun-and-libtool-fallback) for supported flags.
