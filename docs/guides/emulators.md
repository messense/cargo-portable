---
icon: lucide/monitor-play
---

# Run and test under emulators

Execute cross-compiled binaries and Cargo test suites with `cargo portable run` and `cargo portable test` using QEMU, Wine, or Wasmtime.

By default, `run` and `test` use Cargo's normal runner behavior. To use an emulator, install it on `PATH` and pass `--runner` before `--`. Cargo forwards everything after `--` to your binary or test harness.

## Run Linux binaries under QEMU

Static musl binaries run under QEMU without extra libraries:

```sh
cargo portable test --target armv7-unknown-linux-musleabihf --runner qemu -- --nocapture
```

For glibc or dynamic musl binaries, pass `--runtime <root>` pointing to a directory containing the target dynamic loader and real shared libraries (for example on Debian or Ubuntu, install `qemu-user`, `libc6-arm64-cross`, and `libgcc-s1-arm64-cross`):

```sh
cargo portable run --target aarch64-unknown-linux-gnu.2.17 \
  --runner qemu --runtime /usr/aarch64-linux-gnu -- 'two words'
```

`--runner qemu` selects the matching QEMU user-mode binary (such as `qemu-aarch64`), and `--runtime` sets `QEMU_LD_PREFIX`.

!!! warning
    Do not pass `cargo-portable`'s generated sysroot to `--runtime`. The generated sysroot contains link-time stubs without executable code. See [Link stubs instead of runtime sysroots](../explanation/how-it-works.md#link-stubs-instead-of-runtime-sysroots).

For dynamic musl targets (`riscv64gc`, `loongarch64`, `powerpc64`) or CPU-specific targets (`riscv64a23`, MIPS Release 6), see the runtime and `QEMU_CPU` notes in [Supported targets](../reference/targets.md).

## Run Windows binaries under Wine

Install Wine on `PATH` and pass `--runner wine`:

```sh
cargo portable run --target x86_64-pc-windows-gnu --runner wine
```

Wine executes any Windows target architecture supported by your local Wine installation.

## Run WASI binaries under Wasmtime

Install Wasmtime on `PATH` and pass `--runner wasmtime`:

```sh
cargo portable test --target wasm32-wasip1 --runner wasmtime
```

## Override with Cargo runner configuration

An existing Cargo runner in `.cargo/config.toml`, `CARGO_TARGET_<TRIPLE>_RUNNER`, or `--config` takes precedence over `--runner` and `--runtime`.
