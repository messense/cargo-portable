# macOS

Cross-compile to `x86_64-apple-darwin`, `aarch64-apple-darwin`, and `universal2-apple-darwin` from any host, with deployment version pinning and built-in framework stubs.

## Setting the deployment target

Append `.major.minor` or `.major.minor.patch` to a Darwin `--target` to set the oldest macOS release your binary supports:

```sh
cargo portable build --target aarch64-apple-darwin.13.0
cargo portable build --release --target universal2-apple-darwin.12.0
cargo portable audit --target universal2-apple-darwin.12.0 target/universal2-apple-darwin/release/hello
```

The suffix overrides `MACOSX_DEPLOYMENT_TARGET` for `rustc`, native tools, and the linker. `cargo portable env` exports the same setting. Cargo and `rustup` still use the plain Rust triple, including in output paths.

Without a suffix, builds inherit `MACOSX_DEPLOYMENT_TARGET` or fall back to the architecture default:

- `x86_64-apple-darwin`: `10.12`
- `aarch64-apple-darwin`: `11.0`
- `universal2-apple-darwin`: `11.0` (the pin applies to both slices)

Explicit version suffixes must meet those minimums. Because Cargo shares environment variables across targets in one invocation, use the same version suffix for every Darwin target built in a single command.

## Building universal2 binaries

`universal2-apple-darwin` builds both `x86_64-apple-darwin` and `aarch64-apple-darwin` and merges executables, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. Install both Rust targets before building:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-darwin
cargo portable build --release --target universal2-apple-darwin
```

## Built-in framework stubs

Darwin targets use a generated SDK by default, even on macOS hosts. In addition to `libSystem`, the generated SDK includes link stubs for selected APIs in:

- AppKit
- AudioToolbox
- CoreAudio
- CoreFoundation
- CoreGraphics
- CoreServices (FSEvents)
- CoreText
- Foundation
- IOKit
- OpenDirectory
- Security
- SystemConfiguration
- UniformTypeIdentifiers
- `libobjc` and `libiconv`

These stubs allow crates such as `ctrlc`, `notify`, `rustls-native-certs`, `cpal`, `font-kit`, and `rfd` to link without Xcode. macOS provides the implementations at runtime.

## Using a full macOS SDK

If a build requires missing symbols, other frameworks such as Metal, framework headers such as `Cocoa/Cocoa.h`, or extra C headers not included in Zig's subset (such as `sys/syscall.h` for jemalloc), point `SDKROOT` to a full macOS SDK. When a compile or link fails because of a missing SDK symbol or header, `cargo-portable` ends its error output with a note suggesting `SDKROOT`.

On macOS with Xcode or Command Line Tools installed:

```sh
SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" \
  cargo portable build --release --target x86_64-apple-darwin
```

On non-macOS hosts, or without Xcode installed, you can download Apple's Command Line Tools macOS SDK from `swcdn.apple.com` with `cargo portable fetch-macos-sdk`:

```sh
# List available SDK releases from Apple's public Software Update catalog
cargo portable fetch-macos-sdk --list

# Fetch the latest SDK into the cache and print its path
SDKROOT="$(cargo portable fetch-macos-sdk)" \
  cargo portable build --release --target aarch64-apple-darwin

# Fetch a pinned SDK version
SDKROOT="$(cargo portable fetch-macos-sdk --version 15.2)" \
  cargo portable build --release --target aarch64-apple-darwin
```

Use `--catalog-url <url>` with `fetch-macos-sdk` to override Apple's Software Update catalog URL.

## Static library archiving on Linux hosts

On Linux hosts, Darwin builds provide a fallback for `xcrun libtool -static -o output.a inputs...`. It combines Mach-O objects and static archives for one architecture without a system LLVM installation. An existing `xcrun` on `PATH` takes precedence, followed by `llvm-libtool-darwin` (or `llvm-libtool-darwin-NN`). Install the latter for multi-architecture inputs or additional libtool options. The fallback supports no other `xcrun` subcommands.
