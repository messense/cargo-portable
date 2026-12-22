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

For Intel GUI apps, start with `--target x86_64-apple-darwin.10.13` or later. Apps using `tray-icon`, Slint, `eframe`, `iced`, `macroquad` or `softbuffer`, as well as Alacritty, Ruffle and Tauri, can import AppKit and CoreGraphics APIs introduced in 10.13 or 10.14. Strong imports of those APIs can prevent launch on 10.12 regardless of the SDK used to link. If your app imports 10.14 APIs, raise the minimum accordingly.

## Building universal2 binaries

`universal2-apple-darwin` builds both `x86_64-apple-darwin` and `aarch64-apple-darwin` and merges executables, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. Cargo-portable fetches any missing Rust target libraries:

```sh
cargo portable build --release --target universal2-apple-darwin
```

## Built-in framework stubs

Darwin targets use a generated SDK by default, even on macOS hosts. In addition to `libSystem`, the generated SDK includes link stubs for these frameworks:

- AppKit, Cocoa, Foundation
- ApplicationServices, Carbon, CoreGraphics, CoreText, ImageIO
- AudioToolbox, AVFoundation, CoreAudio, CoreMedia, CoreMIDI, CoreVideo, ScreenCaptureKit (macOS 12.3 and later), Vision
- CoreBluetooth, CoreLocation, DiskArbitration, IOKit, SystemConfiguration
- CoreFoundation, CoreServices, ServiceManagement, UniformTypeIdentifiers (macOS 11.0 and later), UserNotifications (macOS 10.14 and later)
- LocalAuthentication, OpenDirectory, Security
- Metal, MetalKit, OpenGL, QuartzCore
- WebKit

It also includes these `/usr/lib` libraries, each under the names macOS gives it (for example `-lcurses` and `-ltermcap` both select `libncurses`):

- `libarchive`, `libbz2`, `liblzma`, `libz`
- `libcurl`, `libpcap`, `libresolv`
- `libedit` (`libreadline`), `libform`, `libmenu`, `libncurses`, `libpanel`
- `libexpat`, `libexslt`, `libxml2`, `libxslt`
- `libffi`, `libiconv`, `libobjc`, `libpam`, `libsqlite3`, `libutil`

Build scripts that look for these libraries, such as `libz-sys`, link the system copy as they do in a native macOS build.

The Rust `curl` crate also needs OpenSSL with its default features. To link against system `libcurl` without that dependency, set `default-features = false` on `curl` and check that no other dependency enables its SSL feature.

The stubs come from the [osxcross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk), which builds them from Apple's open source releases and public documentation. They list the C functions and global data of each framework and a few common Objective-C classes. They allow crates such as `ctrlc`, `notify`, `rustls-native-certs`, `sysinfo`, `cpal`, `font-kit`, `rfd`, and `objc2` bindings to link without Xcode. macOS provides the implementations at runtime.

The stubs combine APIs through macOS 26.5. Framework stubs hide selected newer exports below their deployment floors, including `kIOMainPortDefault` and `SecTrustCopyCertificateChain` before 12.0 and Core Audio process taps before 14.2.

`cpal` 0.18 strongly imports `AudioHardwareDestroyProcessTap` even for ordinary output streams. This can prevent `rodio` and default-feature `bevy` apps from linking with the built-in SDK below macOS 14.2. Target 14.2 or later (for example, `--target universal2-apple-darwin.14.2`), or disable audio if the app doesn't need it. Linking against a full SDK doesn't make process taps available on older systems.

For system libraries, including `libSystem`, cargo-portable checks the final binary even without `--audit`. It rejects strong imports below their deployment floors. Weak references can still link on older targets. Check that the function is available before calling it. Setting `SDKROOT` bypasses both the framework filtering and the post-link check.

For example, `mkfifoat` and `sqlite3_error_offset` have a floor of macOS 13.0. If `rusqlite` needs `sqlite3_error_offset`, target `universal2-apple-darwin.13.0` or enable `rusqlite/bundled` to keep an older minimum. A floor can reflect documented API support even when an older system exports the symbol: `freadlink` was exported in 12.3 but became public in 13.0.

The list is partial. An unlisted API may still fail at runtime. [Audit](auditing.md) warns about the same rules on existing binaries, including those linked with a full SDK.

For Intel targets below macOS 11.0, the built-in linker weakly loads `UniformTypeIdentifiers` when a dependency such as `rfd` requests the framework without importing symbols. This lets the app launch when the framework is absent. Guard dynamic uses of `UTType` at runtime, including filtered save dialogs that rely on it. For direct imports or unguarded use, build with `--target x86_64-apple-darwin.11.0` or later.

## Using a full macOS SDK

`notify-rust` (including through `tauri-plugin-notification`) and `active-win-pos-rs` need a full SDK via `SDKROOT`. Their builds compile Objective-C or run `bindgen` against AppKit headers, which link stubs don't provide.

If a build requires missing symbols, other frameworks such as CoreData or CloudKit, framework headers such as `Cocoa/Cocoa.h`, or extra C headers not included in Zig's subset (such as `sys/syscall.h` for jemalloc), point `SDKROOT` to a full macOS SDK. When a compile or link fails because of a missing SDK symbol or header, `cargo-portable` ends its error output with a note suggesting `SDKROOT`.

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
