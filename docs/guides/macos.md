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
- `universal2-apple-darwin`: `11.0` (applies to both slices)

Explicit version suffixes must meet those minimums. Because Cargo shares environment variables across targets in one invocation, use the same version suffix for every Darwin target built in a single command.

## Building universal2 binaries

`universal2-apple-darwin` builds both `x86_64-apple-darwin` and `aarch64-apple-darwin` and merges executables, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. `cargo-portable` fetches any missing Rust target libraries automatically:

```sh
cargo portable build --release --target universal2-apple-darwin
```

## Built-in framework stubs

Darwin targets use a generated SDK by default, even on macOS hosts. In addition to `libSystem`, the generated SDK includes link stubs for these frameworks:

- AppKit, Cocoa, Foundation
- ApplicationServices, Carbon, CoreGraphics, CoreText, ImageIO
- AudioToolbox, AVFoundation, CoreAudio, CoreMedia, CoreMIDI, CoreVideo, ScreenCaptureKit (macOS 12.3+), Vision
- CoreBluetooth, CoreLocation, DiskArbitration, IOKit, SystemConfiguration
- CoreFoundation, CoreServices, ServiceManagement, UniformTypeIdentifiers (macOS 11.0+), UserNotifications (macOS 10.14+)
- LocalAuthentication, OpenDirectory, Security
- Metal, MetalKit, OpenGL, QuartzCore
- WebKit

It also includes these `/usr/lib` libraries under standard macOS aliases (for example, `-lcurses` and `-ltermcap` both select `libncurses`):

- `libarchive`, `libbz2`, `liblzma`, `libz`
- `libcurl`, `libpcap`, `libresolv`
- `libedit` (`libreadline`), `libform`, `libmenu`, `libncurses`, `libpanel`
- `libexpat`, `libexslt`, `libxml2`, `libxslt`
- `libffi`, `libiconv`, `libobjc`, `libpam`, `libsqlite3`, `libutil`

Build scripts that look for these libraries (such as `libz-sys`) link the system copy as in a native macOS build. The stubs come from the [osxcross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk) and cover APIs through macOS 26.5, letting crates such as `ctrlc`, `notify`, `rustls-native-certs`, `sysinfo`, `cpal`, `font-kit`, `rfd`, and `objc2` bindings link without Xcode.

### Deployment floor checks

The built-in SDK hides selected newer framework exports below their documented deployment floors (for example `kIOMainPortDefault` and `SecTrustCopyCertificateChain` before 12.0, and Core Audio process taps before 14.2). For system libraries including `libSystem`, `cargo-portable` also checks the final binary after linking (even without `--audit`) and rejects strong imports below their deployment floors. Weak references still link on older targets if you check availability at runtime.

Setting `SDKROOT` bypasses both stub filtering and the post-link check. Coverage is partial, so unlisted APIs can still fail at runtime on older macOS releases. [`cargo portable audit`](auditing.md) warns about the same rules on existing binaries, including binaries linked with a full SDK.

## Using a full macOS SDK

If a build requires missing symbols, frameworks outside the stub list (such as CoreData or CloudKit), framework headers (such as `Cocoa/Cocoa.h`), Objective-C compilation against AppKit headers, or C headers missing from Zig's subset (such as `sys/syscall.h` for jemalloc), point `SDKROOT` to a full macOS SDK. When a compile or link fails for a missing SDK symbol or header, `cargo-portable` ends its error output with a note suggesting `SDKROOT`.

On macOS with Xcode or Command Line Tools installed:

```sh
SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" \
  cargo portable build --release --target x86_64-apple-darwin
```

On non-macOS hosts, or without Xcode installed, download Apple's Command Line Tools macOS SDK from `swcdn.apple.com` with `cargo portable fetch-macos-sdk`:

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

Pass `--catalog-url <url>` to override Apple's Software Update catalog URL.

## Static library archiving on Linux hosts

On Linux, Darwin builds provide `xcrun libtool -static -o output.a inputs...` when no `xcrun` is on `PATH`. The wrapper prefers `llvm-libtool-darwin` (or `llvm-libtool-darwin-NN`). Without LLVM, the built-in librarian combines Mach-O objects and static archives (including universal inputs), supporting `-arch_only`, `-D`, `@response` files, `-filelist`, `-L`/`-l`, `-no_warning_for_no_symbols`, and `-warnings_as_errors`. Install `llvm-libtool-darwin` for LLVM bitcode (LTO) or other libtool options.

The Linux `xcrun` fallback also answers `--show-sdk-path` and `--show-sdk-version` for `macosx` using `SDKROOT` and its `SDKSettings.json`.

For build systems calling `libtool` directly, point at the wrapper next to the target's `ar` (it stays off `PATH` so it does not shadow GNU libtool):

```sh
eval "$(cargo portable env --target aarch64-apple-darwin)"
export AR_aarch64_apple_darwin="${AR_aarch64_apple_darwin%/*}/libtool"
cargo build --target aarch64-apple-darwin
```

## Crate and API compatibility notes

| Crate or API | Requirement | Notes |
| --- | --- | --- |
| GUI crates on Intel (`tray-icon`, Slint, `eframe`, `iced`, `macroquad`, `softbuffer`, Alacritty, Ruffle, Tauri) | `x86_64-apple-darwin.10.13` or `.10.14` | Can strongly import AppKit or CoreGraphics APIs introduced in 10.13 or 10.14, preventing launch on 10.12 regardless of SDK. |
| `rfd` (`UniformTypeIdentifiers`) | macOS 11.0+ for direct imports | Below 11.0 on Intel, the linker weakly loads `UniformTypeIdentifiers` when no symbols are imported. Guard dynamic `UTType` use at runtime or target `11.0+`. |
| `rusqlite` (`sqlite3_error_offset`), `mkfifoat`, `freadlink` | macOS 13.0+ | Target `.13.0+`, or enable `rusqlite/bundled` to keep an older minimum. |
| `cpal` 0.18 (`rodio`, default-feature `bevy`) | macOS 14.2+ | Strongly imports `AudioHardwareDestroyProcessTap`. Target `.14.2+` or disable audio; linking with a full SDK does not make process taps available on older systems. |
| `curl` (system `libcurl`) | `default-features = false` | Default features also require OpenSSL. Verify no other dependency enables `curl`'s SSL feature. |
| `notify-rust` (`tauri-plugin-notification`), `active-win-pos-rs` | Full SDK via `SDKROOT` | Compiles Objective-C or runs `bindgen` against AppKit headers not present in link stubs. |
