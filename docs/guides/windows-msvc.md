# Windows MSVC

Cross-compile to `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `arm64ec-pc-windows-msvc`, and `i686-pc-windows-msvc` from Linux, macOS, or Windows without Visual Studio, `cl.exe`, or `link.exe`.

## Fetching the MSVC runtime and Windows SDK

`*-pc-windows-msvc` targets link Microsoft's Visual C++ runtime and Windows SDK, even for pure Rust crates. Microsoft does not allow redistributing these files, so `cargo-portable` does not ship them. Fetch them once from Microsoft's Visual Studio servers, which prompts you to accept the [Visual Studio Build Tools license](https://go.microsoft.com/fwlink/?LinkId=2327714):

```sh
cargo portable fetch-msvc-sdk                      # x86_64; prompts to accept the license
cargo portable fetch-msvc-sdk --accept-license --arch aarch64,i686
cargo portable fetch-msvc-sdk --list               # list available CRT and SDK versions
cargo portable build --release --target x86_64-pc-windows-msvc
```

Each architecture downloads about 200 MB and occupies about 550 MB on disk. Every downloaded file is verified against the SHA-256 digest in Microsoft's manifest.

If `VisualStudio.vsman` fails checksum verification, the downloaded catalog differs from the one advertised by Microsoft's channel. This happens before version selection, so pinning an SDK version won't help. Builds can still use a previously fetched SDK or [an existing SDK](#using-an-existing-sdk).

For `arm64ec-pc-windows-msvc`, use `--arch arm64ec` or reuse an existing `aarch64` SDK with hybrid ARM64 libraries. ARM64EC lets ARM code interoperate with x64 code on Windows 11 on Arm. Some native dependencies assume the x64 calling convention implies x86 instructions. For example, `ring` 0.17.14 requires SSE2 when built for this target and fails to compile.

If `rust-lld` reports `undefined symbol: strlen (EC symbol)`, run `cargo portable doctor --target arm64ec-pc-windows-msvc`. A successful AArch64 link doesn't establish ARM64EC support. Check that the Windows 11 SDK supplies a hybrid `ucrt.lib` as well as hybrid system libraries such as `kernel32.lib`.

Pass `--crt-version <ver>` and `--sdk-version <ver>` to pin the Visual C++ runtime and Windows SDK versions. Builds use the SDK fetched most recently for each architecture.

### Using an existing SDK

If you already have an SDK directory in `xwin splat` layout (for example from `cargo-xwin`'s cache), set `CARGO_PORTABLE_MSVC_SDK` to that directory instead of running `fetch-msvc-sdk`:

```sh
CARGO_PORTABLE_MSVC_SDK=/path/to/xwin-sdk \
  cargo portable build --release --target x86_64-pc-windows-msvc
```

## C, C++, and CMake builds

For MSVC targets, `cc-rs` and CMake use a `clang-cl` wrapper that runs the configured `clang` in CL mode against Microsoft's headers and C++ standard library. Rust and CMake link with `rust-lld` in `lld-link` mode.

C++ compilation requires a Clang version accepted by the fetched MSVC STL:

- `fetch-msvc-sdk` defaults to Visual C++ runtime `14.51`, the newest version compatible with Clang 20.
- Runtime `14.52` and later require Clang 22. Pass `--crt-version 14.52` (or newer) only when building with Clang 22.

## Application manifests

Even a pure Rust binary can need `mt.exe` when it supplies a manifest to `rust-lld` with `/manifestinput`. If the linker reports `unable to find mt.exe in PATH`, install `llvm-mt` on `PATH`. `cargo-portable` exposes it as `mt.exe` for MSVC builds, including versioned installations such as `llvm-mt-18`. An existing `mt.exe` on `PATH` takes precedence.

CMake builds (`cmake-rs`) use Ninja and may need both `llvm-mt` and `llvm-rc` to embed manifests during compiler checks.

## Resource files, assembly, and static CRT

Some Windows crates need extra tools or Cargo settings:

- **`.rc` resource files in CMake builds**: install `llvm-rc`, `llvm-rc-NN`, or `rc` on `PATH`. Set `CMAKE_RC_COMPILER` or `RC` to choose a specific resource compiler.
- **`.asm` files assembled by `cc-rs`**: set `CC_MASM_ASM_<target>` to `llvm-ml` (for example `llvm-ml-20`), because `ml64.exe` is unavailable on non-Windows hosts.
- **Static CRT linking**: pass `-C target-feature=+crt-static` through `RUSTFLAGS` or `.cargo/config.toml`.
