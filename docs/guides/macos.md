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

`universal2-apple-darwin` builds both `x86_64-apple-darwin` and `aarch64-apple-darwin` and merges executables, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. Cargo-portable fetches any missing Rust target libraries:

```sh
cargo portable build --release --target universal2-apple-darwin
```

## Built-in framework stubs

With `SDKROOT` unset, cargo-portable generates a link-only SDK, even on macOS hosts. The default ARM and Universal2 builds include Metal and WebKit without raising the minimum above macOS 11.0. No extra download or Python installation is needed.

| Deployment target | Frameworks | Source |
| --- | ---: | --- |
| Before 11.0 (including unpinned Intel) | 12 | Curated declarations |
| 11.x | 51 | Curated declarations and published application imports |
| 12.x–13.x | 52 | Same, with additional imports |
| 14.0–15.8.3 | 53 | Same, with additional imports |
| 15.8.4 and later | 152 | Live macOS observations |

For older systems, cargo-portable supplements curated declarations with strong imports from published binaries targeting your minimum or earlier. It checks the exact symbol, framework path and architecture against later live observations. This is inferred compatibility: a binary's deployment target does not prove that it ran on that release. The stubs cover selected APIs only. For example, Core Audio process taps require 14.2 or later.

When live observations are available, cargo-portable selects the latest measured release at or below your deployment target. For example, 26.0 uses the 15.8.4 observations, while 26.7.3 uses the 26.7.3 observations. Neither source guarantees public API support or availability on untested builds.

The curated set covers selected APIs in:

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
- UniformTypeIdentifiers (macOS 11.0 and later)
- `libobjc` and `libiconv`

These stubs allow crates such as `ctrlc`, `notify`, `rustls-native-certs`, `cpal`, `font-kit`, and `rfd` to link without Xcode. macOS provides the implementations at runtime.

For Intel targets below macOS 11.0, the built-in linker weakly loads `UniformTypeIdentifiers` when a dependency such as `rfd` requests the framework without importing symbols. This lets the app launch when the framework is absent. Guard dynamic uses of `UTType` at runtime, including filtered save dialogs that rely on it. For direct imports or unguarded use, build with `--target x86_64-apple-darwin.11.0` or later.

## Using a full macOS SDK

If a build requires missing symbols or frameworks, framework headers such as `Cocoa/Cocoa.h`, or extra C headers not included in Zig's subset (such as `sys/syscall.h` for jemalloc), point `SDKROOT` to a full macOS SDK. When a compile or link fails because of a missing SDK symbol or header, `cargo-portable` ends its error output with a note suggesting `SDKROOT`.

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

On Linux, Darwin builds provide `xcrun libtool -static -o output.a inputs...` when no `xcrun` is on `PATH`. The wrapper prefers `llvm-libtool-darwin` (or `llvm-libtool-darwin-NN`). Without LLVM, the built-in librarian combines Mach-O objects and static archives, including universal inputs. It writes an indexed archive for one architecture or a universal library for several. Use `-arch_only arm64` to select one architecture.

The built-in librarian accepts `-D` (deterministic by default), `@response` files, `-filelist file[,directory]` (one literal path per line), and `-L`/`-l` library searches. It warns about duplicate member names within an architecture and objects without symbols. Use `-no_warning_for_no_symbols` to suppress the latter or `-warnings_as_errors` to fail on warnings. Install `llvm-libtool-darwin` for LLVM bitcode (LTO) or other libtool options.

The Linux `xcrun` fallback also answers `--show-sdk-path` and `--show-sdk-version` for `macosx` using `SDKROOT` and its `SDKSettings.json`. The SDK version can be newer than the deployment target.

For a build system that calls `libtool` directly, select the wrapper next to the target's `ar`. It stays off `PATH` so it does not shadow GNU libtool. For example, to select it for cc-rs:

```sh
eval "$(cargo portable env --target aarch64-apple-darwin)"
export AR_aarch64_apple_darwin="${AR_aarch64_apple_darwin%/*}/libtool"
cargo build --target aarch64-apple-darwin
```
