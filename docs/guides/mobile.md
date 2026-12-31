---
icon: lucide/smartphone
---

# Build Android and iOS libraries

Build a Rust library with `cargo-portable`, then let Gradle or Xcode package it into your mobile app. The examples below assume a Rust 2024 library crate named `probe` with Cargo's default output directory.

## Call Rust from Android

Follow these steps to compile a JNI shared library and bundle it in your Android app:

1. Install Android NDK r28 or newer through Android Studio's SDK Manager. Alternatively, use the [experimental portable backend on Linux](../reference/targets.md#experimental-android-builds-without-an-ndk) and set `CARGO_PORTABLE_ANDROID_BACKEND=portable` instead of `ANDROID_NDK_HOME`.

2. Configure a shared library in `Cargo.toml`:

```toml
[lib]
crate-type = ["cdylib"]
```

3. For a Java class `org.example.Probe` with a `public static native int answer()` method, export the matching JNI symbol from `src/lib.rs`:

```rust
use std::ffi::c_void;

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_example_Probe_answer(
    _env: *mut c_void,
    _class: *mut c_void,
) -> i32 {
    42
}
```

4. Point `ANDROID_NDK_HOME` at your installed NDK and check prerequisites with `doctor`. Replace `.24` with your app's `minSdk`, not `targetSdk`:

```sh
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
cargo portable doctor --target aarch64-linux-android.24
```

5. Build the library for each Android ABI you ship:

```sh
cargo portable build --release --target aarch64-linux-android.24
cargo portable build --release --target x86_64-linux-android.24
```

6. Copy each `libprobe.so` into your Android app module's `src/main/jniLibs` directory, mapping Rust triples to Android ABI directory names:

| Cargo output directory | Gradle destination |
| --- | --- |
| `target/aarch64-linux-android/release/` | `jniLibs/arm64-v8a/` |
| `target/x86_64-linux-android/release/` | `jniLibs/x86_64/` |

7. Call `System.loadLibrary("probe")` before invoking `Probe.answer()`.

If loading fails at runtime, confirm the APK includes the device's ABI. For ABI mappings, API level limits, and RISC-V Android details, see [Android JNI libraries](../reference/targets.md#android-jni-libraries).

## Call Rust from iOS

Pure Rust iOS static libraries build on Linux, macOS, or Windows without Xcode or an Apple SDK. Follow these steps to build a static library and call it from Swift:

1. Configure a static library in `Cargo.toml`:

```toml
[lib]
crate-type = ["staticlib"]
```

2. Export a C-ABI function from `src/lib.rs`:

```rust
#[unsafe(no_mangle)]
pub extern "C" fn probe_answer() -> i32 {
    42
}
```

3. Build each platform separately with a deployment target no higher than your app's minimum iOS version:

```sh
cargo portable build --lib --release --target aarch64-apple-ios.15.0
cargo portable build --lib --release --target aarch64-apple-ios-sim.15.0
cargo portable build --lib --release --target x86_64-apple-ios.15.0
```

4. Link `target/<triple>/release/libprobe.a` in Xcode using `aarch64-apple-ios` for devices, `aarch64-apple-ios-sim` for ARM64 simulators, or `x86_64-apple-ios` for Intel simulators. Keep device and simulator archives separate, or bundle them in an XCFramework.

5. Add the C declaration to your Xcode project's bridging header, then call `probe_answer()` from Swift:

```c
#include <stdint.h>
int32_t probe_answer(void);
```

Xcode performs the final link. See [iOS static libraries](../reference/targets.md#ios-static-libraries) and [Other Apple static libraries](../reference/targets.md#other-apple-static-libraries) for deployment defaults, Mac Catalyst/tvOS/watchOS/visionOS builds, and archive rules.
