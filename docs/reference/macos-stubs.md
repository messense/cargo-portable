---
icon: lucide/library
---

# macOS stubs and API compatibility

Reference for macOS deployment target defaults, built-in framework and `/usr/lib` link stubs, deployment floor checks, Linux `xcrun`/`libtool` behavior, and known crate compatibility constraints. For step-by-step build instructions, see [Cross-compile for macOS](../guides/macos.md).

## Deployment target defaults

When no version suffix is appended to a Darwin `--target`, builds inherit `MACOSX_DEPLOYMENT_TARGET` or fall back to these minimums:

| Target | Default and minimum deployment target |
| --- | --- |
| `x86_64-apple-darwin` | `10.12` |
| `aarch64-apple-darwin` | `11.0` |
| `universal2-apple-darwin` | `11.0` (applies to both slices) |

Explicit version suffixes (`.major.minor` or `.major.minor.patch`) must meet or exceed these minimums. All Darwin targets in a single Cargo invocation must share the same version suffix.

## Built-in framework stubs

Darwin targets use a generated SDK by default, even on macOS hosts. Stubs are derived from the [osxcross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk) and cover APIs through macOS 26.5.

In addition to `libSystem`, the generated SDK includes link stubs for these frameworks:

- **App and UI:** AppKit, Cocoa, Foundation
- **Graphics and text:** ApplicationServices, Carbon, CoreGraphics, CoreText, ImageIO
- **Audio, video, and vision:** AudioToolbox, AVFoundation, CoreAudio, CoreMedia, CoreMIDI, CoreVideo, ScreenCaptureKit (macOS 12.3+), Vision
- **Hardware and networking:** CoreBluetooth, CoreLocation, DiskArbitration, IOKit, SystemConfiguration
- **Core services:** CoreFoundation, CoreServices, ServiceManagement, UniformTypeIdentifiers (macOS 11.0+), UserNotifications (macOS 10.14+)
- **Security and identity:** LocalAuthentication, OpenDirectory, Security
- **GPU and rendering:** Metal, MetalKit, OpenGL, QuartzCore
- **Web:** WebKit

### Built-in `/usr/lib` libraries

The generated SDK also provides these `/usr/lib` link stubs under standard macOS aliases (for example, `-lcurses` and `-ltermcap` both resolve to `libncurses`):

- **Compression and archives:** `libarchive`, `libbz2`, `liblzma`, `libz`
- **Networking:** `libcurl`, `libpcap`, `libresolv`
- **Terminal and curses:** `libedit` (`libreadline`), `libform`, `libmenu`, `libncurses`, `libpanel`
- **XML:** `libexpat`, `libexslt`, `libxml2`, `libxslt`
- **System utilities:** `libffi`, `libiconv`, `libobjc`, `libpam`, `libsqlite3`, `libutil`

Build scripts that look for these libraries (such as `libz-sys`) link against the system copy, matching a native macOS build.

## Deployment floor checks

Deployment floor checks enforce minimum macOS API versions through both link stubs and post-link binary inspection:

- The built-in SDK hides selected newer framework exports below their documented deployment floors, including `kIOMainPortDefault` and `SecTrustCopyCertificateChain` before macOS 12.0 and Core Audio process taps before macOS 14.2.
- For system libraries including `libSystem`, `cargo-portable` checks the linked binary after every build (even without `--audit`) and rejects strong imports below their deployment floors. Weak references still link on older targets.
- Setting `SDKROOT` bypasses both stub filtering and the post-link floor check.
- Coverage is partial. Unlisted APIs are not checked. `cargo portable audit` applies the same rules as warnings on existing Mach-O binaries, including binaries linked against a full SDK.

## Linux `xcrun` and `libtool` fallback

On Linux hosts where no `xcrun` is on `PATH`, Darwin builds provide a fallback wrapper:

- **`xcrun libtool -static -o output.a inputs...`:** Prefers `llvm-libtool-darwin` (or `llvm-libtool-darwin-NN`). When absent, the built-in librarian combines Mach-O objects and static archives (including universal inputs) and supports `-arch_only`, `-D`, `@response` files, `-filelist`, `-L`/`-l`, `-no_warning_for_no_symbols`, and `-warnings_as_errors`. LLVM bitcode (LTO) and other options require `llvm-libtool-darwin`.
- **`xcrun --show-sdk-path` / `--show-sdk-version` for `macosx`:** Answered from `SDKROOT` and its `SDKSettings.json`.

The `libtool` wrapper stays off `PATH` next to the target's `ar` so it does not shadow GNU `libtool`.

## Crate and API compatibility matrix

| Crate or API | Minimum requirement | Notes |
| --- | --- | --- |
| GUI crates on Intel (`tray-icon`, Slint, `eframe`, `iced`, `macroquad`, `softbuffer`, Alacritty, Ruffle, Tauri) | `x86_64-apple-darwin.10.13` or `.10.14` | Can strongly import AppKit or CoreGraphics APIs introduced in 10.13 or 10.14, preventing launch on 10.12 regardless of SDK. |
| `rfd` (`UniformTypeIdentifiers`) | macOS 11.0+ for direct imports | Below 11.0 on Intel, the linker weakly loads `UniformTypeIdentifiers` when no symbols are imported. Guard dynamic `UTType` use at runtime or target `11.0+`. |
| `rusqlite` (`sqlite3_error_offset`), `mkfifoat`, `freadlink` | macOS 13.0+ | Target `.13.0+`, or enable `rusqlite/bundled` to keep an older minimum. |
| `cpal` 0.18 (`rodio`, default-feature `bevy`) | macOS 14.2+ | Strongly imports `AudioHardwareDestroyProcessTap`. Target `.14.2+` or disable audio; linking with a full SDK does not make process taps available on older systems. |
| `curl` (system `libcurl`) | `default-features = false` | Default features also require OpenSSL. Verify no other dependency enables `curl`'s SSL feature. |
| `notify-rust` (`tauri-plugin-notification`), `active-win-pos-rs` | Full SDK via `SDKROOT` | Compiles Objective-C or runs `bindgen` against AppKit headers not present in link stubs. |
| C crates using non-Zig macOS headers (for example `sys/syscall.h` in `jemalloc`) | Full SDK via `SDKROOT` | Zig's macOS C headers are a subset of Xcode's SDK. |
