# cross-sysroot

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cross-sysroot.svg)](https://crates.io/crates/cross-sysroot)
[![docs.rs](https://docs.rs/cross-sysroot/badge.svg)](https://docs.rs/cross-sysroot/)

Generate cross-compilation sysroots for Rust targets using only `rustc` and
`rust-lld` from the rustup toolchain, plus an optional clang for C and C++.
It is the library behind
[cargo-portable](https://github.com/messense/cargo-portable).

For each target it prepares, and caches:

- glibc targets at any version from 2.17: stub `libc.so.6`, `libm.so.6` and
  the other glibc libraries, exporting each symbol only at the versions that
  release had, plus `Scrt1.o`, `crtbeginS.o`, `libc_nonshared.a` and a
  `libgcc_s.so.1` stub;
- FreeBSD and NetBSD targets at any release: stub libraries from zig's BSD
  symbol lists, plus `Scrt1.o` and `crtbeginS.o` (and `crtendS.o` on NetBSD);
- illumos and Solaris (`x86_64`): stub libraries from the public symbols of
  the illumos sysroot's libraries, plus `crt1.o` and `crtbegin.o`;
- macOS targets: a minimal SDK with `libSystem.tbd` and link stubs for
  common framework APIs, `libobjc` and `libiconv` (no framework headers);
- Windows GNU (`x86_64`, `i686`) and gnullvm (`x86_64`, `aarch64`) targets:
  rust-mingw's import libraries checked against their published sha256,
  compat helpers for msvcrt, and on-demand import libraries generated from
  mingw-w64 `.def` files;
- for C and C++ (including C for `wasm32-wasip1` and `wasm32-wasip2`): clang
  flags pointing at headers downloaded per OS, and libc++/libc++abi built
  once per target and compiler version.

Everything is assembled with `rustc --emit=obj` and `global_asm!`, so no
binutils, gcc or cross toolchain is needed.

```rust,no_run
use cross_sysroot::{Target, Toolchain};

fn main() -> anyhow::Result<()> {
    let tc = Toolchain::detect()?;
    let target = Target::parse("aarch64-unknown-linux-gnu.2.17")?;
    let sysroot = cross_sysroot::prepare(&tc, &target)?;
    // Pass this directory to rust-lld with -L, next to sysroot/Scrt1.o.
    println!("{:?}", sysroot.dir);
    Ok(())
}
```

The cache lives in `$CARGO_PORTABLE_CACHE_DIR`, by default the platform
cache directory plus `cargo-portable`.

## Maintaining data and header packs

- **Refreshing illumos stubs:** run `scripts/update-illumos-stubs.py` to
  regenerate `data/illumos.symbols` from the pinned illumos sysroot archive.
- **Refreshing macOS stubs:** run `scripts/update-macos-stubs.py` to regenerate
  the stubs from pinned Rust bindings and curated imports. The script checks
  each crate's attribution and MIT terms against `data/LICENSES`.
- **Refreshing expanded macOS coverage:** `python3 -I scripts/build-objc2-stubs.py overlay.tar.xz`
  (Python 3.11+) builds a candidate overlay from pinned `objc2` Rust
  bindings and the curated stubs, without reading an Apple SDK. Use this
  unfiltered archive to collect observations for the distributed facts below.
  Filtered archives are for local audits only. The unfiltered overlay selects
  frameworks by platform, but a declaration doesn't guarantee that a symbol
  exists on a particular macOS version or architecture. It includes private
  window blur imports used by winit. Keep it out of releases pending review of
  [upstream's SDK licensing caveat](https://github.com/madsmtm/objc2/blob/7b1abfd750a2cacaea71d6a56ecfb83cb7de560b/LICENSE.md#apple-sdks).
- **Checking historical runtime exports:** mount a trusted macOS system image
  read-only and keep it unchanged during the scan. Set `ROOT` to its mount point
  and `CACHE` to the main dyld cache file, keeping any subcaches beside it.
  For Big Sur, for example, use `CACHE="$ROOT/System/Library/dyld/dyld_shared_cache_arm64e"`.
  Run once per cache architecture, using the version and build from that image's
  `System/Library/CoreServices/SystemVersion.plist`:

  ```sh
  cargo run --locked -p cross-sysroot --example scan-macos-runtime -- \
    "$ROOT" "$CACHE" 11.0.1 20B29 > runtime.json.gz
  python3 -I scripts/check-objc2-runtime.py overlay.tar.xz runtime.json.gz runtime.csv
  ```

  On an Apple silicon Mac running Sequoia or Tahoe, scan the installed caches
  with the system root for framework symlinks. Keep the OS unchanged while
  scanning. Use the actual release, not the major version's `.0` release:

  ```sh
  version=$(sw_vers -productVersion)
  build=$(sw_vers -buildVersion)
  dyld=/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld
  for arch in arm64e x86_64; do
    cargo run --locked -p cross-sysroot --example scan-macos-runtime -- \
      / "$dyld/dyld_shared_cache_$arch" "$version" "$build" > "$version-$arch.gz" || break
  done
  ```

  The Rust example indexes cached images and standalone top-level public
  frameworks. It also records framework directory symlinks, including nested
  bundles whose binaries exist only in the cache. Use the OS volume for `ROOT`
  even when `CACHE` lives on a separate cryptex. Rescan older indexes to include
  these links. The offline check follows aliases and re-exports. It reports
  `unknown` for missing images and `alternate` when it can check the symbols
  only at a different install name. A `present` entry at an alternate path
  does not validate the overlay path. This audit does not change the overlay
  or establish compatibility with other builds. Keep indexes and reports local.
  Run `cargo test -p cross-sysroot --example scan-macos-runtime` and
  `python3 -I scripts/test-objc2-runtime.py` to test runtime scanning and filtering.
- **Checking live symbol resolution:** build the Universal2 Rust collector
  from the repository root. Use a trusted, unfiltered overlay from above.
  Loading a framework can run its initializers. Only the host needs Python.

  ```sh
  cargo portable build --locked --release -p cross-sysroot \
    --example observe-objc2-runtime --target universal2-apple-darwin.11.0
  cp target/universal2-apple-darwin/release/examples/observe-objc2-runtime probe
  python3 -I scripts/observe-objc2-runtime.py plan overlay.tar.xz plan.gz
  ```

  On a Mac, run `codesign --force --sign - probe` before copying the executable
  and `plan.gz` to the test Mac. For Big Sur, use a compatible physical M1 Mac
  running 11.0.1 (20B29). On Apple silicon with Rosetta installed, run both
  slices below. On an Intel Mac run only the `x86_64` slice. Copy the profiles
  back to the host for comparison.

  ```sh
  for arch in arm64 x86_64; do
    arch -$arch ./probe plan.gz "$arch.observed.gz" || exit 1
  done
  ```

  ```sh
  python3 -I scripts/check-objc2-runtime.py overlay.tar.xz runtime.json.gz runtime.csv \
    --observations arm64.observed.gz
  ```

  Use the matching build and architecture's index (`arm64e` for `arm64` on
  Apple silicon). The probe uses `dlopen` with `RTLD_FIRST` and `dlsym` on
  each exact install name. A class needs both class and metaclass symbols.
  Schema 1 also probes AVFAudio inside AVFoundation, QuickLookUI inside Quartz
  and the unversioned ExternalAccessory path. These are candidate locations
  identified during historical scans, not assumptions about which OS uses them.
  The gzip JSON profile stores `+` (resolved), `-` (missing), or `?` (load failed),
  OS version, build, process architecture, Rosetta status (`translated`) and
  SHA-256 of the ordered path/entry
  pairs. Frameworks and entries sort by name, with the default path before the
  historical path. The hash binds observations to the inputs, not to a license.
  The CSV compares these observations against the same paths, without falling
  back to alternate locations. Resolution does not imply public API support.
  Keep profiles local.
- **Collecting with [Tart](https://github.com/openai/tart):** on an Apple
  silicon host with virtualization support, create each guest once. The script
  downloads the matching restore image from Apple and opens Setup Assistant.
  Use `12` for Monterey 12.0.1 (21A559), `13` for Ventura 13.0 (22A380) or
  `14` for Sonoma 14.0 (23A344). Big Sur cannot boot as an Apple silicon guest.

  ```sh
  python3 -I scripts/observe-objc2-runtime.py create 12
  ```

  Finish setup without upgrading macOS. Install Rosetta, enable Remote Login
  and authorize the host's SSH public key for the guest user. With the VM still
  running, connect once from another host terminal. Check the host key against
  the guest's fingerprint before accepting it. Substitute the guest account
  and the VM name `objc2-<build>` for each release.

  ```sh
  vm=objc2-21A559
  ssh -o HostKeyAlias="$vm" probeuser@"$(tart ip "$vm")" 'sw_vers; arch -x86_64 uname -m'
  ```

  Shut down each guest. To collect from prepared guests, pass their release
  numbers in order. Use the signed `probe` above. The host builds the plan
  from the overlay, boots one guest at a time, runs both slices over SSH and
  stops the VM. No guest agent or shared folder is required.

  ```sh
  python3 -I scripts/observe-objc2-runtime.py collect overlay.tar.xz profiles ./probe probeuser 12 13 14
  ```

  Each `profiles/<release>/` contains `arm64.observed.gz` and `x86_64.observed.gz`.
  The script validates both profiles against the pinned build, architecture,
  Rosetta status and candidate list before saving either. It refuses to overwrite
  an existing release directory. To resume, list only the remaining releases.
- **Filtering the overlay:** `--runtime` and `--forward-runtime` accept either
  observation profiles or scanner indexes. Use target files from one macOS build
  matching the target's major and minor version. A nonzero patch target requires
  that exact patch. Collect profiles against the **unfiltered** overlay. The
  generator checks the full candidate hash before applying framework minimums
  or removing symbols. For example, to target Sequoia and also check Tahoe:

  ```sh
  python3 -I scripts/build-objc2-stubs.py filtered.tar.xz \
    --deployment-target 15.8.4 \
    --runtime 15/arm64.observed.gz --runtime 15/x86_64.observed.gz \
    --forward-runtime 26/arm64.observed.gz --forward-runtime 26/x86_64.observed.gz
  ```

  To target Big Sur 11.0.1 and also check Sonoma with scanner indexes:

  ```sh
  python3 -I scripts/build-objc2-stubs.py filtered.tar.xz \
    --deployment-target 11.0 \
    --runtime 11-arm64e.gz --runtime 11-x86_64.gz --runtime 11-x86_64h.gz \
    --forward-runtime 14-arm64e.gz --forward-runtime 14-x86_64.gz
  ```

  Filtered builds start with objc2's framework minimums and all candidate
  exports. Each file removes only confirmed absences for its architecture, including
  classes missing a metaclass. Unknown entries and unscanned architectures keep
  their initial results. Only the target runtimes select the shared install name,
  and both architectures must agree to change it.

  Repeat `--forward-runtime` for each newer profile or index you want to check.
  Supply a target runtime for the corresponding architecture first. Profiles
  cover only the exact install names probed. Use scanner indexes to discover
  historical locations and follow aliases and re-exports. A path missing from
  the evidence counts as unknown. A confirmed removal on any checked release
  excludes the entry even if it reappears later. Runtime presence does not imply
  public API support or guarantee compatibility with unscanned releases.
  Recheck the output against each index with `check-objc2-runtime.py`.
- **Refreshing the distributed facts:** supply the unfiltered candidate overlay
  and all live profile pairs, including earlier releases you want to retain.
  The distribution generator rejects scanner indexes, filtered overlays,
  mismatched candidate hashes, duplicate architectures and incomplete builds.

  ```sh
  python3 -I scripts/build-objc2-facts.py overlay.tar.xz \
    profiles/15/*.observed.gz profiles/26/*.observed.gz
  ```

  `data/objc2-profiles.json` records exact releases, builds, candidate and
  profile hashes, and translation status when reported. `data/objc2-facts.json.xz`
  contains framework names, install paths and identifiers (`@` for classes,
  `_` for symbols) grouped by architecture. Only positive observations at the
  same path on the target and every later measured release qualify. Both
  architectures must load the path. A failed load never counts as evidence.
  Frameworks without observed exports are omitted.

  Rust selects the newest measured release at or below the deployment target
  and writes `.tbd` files on a cache miss. macOS 15.8.4 and 26.7.3 currently
  have paired observations. Earlier deployments use consumer evidence from
  11.0 onward and the curated baseline below 11.0, which excludes
  UniformTypeIdentifiers and later declarations.
  The probes do not cover `libobjc`, `libiconv` or `libSystem`. Keep candidate
  archives, raw profiles and scanner indexes out of the package. Review the
  input provenance and redistribution rights before publishing.
- **Refreshing older deployments from published applications:** from the
  repository root, use Python 3.11+ and 7-Zip (`7zz` or `7z` for DMGs):

  ```sh
  cargo build -p cross-sysroot --example collect-macos-imports
  python3 -I scripts/collect-macos-imports.py --download --deployment-target 14.2 \
    --bundle crates/cross-sysroot/data \
    target/consumers target/imports.json.xz
  ```

  `scripts/macos-consumers.txt` pins release URLs, SHA-256 digests and the
  selected DMG members. The first download needs about 2.7 GiB. Omit
  `--download` to use only local archives. The collector reads binaries without
  executing them. To inspect one file before filtering, run
  `target/debug/examples/collect-macos-imports < path/to/binary`.

  The report records each contributing member, architecture and Mach-O minimum.
  It keeps strong two-level symbol table imports at or below the requested
  minimum only when the exact install path and symbol also appear in the
  earliest forward-checked live facts for that architecture. Empty lists
  indicate framework loads without matching strong imports. A stripped table
  can omit imports. An application's deployment target does not prove that it
  ran on that release. Keep this report and the downloads out of the package.

  `--bundle` writes `macos-consumers.json.xz` and its provenance index using
  all clients targeting releases before the first live snapshot. The
  `--deployment-target` limit only affects the report. Regenerate after changing
  curated stubs, live facts, collector sources or the corpus. Each snapshot adds
  imports at their client minimum (11.0 at the earliest), requires both
  architectures to load each new framework and
  preserves per-architecture imports. The curated generator stores later
  declarations in `macos-additions.json`, separate from the baseline stubs.
  Their minimum versions take precedence over client imports. The collector
  never reads historical runtime indexes.
- **Refreshing vendored `abilists` and `libSystem.tbd`:** run
  `scripts/update-data.sh <zig version>`, which copies `abilists` (glibc,
  FreeBSD, NetBSD, OpenBSD) and `libSystem.tbd` / `SDKSettings.json` from a
  Zig release tarball and checks its sha256 against `UPSTREAM_SHA256` in
  `scripts/build-header-pack.py`. The `abilists` files themselves are
  generated by [ziglang/libc-abi-tools](https://codeberg.org/ziglang/libc-abi-tools)
  (moved from GitHub to Codeberg) from upstream glibc `.abilist` and BSD
  symbol lists; if a new glibc release ships before Zig updates, regenerate
  `abilists` directly with `libc-abi-tools`.
- **Rebuilding header packs:** `scripts/build-header-pack.py YYYYMMDD dist`
  uses the pinned `PACK_VERSION` date for the `data-YYYYMMDD` release and
  reads `ZIG_VERSION` separately from `src/data.rs`. For a new pack, use a
  fresh UTC date. Rebuilds must reuse the original date. The script verifies the
  upstream Zig tarballs and `libcxx.zig` files against `UPSTREAM_SHA256` and
  checks separate pins for the illumos sysroot and CDDL license. Because `liblzma` output can vary
  across OS versions, the pinned hashes in `src/data.rs` are generated and
  checked by CI on `ubuntu-24.04` via `scripts/check-header-pack.sh`.
- **Embedding headers:** GitHub releases enable `embedded-headers`. Set
  `CARGO_PORTABLE_HEADER_DIR` to the absolute directory containing the pinned
  `linux.tar.xz` and `darwin.tar.xz` files. `scripts/download-headers.py`
  downloads and verifies both into `.cache/headers` from a repository checkout.
- **Upstream Rust changes to watch:** `rust-lang/rust#163942` (moving mingw
  CRT objects into `rust-mingw`), `rust-lang/compiler-team#993` (switching
  `windows-gnu` to UCRT, which affects the `msvcrt` shims and
  `__MSVCRT_VERSION__=0x600`), `rust-lang/libc#5507` (64-bit `time_t` on
  32-bit Linux targets below glibc 2.34), and `rust-lang/rust#149175`
  (`self-contained` directory layout changes).

## License

MIT. The vendored data files keep their own licenses; see `data/LICENSES`.
The compiler-rt ports in `src/rt` keep LLVM's (Apache-2.0 WITH
LLVM-exception).
