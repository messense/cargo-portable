# Repository scripts

Run these commands from the repository root. The top level holds the commands
used by contributors and pack builders. [`ci/`](ci/) holds individual workflow
checks and platform runners. Look up their prerequisites in the calling
[workflow](../.github/workflows/).
[`sources.py`](sources.py) is a library: put downloads, `data.rs` access and
pack archive changes there instead of in individual scripts.
[`tests/`](tests/) holds the Python tests, which need no network. Run them with
`python3 -I -m unittest discover -s scripts/tests`.

| Task | Start here |
| --- | --- |
| Build and run cross-target fixtures | [`ci-test.sh`](ci-test.sh) lists modes and target filters. Build `cargo-portable` with `cargo build --release --locked` first. |
| Check Android JNI linking | [`ci-android.sh`](ci-android.sh) uses the Android NDK by default. Set `CARGO_PORTABLE_ANDROID_BACKEND=portable` to test the portable backend. |
| Test published Rust applications | [`check-apps.py`](check-apps.py) builds and runs pinned applications. |
| Test standalone C and C++ projects | [`check-standalone.py`](check-standalone.py) cross-builds pinned sources and runs them under QEMU (see below). |
| Compare glibc stubs with real libraries | [`check-glibc-abi.py`](check-glibc-abi.py) accepts two directories or `--pinned` and a cargo-portable binary. The `glibc-abi` job sets up the toolchains. |
| Verify QEMU runtime archives | Run [`python3 scripts/check-glibc-runtimes.py`](check-glibc-runtimes.py) to verify all downloads against `runtime.json`. After reviewing new source URLs, pass `--update aarch64-unknown-linux-gnu.2.17` to regenerate just that spec's checksums. |
| Regenerate ABI snapshots | [`update-cabi.py`](update-cabi.py) uses the generators and checksums in [`cabi/`](cabi/). |
| Refresh Zig data or build header packs | [`update-data.py`](update-data.py) refreshes vendored files. [`build-header-pack.py`](build-header-pack.py) produces packs for [`check-header-pack.sh`](check-header-pack.sh) to verify. |
| Prepare release inputs | [`download-clang.sh`](download-clang.sh), [`download-headers.py`](download-headers.py) and [`rust-notices.py`](rust-notices.py) supply the embedded build features. |

See [Architecture](../ARCHITECTURE.md) for the upstream sources, version
boundaries and platform-specific regeneration steps.

## Standalone corpus (opt-in, Linux)

Use Python 3.12+, Clang 16+ with AArch64 support, GNU Make, pkg-config,
CMake, Ninja and `qemu-aarch64`. Install the ARM64 runtime (on Debian,
`libc6-arm64-cross` and `libgcc-s1-arm64-cross`) or set `QEMU_LD_PREFIX`
if it is not in `/usr/aarch64-linux-gnu`.

```sh
rustup target add aarch64-unknown-linux-gnu
cargo build --release --locked
python3 scripts/check-standalone.py target/release/cargo-portable
```

The runner downloads and verifies the upstream archives on every run, then
builds in a temporary directory. The audit checks the glibc 2.17 link target;
QEMU uses the installed runtime, which can be newer. No CI job runs this suite.
