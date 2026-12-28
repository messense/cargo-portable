# cross-sysroot

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cross-sysroot.svg)](https://crates.io/crates/cross-sysroot)
[![docs.rs](https://docs.rs/cross-sysroot/badge.svg)](https://docs.rs/cross-sysroot/)

Generate cross-compilation sysroots for Rust targets using only `rustc` and
`rust-lld` from the rustup toolchain, plus Clang for C, C++ and some startup code.
It is the library behind
[cargo-portable](https://github.com/messense/cargo-portable).

For each target it prepares, and caches:

- Linux glibc targets at any version from 2.17: stub `libc.so.6`, `libm.so.6` and
  the other glibc libraries, exporting each symbol only at the versions that
  release had, plus `Scrt1.o`, `crtbeginS.o`, `libc_nonshared.a` and a
  `libgcc_s.so.1` stub;
- GNU/Hurd (`x86_64`, `i686`): glibc 2.41 stubs, including Mach and Hurd RPC libraries;
- OpenHarmony: musl link stubs, startup objects and static LLVM libunwind built with Clang;
- DragonFly BSD 6.4.2 (`x86_64`): versioned stubs, startup code and an unwinder built with Clang;
- FreeBSD, NetBSD and OpenBSD: stub libraries from release snapshots,
  plus `Scrt1.o` and `crtbeginS.o` (and `crtendS.o` on NetBSD);
- illumos and Solaris (`x86_64`, plus `sparcv9` on Solaris with mold and `aarch64` on illumos with nightly and `rust-src`):
  stubs from illumos library exports or ARM64 source mapfiles, plus `crt1.o` and `crtbegin.o`;
- Haiku R1/beta6 (`x86_64` and modern `i686`): link stubs, entry point,
  API and ABI markers and unwind table registration from Rust alone;
- macOS targets: a minimal SDK with `libSystem.tbd` and link stubs for
  34 frameworks and the `/usr/lib` libraries (such as `libz`, `libsqlite3`,
  `libxml2`, `libcurl` and `libobjc`) from the osxcross Open SDK (no
  framework headers);
- Windows GNU (`x86_64`, `i686`) and gnullvm (`x86_64`, `aarch64`) targets:
  rust-mingw's import libraries checked against their published sha256,
  compat helpers for msvcrt, and on-demand import libraries generated from
  mingw-w64 `.def` files;
- for C and C++ (including WASIp1, WASIp2, and WASIp3): clang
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

## Inspect an installed Linux musl runtime

From the repository root, with the target and Cargo dependencies already installed:

```sh
cargo run --offline --locked -p cross-sysroot --example musl-inventory -- x86_64-unknown-linux-musl
```

`musl::inventory::collect` reads the selected Rust toolchain's `self-contained`
directory without installing targets or running target code. The example prints
experimental JSON with relative paths, file roles, SHA-256 digests and compiler
metadata. A missing or ambiguous version in `libc.a` yields `null`. The LLVM
version describes rustc, not the runtime archives. This inventory does not
cover source-built musl, identify patches or establish what an executable linked.

## Inspect a prepared Linux runtime

Use the same Rust toolchain, cache, `CLANG` setting and target pin as preparation:

```sh
cargo run --offline --locked -p cross-sysroot --example runtime-inventory -- x86_64-unknown-linux-gnu.2.28
```

`inventory::collect` covers GNU and Rust musl targets, including source-built
musl. The experimental JSON lists candidate files, ordered members of mixed
archives, SHA-256 digests and the evidence for each attribution. `notices`
maps digests to available texts. `gaps` lists missing cache entries and
unresolved provenance, including Rust-supplied runtime revisions and notices.
The collector rejects files that disagree with their local cache fingerprint.
It neither authenticates the cache nor determines which objects a binary
contains. This is not a redistribution notice bundle.

## Maintaining data and header packs

- **Refreshing illumos ARM64 header pack:** run
  `python3 -I scripts/illumos-arm64.py --pack YYYYMMDD dist-arm64` (optionally
  with `--archive gate.tar.gz` to reuse a local copy of the checksum-pinned
  source archive) to build just the `illumos-arm64` header part and
  `SHA256SUMS` in a separate directory. Link stub snapshots for Haiku and all
  three illumos architectures go through `scripts/update-cabi.py` below.
- **Refreshing macOS stubs:** run `scripts/update-macos-stubs.py` to copy the
  framework and `/usr/lib` stubs from the pinned osxcross Open SDK release,
  read symbol introduction versions from the matching source archive, and
  add curated imports. To move to a newer release, update `RELEASE`, `SDK`,
  `SHA256` and `SOURCE_SHA256` in the script, the release in `data/LICENSES`,
  and the SDK pins in `scripts/macos-availability/sources.lock`.
  The script checks that each stub is one
  of the Open SDK's own 0BSD files, that the 0BSD terms match `data/LICENSES`,
  and that `DARWIN_STUBS` and `DARWIN_LIB_ALIASES` in `src/darwin.rs` match the
  combined set of stubs.
- **Checking macOS stubs against real systems:** a declaration in a stub
  doesn't prove that a macOS release exports the symbol. Two local checks
  compare every stub entry, including those in `data/macos-additions.json`,
  with a specific build. Pass `--stubs DIR` to check another set of `.tbd`
  files. Run them only on Macs you own or control, or in virtual machines on
  such a Mac, as the macOS license allows for software development and
  testing. Keep the indexes, profiles and reports local: they describe
  Apple's binaries and must not be committed or packaged.

  To index the exports of an installed system, run the scanner on each main
  cache file with the version and build from `sw_vers`. macOS 27 keeps the
  `x86_64` cache in the Rosetta cryptex:

  ```sh
  version=$(sw_vers -productVersion) build=$(sw_vers -buildVersion)
  cryptexes=/System/Volumes/Preboot/Cryptexes
  find "$cryptexes/OS" "$cryptexes/Rosetta" -maxdepth 4 -name 'dyld_shared_cache_*' ! -name '*.*' 2>/dev/null |
    while read -r cache; do
      cargo run --locked --release -p cross-sysroot --example scan-macos-runtime -- \
        / "$cache" "$version" "$build" > "runtime-${cache##*_cache_}.json.gz" || exit 1
    done
  python3 -I scripts/macos-runtime.py check runtime-arm64e.json.gz runtime.csv
  ```

  The same scanner reads a read-only mounted system volume: pass its mount
  point as the first argument and its main cache file, with any subcaches
  beside it. Use the OS volume as the root even when the cache lives on a
  separate cryptex. The check follows aliases, re-exported libraries and
  forwarded symbols. It reports `unknown` when an image or a re-exported
  dependency is missing from the index. A class needs both its class and
  metaclass symbols.

  To ask the dynamic loader directly, build the Universal2 probe and a plan:

  ```sh
  cargo portable build --locked --release -p cross-sysroot \
    --example observe-macos-runtime --target universal2-apple-darwin.11.0
  cp target/universal2-apple-darwin/release/examples/observe-macos-runtime probe
  python3 -I scripts/macos-runtime.py plan plan.gz
  ```

  On a Mac, run `codesign --force --sign - probe`, then run each slice on the
  test Mac (only `x86_64` on Intel; Apple silicon needs Rosetta for it):

  ```sh
  for arch in arm64 x86_64; do
    arch -$arch ./probe plan.gz "$arch.observed.gz" || exit 1
  done
  ```

  The probe opens each install name with `dlopen` and `RTLD_FIRST` and calls
  `dlsym` without calling the result. Loading a framework can run its
  initializers. A profile records `+` (resolved), `-` (missing) or `?` (load
  failed) per entry, plus the OS version, build, architecture, Rosetta status
  and a hash of the plan. Pass it to `check --observations` with the index of
  the same build and architecture (`arm64e` for `arm64`); the check rejects a
  profile collected from different stubs. `dlsym` returns null for a few
  exports, such as `_pthread_jit_write_with_callback_np` and the zero-valued
  `__objc_empty_vtable`, so prefer the index when the two disagree. Neither
  establishes public API support or availability on other builds.

  On an Apple silicon Mac with [Tart](https://github.com/cirruslabs/tart),
  `scripts/macos-runtime.py create 12` installs the pinned Monterey 12.0.1
  (21A559) restore image from Apple and opens Setup Assistant; `13` and `14`
  select Ventura 13.0 and Sonoma 14.0. Finish setup without upgrading, install
  Rosetta, enable Remote Login, authorize the host's SSH key and accept the
  guest's host key once under the alias `macos-<build>`. Then stop the guest.
  `collect` boots prepared guests one at a time, runs both slices over SSH,
  validates the profiles and writes `OUTPUT/<release>/<arch>.observed.gz`:

  ```sh
  python3 -I scripts/macos-runtime.py collect profiles ./probe probeuser 12 13 14
  ```

  Run `cargo test -p cross-sysroot --examples` and
  `python3 -I scripts/tests/test_macos_runtime.py` after changing these tools.
- **Refreshing ABI snapshots:** run
  `python3 -I scripts/update-cabi.py <gnu|illumos|haiku>` (where `haiku` also
  refreshes `data/haiku.LICENSE`) or `uv run scripts/update-cabi.py <os>` for
  `freebsd`, `netbsd` or `openbsd`. See `ARCHITECTURE.md` for source pins,
  release coverage and the CABI v2 format.
- **Refreshing Darwin metadata:** `scripts/update-data.py <zig version>`
  copies `libSystem.tbd` and `SDKSettings.json` from a Zig release tarball
  after checking its SHA256 against `UPSTREAM_SHA256` in `scripts/build-header-pack.py`.
- **Rebuilding header packs:** `scripts/build-header-pack.py YYYYMMDD dist`
  uses the pinned `PACK_VERSION` date for the `data-YYYYMMDD` release and
  reads `ZIG_VERSION` separately from `src/data.rs`. For a new pack, use a
  fresh UTC date. Rebuilds must reuse the original date. The script verifies the
  upstream Zig tarballs and `libcxx.zig` files against `UPSTREAM_SHA256` and
  checks separate pins for the illumos sysroot, SPARC source headers and CDDL license. Because `liblzma` output can vary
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
