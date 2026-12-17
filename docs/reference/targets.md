# Supported targets

Run `cargo portable targets` to list every supported Rust-to-clang mapping and check which Rust standard libraries are installed for your active toolchain.

## Target matrix

| Targets | Default baseline | Notes |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu[.<glibc>]`, `aarch64-unknown-linux-gnu[.<glibc>]`, `{armv7,arm,thumbv7neon}-unknown-linux-gnueabihf[.<glibc>]`, `{armv7,arm,armv5te}-unknown-linux-gnueabi[.<glibc>]`, `{i686,i586}-unknown-linux-gnu[.<glibc>]`, `powerpc64le-unknown-linux-gnu[.<glibc>]`, `s390x-unknown-linux-gnu[.<glibc>]` | glibc 2.17 | Supports glibc 2.17 to 2.44. Links glibc dynamically. |
| `riscv64gc-unknown-linux-gnu[.<glibc>]` | glibc 2.29 | Supports glibc 2.29 to 2.44. |
| `riscv64a23-unknown-linux-gnu[.<glibc>]` | glibc 2.39 | Supports glibc 2.39 to 2.44. Requires an [RVA23-capable CPU](https://doc.rust-lang.org/rustc/platform-support/riscv64a23-unknown-linux-gnu.html). For QEMU, use `QEMU_CPU=rva23u64` with a version that supports this profile. |
| `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.36 | Supports glibc 2.36 to 2.44. |
| `{x86_64,aarch64,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv7}-unknown-linux-musleabihf` | Static musl | Static linking via rustup's self-contained musl; `cdylib` and `-C target-feature=-crt-static` binaries link dynamically. |
| `{riscv64gc,loongarch64,powerpc64}-unknown-linux-musl` | Dynamic musl | Rust executables and `cdylib` link dynamically by default. Use `-C target-feature=+crt-static` for static executables. |
| `x86_64-apple-darwin[.<version>]` | macOS 10.12 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `aarch64-apple-darwin[.<version>]` | macOS 11.0 | Built-in `libSystem` and framework stubs; set `SDKROOT` for a full SDK. See [macOS](../guides/macos.md). |
| `universal2-apple-darwin[.<version>]` | macOS 11.0 | Builds both macOS targets and merges binaries, dylibs, and `.a` archives into `target/universal2-apple-darwin/`. |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,aarch64}-pc-windows-gnullvm` | MinGW | Import libraries downloaded once from `static.rust-lang.org`. `windows-gnu` raw-dylib imports (`windows-sys` 0.60+) use a built-in `dlltool`. For ARM64 Windows with GNU/LLVM, use `aarch64-pc-windows-gnullvm`. |
| `{x86_64,aarch64,i686}-pc-windows-msvc` | MSVC SDK | Requires Microsoft's Visual C++ runtime and Windows SDK via `cargo portable fetch-msvc-sdk` or `CARGO_PORTABLE_MSVC_SDK`. See [Windows MSVC](../guides/windows-msvc.md). |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 | Supports FreeBSD 14 or later. |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 | Supports NetBSD 10.1 or later. |
| `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip1-threads` | WASI | C and C++ (`-fno-exceptions`; single-threaded for `wasip1`/`wasip2`, threaded for `wasip1-threads`). Older Apple Clang lacks the `wasm32` target; use Homebrew LLVM or `zig` on macOS. |

## Dynamic musl targets

Rust and native C dependencies use LP64D on RISC-V and LoongArch, and big-endian ELFv2 on `powerpc64`. Use matching native libraries. Neither little-endian `powerpc64le` nor big-endian ELFv1 objects are compatible with `powerpc64-unknown-linux-musl`.

For [QEMU runs](../guides/building.md), pass `--runtime` a real musl root. Alpine's `riscv64` and `loongarch64` roots supply the corresponding loaders. Alpine only ships little-endian PowerPC64. For `qemu-ppc64`, use a big-endian musl root containing `/lib/ld-musl-powerpc64.so.1`. Upstream musl resolves the `libc.musl-ppc64.so.1` dependency to the loader itself, so no separate file with that name is needed.

For a standalone executable, skip the runtime by linking statically:

```sh
RUSTFLAGS='-C target-feature=+crt-static' cargo portable run --target powerpc64-unknown-linux-musl --runner qemu
```

Rust skips `cdylib` output with `+crt-static`. Leave the default in place when building shared libraries.

## Version suffixes

Only Linux glibc (`*-linux-gnu*`), macOS (`*-apple-darwin`), FreeBSD (`*-unknown-freebsd`), and NetBSD (`*-unknown-netbsd`) accept version suffixes:

- Linux glibc: `<triple>.<major>.<minor>` (for example `aarch64-unknown-linux-gnu.2.17`).
- macOS: `<triple>.<major>.<minor>` or `<triple>.<major>.<minor>.<patch>` (for example `aarch64-apple-darwin.13.0`).
- FreeBSD and NetBSD: `<triple>.<major>` or `<triple>.<major>.<minor>` (for example `x86_64-unknown-freebsd.15`, `x86_64-unknown-netbsd.10.1`).

Always pass the plain Rust triple without a version suffix to `rustup target add`.
