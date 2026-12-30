---
icon: lucide/download
---

# Install and update cargo-portable

Install `cargo-portable` using a standalone installer, `cargo-binstall`, Cargo from source, or GitHub Actions. Prebuilt releases are published for Linux (glibc and static musl), macOS, and Windows; see [Supported host platforms](../reference/compilers.md#supported-host-platforms) for the full architecture list. The targets you can cross-compile to do not depend on your host.

## Install with a standalone installer

On Linux and macOS, run the shell installer:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh
```

On Windows, run the PowerShell installer:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"
```

Windows MSI installers are attached to each [GitHub release](https://github.com/messense/cargo-portable/releases). If the shell installer cannot detect your Linux ABI, download `cargo-portable-<host-triple>.tar.xz` from the release page, unpack it, and place `cargo-portable` on `PATH`.

### Verify a downloaded archive

To check a downloaded release archive or MSI against GitHub build attestations before extracting it, run:

```sh
gh attestation verify cargo-portable-x86_64-unknown-linux-gnu.tar.xz \
  --repo messense/cargo-portable \
  --signer-workflow messense/cargo-portable/.github/workflows/release.yml \
  --deny-self-hosted-runners
```

## Updating cargo-portable

If you installed `cargo-portable` with the shell or PowerShell installer, update in place with `self update`. By default, installation requires a recent [GitHub CLI](https://cli.github.com/) signed in with `gh auth login` so `cargo-portable` can verify the release attestation. `--dry-run` does not require `gh`.

```sh
cargo portable self update --dry-run  # Check for a newer stable release
cargo portable self update            # Verify and install it
```

Pass `--version <version>` to install a specific attested release, including a downgrade. `cargo portable update` continues to run `cargo update` for project dependencies.

The updater verifies the archive's SHA-256 checksum, checks its GitHub build attestation for the requested tag, and runs the new binary with `--version` before replacing the executable. It leaves `PATH` unchanged.

!!! warning
    Without an attestation, the updater cannot confirm that the release workflow built the archive for the requested tag. An attacker who replaces both the archive and its checksum could run code on your machine during the version check.

If you trust the release independently, run `cargo portable self update --skip-attestation` to install without `gh` for this update only. The updater warns before extraction and still checks the install receipt, checksum, and binary version.

- For manual archives, MSIs, package managers, or `cargo install` (which omits the `self-update` feature by default), update with your original installation method.
- Releases at or before 0.6.0 lack build attestations; rerun the shell or PowerShell installer to upgrade from them.
- If an interrupted Windows update leaves `cargo-portable.exe` missing, rename `cargo-portable.previous.exe` in the same directory back to `cargo-portable.exe`. If the executable and install receipt disagree, rerun the installer.

## Install with `cargo-binstall`

```sh
cargo binstall cargo-portable
```

## Install from source

Build and install from crates.io:

```sh
cargo install cargo-portable
```

Source builds omit bundled Clang, embedded header packs, and `self update` by default.

Official release binaries include the experimental [`cargo portable native lock` command](../guides/native-dependencies.md).
To generate or update `Portable.lock` with a source build, use `cargo install cargo-portable --features native-lock`.
Building from an existing lock works without this feature.

## Install in GitHub Actions

Use [`messense/setup-cargo-portable`](https://github.com/messense/setup-cargo-portable) in your workflow:

```yaml
- uses: dtolnay/rust-toolchain@stable
- uses: messense/setup-cargo-portable@6496d04d90bc36e4479ca514fd992c14ff20b345
  with:
    targets: aarch64-unknown-linux-gnu.2.17
    prepare: 'true'
    cache: 'true'
```

See [Cross-compile in GitHub Actions](../guides/integration/github-actions.md) for pinned workflows, matrix builds, and auditing.

## Prerequisites

- **Pure Rust builds:** Standard published targets require only a `rustup` toolchain; `cargo-portable` installs missing target libraries automatically. Targets without prebuilt `std` require nightly Rust with `rust-src`, and a few architectures require [external linkers](../reference/compilers.md#targets-requiring-external-linkers). See [Supported targets](../reference/targets.md).
- **C and C++ dependencies:** Official `x86_64` and `aarch64` releases on GNU/Linux, macOS, and Windows ship [bundled Clang](../reference/compilers.md#bundled-clang-and-embedded-headers). Other hosts and source builds require system `clang` or `zig`. `libc++` requires Clang 16 or newer, Apple Clang 15 or newer, or a compatible `zig clang`.
- **Windows MSVC targets:** Fetch Microsoft's Visual C++ runtime and Windows SDK with `cargo portable fetch-msvc-sdk`, or point `CARGO_PORTABLE_MSVC_SDK` at an existing SDK. See [Cross-compile for Windows MSVC](../guides/windows-msvc.md).
- **Android targets:** Install Android NDK r28 or newer (`ANDROID_NDK_HOME`), or use the [portable backend](../reference/targets.md#experimental-android-builds-without-an-ndk) on Linux.
- **macOS frameworks outside built-in stubs:** Point `SDKROOT` at a full Apple SDK or run `cargo portable fetch-macos-sdk`. See [Cross-compile for macOS](../guides/macos.md).

## Verify the installation

Check that Cargo discovers the subcommand and list supported targets:

```sh
cargo portable --version
cargo portable targets
```

If you are new to `cargo-portable`, continue to [Your first cross-build](first-steps.md).
