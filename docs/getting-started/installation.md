# Installation

Install `cargo-portable` with a standalone installer, `cargo-binstall`, Cargo from source, or the official GitHub Action.

## Standalone installers

Choose the [release archive](https://github.com/messense/cargo-portable/releases) for the **host** that runs `cargo-portable`. The [targets you can build for](../reference/targets.md) are independent of the host.

| Host | Architectures |
| --- | --- |
| Linux (glibc) | `x86_64`, `i686`, `aarch64`, `armv7` (hard float), `arm` (soft and hard float), `loongarch64`, `powerpc64le`, `riscv64gc`, `s390x` |
| Linux (static musl) | `x86_64`, `i686`, `aarch64`, `armv7` and `arm` (hard float), `loongarch64`, `powerpc64`, `powerpc64le`, `riscv64gc` |
| macOS | `x86_64`, `aarch64` |
| Windows (MSVC) | `x86_64`, `i686`, `aarch64` |

GNU/Linux binaries require glibc 2.17 or later, except `riscv64gc` (2.29) and `loongarch64` (2.36). If the installer cannot detect your Linux ABI, unpack `cargo-portable-<host-triple>.tar.xz` and put `cargo-portable` on `PATH`.

On Linux and macOS, run the shell installer:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh
```

On Windows, run the PowerShell installer:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"
```

Windows MSI installers are also attached to each GitHub release.

To verify a downloaded archive or MSI against GitHub build attestations before extracting it:

```sh
gh attestation verify cargo-portable-x86_64-unknown-linux-gnu.tar.xz \
  --repo messense/cargo-portable \
  --signer-workflow messense/cargo-portable/.github/workflows/release.yml \
  --deny-self-hosted-runners
```

## Updating cargo-portable

If you installed `cargo-portable` with the shell or PowerShell installer, update in place with `self update`. Installing an update requires a recent [GitHub CLI](https://cli.github.com/) signed in with `gh auth login` to verify the release attestation; `--dry-run` does not need `gh`.

```sh
cargo portable self update --dry-run  # Check for a newer stable release
cargo portable self update            # Verify and install it
```

Pass `--version <version>` to install a specific attested release, including a downgrade. `cargo portable update` still runs `cargo update` for your project dependencies.

The updater verifies the archive's SHA-256 checksum, checks its GitHub build attestation for the requested tag, and runs the new binary with `--version` before replacing the executable. It leaves `PATH` unchanged.

- For manual archives, MSIs, package managers, or `cargo install` (which omits the `self-update` feature by default), update using your original installation method.
- Releases at or before 0.6.0 lack attestations; rerun the shell or PowerShell installer to upgrade from them.
- If an interrupted Windows update leaves `cargo-portable.exe` missing, rename `cargo-portable.previous.exe` in the same directory back to `cargo-portable.exe`. If the executable and install receipt disagree, rerun the installer.

## With cargo-binstall

Install a prebuilt binary through [`cargo-binstall`](https://github.com/cargo-bins/cargo-binstall):

```sh
cargo binstall cargo-portable
```

## From source

Build and install from crates.io:

```sh
cargo install cargo-portable
```

## In GitHub Actions

Use [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) to verify and install a release, add Rust targets, configure Clang, and cache sysroots:

```yaml
- uses: dtolnay/rust-toolchain@stable
- uses: messense/setup-cargo-portable@dfcc66289a2ea28690d5c7132cfdb337d13951ba
  with:
    targets: aarch64-unknown-linux-gnu.2.17
    prepare: 'true'
    cache: 'true'
```

See the [GitHub Actions guide](../guides/integration/github-actions.md) for full workflow examples, SHA-256 pinning, and action inputs.

## Prerequisites

- **Pure Rust builds** for standard published targets need only a `rustup` toolchain, and `cargo-portable` installs missing target libraries automatically. Targets without prebuilt `std` need nightly Rust with `rust-src`, and a few architectures require [mold or GNU `ld`](../guides/building.md#targets-that-require-mold-or-gnu-ld). See [Supported targets](../reference/targets.md).
- **C dependencies** use [bundled Clang](../guides/c-and-cpp.md#bundled-clang) on `x86_64` and `aarch64` GNU/Linux, macOS, and Windows releases. Other hosts and source builds need `clang` or `zig` (`zig clang`).
- **C++ dependencies** using `libc++` need Clang 16 or newer, Apple Clang 15 or newer, or a compatible `zig clang`.
- **Windows MSVC targets** need Microsoft's Visual C++ runtime and Windows SDK via `cargo portable fetch-msvc-sdk` or `CARGO_PORTABLE_MSVC_SDK`. See the [Windows MSVC guide](../guides/windows-msvc.md).
- **Android targets** use Android NDK r28 or newer (`ANDROID_NDK_HOME`) by default, or the [experimental portable backend](../reference/targets.md#experimental-android-builds-without-an-ndk) on Linux.
- **macOS frameworks outside the built-in stubs** need a full Apple SDK via `SDKROOT` or `cargo portable fetch-macos-sdk`. See the [macOS guide](../guides/macos.md).

## Verify the installation

Check that Cargo discovers the subcommand and list supported targets:

```sh
cargo portable --version
cargo portable targets
```

Continue to [First steps](first-steps.md) to run your first cross-build.
