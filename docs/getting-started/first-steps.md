---
icon: lucide/rocket
---

# Your first cross-build

In this tutorial, you create a small Rust binary, cross-compile it for Linux ARM64 pinned to glibc 2.17, and verify the output binary with `cargo portable audit`. The steps work from Linux, macOS, or Windows with no Docker or cross-GCC installed.

Before you start, [install `cargo-portable`](installation.md) and confirm `rustup` has an active Rust toolchain.

## 1. Create a binary project

Create a new Cargo binary named `hello` and enter its directory:

```sh
cargo new --bin hello
cd hello
```

You should see ``Created binary (application) `hello` package``.

## 2. Check your environment with `doctor`

Check that your host can cross-compile for `aarch64-unknown-linux-gnu.2.17`:

```sh
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
```

`doctor` reads your toolchain and cache settings without downloading files or modifying your system. You should see output similar to:

```text
[ok] rustc 1.99.0 (x86_64-unknown-linux-gnu), sysroot: /home/you/.rustup/toolchains/stable-...
rust-lld: /home/you/.rustup/toolchains/stable-.../rust-lld
[ok] Cache: /home/you/.cache/cargo-portable (exists)
Target: aarch64-unknown-linux-gnu.2.17 (clang: aarch64-linux-gnu)
Deployment baseline: glibc 2.17
[info] Will run `rustup target add aarch64-unknown-linux-gnu --toolchain stable-...`
[optional] C/C++: ...
```

The `[optional]` lines for C and C++ do not block pure Rust builds. If `doctor` prints a `[blocker]` line, follow its suggested fix before continuing.

## 3. Build the Linux ARM64 binary

Cross-compile `hello` in release mode for glibc 2.17:

```sh
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

On the first run, `cargo-portable` installs the `aarch64-unknown-linux-gnu` standard library with `rustup`, generates a cached glibc 2.17 link sysroot, and invokes Cargo. When Cargo finishes, you should see:

```text
   Compiling hello v0.1.0 (/path/to/hello)
    Finished `release` profile [optimized] target(s) in ...
```

Cargo writes the compiled binary to `target/aarch64-unknown-linux-gnu/release/hello`.

## 4. Verify the binary with `audit`

Check that the compiled binary matches the target architecture and glibc 2.17 baseline:

```sh
cargo portable audit --target aarch64-unknown-linux-gnu.2.17 \
  target/aarch64-unknown-linux-gnu/release/hello
```

Because `audit` reads the ELF binary headers directly, it works on any host OS. You should see:

```text
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.17 (GLIBC_2.17 from libc.so.6)
```

`cargo portable audit` exits with status `0` because the binary is an AArch64 ELF executable using the standard loader and requiring glibc 2.17 or older.

## Where to go next

Continue with these pages to explore more workflows and concepts:

- Learn how generated link sysroots and host isolation work in [How cargo-portable works](../explanation/how-it-works.md).
- Pin versions, isolate multiple builds, and pass `--audit` during builds in [Build and pin targets](../guides/building.md).
- Configure C and C++ dependencies or `--native-prefix` in [Build C and C++ dependencies](../guides/c-and-cpp.md).
- Browse every target triple in [Supported targets](../reference/targets.md), or run `cargo portable targets` locally to see which standard libraries are already installed.
