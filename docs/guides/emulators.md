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

!!! warning
    Do not pass `cargo-portable`'s generated sysroot to `--runtime`. The generated sysroot contains link-time stubs without executable code. See [Link stubs instead of runtime sysroots](../explanation/how-it-works.md#link-stubs-instead-of-runtime-sysroots).

For a [supported glibc runtime](../reference/cli.md), run the command once online to download and cache the matching loader and libraries. You can then repeat the command with `--offline`.

```sh
cargo portable test --target aarch64-unknown-linux-gnu.2.17 --runner qemu
```

For other glibc versions, dynamic musl binaries or a custom runtime, pass `--runtime <root>` pointing to a directory containing the target dynamic loader and real shared libraries. For example, on Debian or Ubuntu, install `qemu-user`, `libc6-arm64-cross` and `libgcc-s1-arm64-cross`:

```sh
cargo portable run --target aarch64-unknown-linux-gnu.2.17 \
  --runner qemu --runtime /usr/aarch64-linux-gnu -- 'two words'
```

`--runner qemu` selects the matching QEMU user-mode binary (such as `qemu-aarch64`), and `--runtime` sets `QEMU_LD_PREFIX`.

For Linux glibc targets, install the target packages in a [native prefix](../reference/cli.md) that matches your runtime. Pass the same prefix to `run` or `test` to load its shared libraries without copying them into the runtime. For example, use an ARM64 Pixi environment named `arm64` with a glibc 2.41 runtime.

```sh
cargo portable test --target aarch64-unknown-linux-gnu.2.41 \
  --native-prefix .pixi/envs/arm64 \
  --runner qemu
```

Configure data files such as CA bundles separately. QEMU user mode does not isolate the host filesystem.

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
