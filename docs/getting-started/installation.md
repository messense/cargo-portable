# Installation

Install `cargo-portable` with a standalone installer, `cargo-binstall`, Cargo from source, or the official GitHub Action.

## Standalone installers

Prebuilt binaries for Linux, macOS, and Windows are attached to each [GitHub release](https://github.com/messense/cargo-portable/releases).

On Linux and macOS, run the shell installer:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh
```

On Windows, run the PowerShell installer:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"
```

Windows MSI installers are also attached to each GitHub release.

For releases that include build attestations, verify a downloaded archive or MSI with the GitHub CLI before extracting or installing it. For example:

```sh
gh attestation verify cargo-portable-x86_64-unknown-linux-gnu.tar.xz \
  --repo messense/cargo-portable \
  --signer-workflow messense/cargo-portable/.github/workflows/release.yml \
  --deny-self-hosted-runners
```

## Updating cargo-portable

If you used the shell or PowerShell installer above, install a recent [GitHub CLI](https://cli.github.com/) and run `gh auth login` to verify release attestations. A dry run only checks availability and does not need `gh`.

```sh
cargo portable self update --dry-run  # Check for a newer stable release
cargo portable self update            # Install it
```

Use `cargo portable self update --version <version>` to select a specific attested release, including a downgrade. Older archives such as the 0.6.0 x86-64 GNU/Linux release lack attestations and cannot be installed this way. If you're running 0.6.0 or earlier, rerun the installer above to upgrade.

If an interrupted Windows update leaves `cargo-portable.exe` missing, rename `cargo-portable.previous.exe` in the same directory back to `cargo-portable.exe`. If the executable and receipt versions disagree, rerun the installer.

`cargo-portable self update` works without Cargo. It checks the install receipt against the running executable's path and version. A receipt cannot distinguish a same-version replacement at the same path.

Before extraction, the updater checks the published SHA-256 checksum and uses `gh attestation verify` to confirm that the project's release workflow attested the archive for the requested tag on a GitHub-hosted runner. The same signed entry must match both the archive name for your platform and the SHA-256 of the downloaded bytes. If verification fails or the release has no attestation, the update stops without running the candidate or changing the installation. Otherwise, the updater runs the verified binary with `--version` before replacing the old one. It leaves `PATH` unchanged.

For a manually unpacked archive, an MSI, or a package manager install, update using the original installation method. Source builds omit the `self-update` feature by default. `cargo portable update` still runs `cargo update` for your project dependencies.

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
- uses: messense/setup-cargo-portable@main
  with:
    targets: aarch64-unknown-linux-gnu.2.17
    prepare: 'true'
    cache: 'true'
```

See the [GitHub Actions guide](../guides/integration/github-actions.md) for full workflow examples, SHA-256 pinning, and action inputs.

## Prerequisites

- **Pure Rust builds** for Linux, macOS (using built-in framework stubs), Windows GNU and gnullvm, FreeBSD, NetBSD, WASI, and iOS static libraries require only `rustup` and the Rust standard library for each target (`rustup target add <triple>`).
- **C dependencies** can use [bundled Clang](../guides/c-and-cpp.md), a stock `clang` binary, or `zig` (`zig clang`). The musl host release requires external Clang or Zig for C and C++.
- **C++ dependencies** using `libc++` require Clang 16 or newer, Apple Clang 15 or newer, or a compatible `zig clang`.
- **Windows MSVC targets** require Microsoft's Visual C++ runtime and Windows SDK. Run `cargo portable fetch-msvc-sdk` or point `CARGO_PORTABLE_MSVC_SDK` at an existing SDK. See the [Windows MSVC guide](../guides/windows-msvc.md).
- **Android targets** require a local Android NDK r28 or newer pointed to by `ANDROID_NDK_HOME`. See [Android JNI libraries](../reference/targets.md#android-jni-libraries).
- **macOS frameworks outside the built-in stubs** require an Apple SDK pointed to by `SDKROOT` or downloaded with `cargo portable fetch-macos-sdk`. See the [macOS guide](../guides/macos.md).

## Verify the installation

Check that Cargo discovers the subcommand and list supported targets:

```sh
cargo portable --version
cargo portable targets
```

Continue to [First steps](first-steps.md) to run your first cross-build.
