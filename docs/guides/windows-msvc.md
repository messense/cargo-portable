---
icon: lucide/app-window
---

# Cross-compile for Windows MSVC

Build `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `arm64ec-pc-windows-msvc`, and `i686-pc-windows-msvc` binaries from Linux, macOS, or Windows without Visual Studio, `cl.exe`, or `link.exe`.

For Visual C++ runtime and Clang version compatibility, and Windows auxiliary tool lookup (`llvm-mt`, `llvm-rc`, `llvm-ml`), see [Compilers, hosts, and C++ runtimes](../reference/compilers.md).

For `x86_64-pc-windows-msvc`, you can [opt into mold](linkers-and-pgo.md#opt-into-mold-for-windows-msvc) instead of the default `rust-lld`.

## Fetch the MSVC runtime and Windows SDK

`*-pc-windows-msvc` targets require Microsoft's Visual C++ runtime and Windows SDK even for pure Rust crates. Fetch them once from Microsoft's Visual Studio servers (prompts you to accept the [Visual Studio Build Tools license](https://go.microsoft.com/fwlink/?LinkId=2327714)):

```sh
cargo portable fetch-msvc-sdk                      # x86_64; prompts to accept the license
cargo portable fetch-msvc-sdk --accept-license --arch aarch64,i686
cargo portable fetch-msvc-sdk --list               # list available CRT and SDK versions
cargo portable build --release --target x86_64-pc-windows-msvc
```

Each architecture downloads about 200 MB and takes about 550 MB on disk. Pass `--crt-version <ver>` and `--sdk-version <ver>` to pin versions (default CRT is `14.51` for Clang 20+ compatibility; pass `--crt-version 14.52` or newer only when building with Clang 22). Fetch all architectures you need together because they share one active version pair.

If you accept Microsoft's license, you can let `prepare` fetch the SDK before it prepares your targets. In CI, [set consent on the setup step](integration/github-actions.md#prepare-windows-msvc-targets).

```sh
CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true cargo portable prepare \
  --target x86_64-pc-windows-msvc --target aarch64-pc-windows-msvc
```

## Reuse an existing `xwin` SDK

If you already have an SDK directory in `xwin splat` layout (for example from `cargo-xwin`), point `CARGO_PORTABLE_MSVC_SDK` at it instead of running `fetch-msvc-sdk`:

```sh
CARGO_PORTABLE_MSVC_SDK=/path/to/xwin-sdk \
  cargo portable build --release --target x86_64-pc-windows-msvc
```

## Build for ARM64EC

Use `--arch arm64ec` or reuse an `aarch64` SDK that includes hybrid ARM64 libraries:

```sh
cargo portable fetch-msvc-sdk --accept-license --arch arm64ec
cargo portable build --release --target arm64ec-pc-windows-msvc
```

Some native crates assume the x64 calling convention implies x86 instructions and fail to compile on ARM64EC (for example, `ring` 0.17.14 requires SSE2).

## Configure manifests, resources, assembly, and static CRT

- **Application manifests (`/manifestinput`):** If `rust-lld` reports `unable to find mt.exe in PATH`, install `llvm-mt` (or `llvm-mt-NN`) on `PATH`. `cargo-portable` exposes it as `mt.exe` unless a real `mt.exe` is already on `PATH`.
- **CMake and `.rc` resource files:** Install Ninja, `llvm-mt`, and `llvm-rc` (or `llvm-rc-NN`) on `PATH`. Override the resource compiler with `CMAKE_RC_COMPILER` or `RC`.
- **`.asm` files assembled by `cc-rs`:** Set `CC_MASM_ASM_<target>` to `llvm-ml` (for example `llvm-ml-20`) on non-Windows hosts where `ml64.exe` is absent.
- **Static CRT linking:** Pass `-C target-feature=+crt-static` through `RUSTFLAGS` or `.cargo/config.toml`.

## Troubleshoot MSVC builds

- **`VisualStudio.vsman` fails checksum verification:** The downloaded catalog differs from the digest advertised by Microsoft's channel before version selection, so pinning an SDK version does not bypass it. Continue using a previously cached SDK or set `CARGO_PORTABLE_MSVC_SDK` to an existing SDK.
- **`rust-lld` reports `undefined symbol: strlen (EC symbol)` on ARM64EC:** Run `cargo portable doctor --target arm64ec-pc-windows-msvc`. A working AArch64 link does not prove ARM64EC support; confirm your Windows 11 SDK includes both a hybrid `ucrt.lib` and hybrid system libraries such as `kernel32.lib`.
