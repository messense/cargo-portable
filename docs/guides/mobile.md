# Android and iOS libraries

Build the Rust library with `cargo-portable`, then let Gradle or Xcode package it with the app. The examples below assume a Rust 2024 library crate named `probe` with the default Cargo output directory. Choose the `[lib]` configuration for the platform you're building.

## Call Rust from Android

Install Android NDK r28 or newer through Android Studio's SDK Manager, or [build a portable sysroot on Linux](../reference/targets.md#experimental-android-builds-without-an-ndk) and skip the `ANDROID_NDK_HOME` step. In `Cargo.toml`, request a shared library:

```toml
[lib]
crate-type = ["cdylib"]
```

For a Java class `org.example.Probe` with a `public static native int answer()` method, export the matching JNI symbol from `src/lib.rs`:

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

Set the NDK path to your installed version. Replace `.24` with the app's `minSdk`, not its `targetSdk`. For an ARM64 device and an x86-64 emulator:

```sh
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
rustup target add aarch64-linux-android x86_64-linux-android
cargo portable doctor --target aarch64-linux-android.24
cargo portable build --release --target aarch64-linux-android.24
cargo portable build --release --target x86_64-linux-android.24
```

Copy each `libprobe.so` into the app module's `src/main/jniLibs` directory. Gradle uses Android ABI names rather than Rust triples:

| Cargo output directory | Gradle destination |
| --- | --- |
| `target/aarch64-linux-android/release/` | `jniLibs/arm64-v8a/` |
| `target/x86_64-linux-android/release/` | `jniLibs/x86_64/` |

Call `System.loadLibrary("probe")` before `Probe.answer()`. If loading fails, check that the APK contains the device's ABI. If linking fails on a newer Android API, see [Android API levels and NDK limits](../reference/targets.md#android-jni-libraries).

## Call Rust from iOS

For a pure Rust library, you can build both ARM64 archives on Linux without an Apple SDK. In `Cargo.toml`, request a static library:

```toml
[lib]
crate-type = ["staticlib"]
```

Export a C function from `src/lib.rs`:

```rust
#[unsafe(no_mangle)]
pub extern "C" fn probe_answer() -> i32 {
    42
}
```

Build each platform separately, using a deployment target no higher than the app's minimum iOS version:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cargo portable build --lib --release --target aarch64-apple-ios.15.0
cargo portable build --lib --release --target aarch64-apple-ios-sim.15.0
```

Link `target/aarch64-apple-ios/release/libprobe.a` for devices and `target/aarch64-apple-ios-sim/release/libprobe.a` for the simulator. Both contain ARM64 code, so `lipo` cannot combine them. Use an XCFramework to distribute both together.

In Xcode, include this declaration in the app's bridging header, then call `probe_answer()` from Swift:

```c
#include <stdint.h>
int32_t probe_answer(void);
```

Xcode handles the final link. See [iOS static libraries](../reference/targets.md#ios-static-libraries) for SDK requirements, archive checks, and XCFramework packaging.
