# Changelog

## Unreleased

- Check generated glibc stubs against 200 libraries from pinned Debian, Ubuntu and CentOS packages in CI. `scripts/check-glibc-abi.py --pinned` reports new, changed and missing differences.
- Fix `EXPORTAS` name imports in the Windows GNU `dlltool` fallback and report unterminated quotes consistently in `.def` files.
- Match glibc's weak function bindings on 32-bit PowerPC, 32-bit SPARC and both MIPS64 N64 byte orders, including version-specific long-double aliases.
- Restore the `__sqrtl_finite` default on 32-bit SPARC, retire legacy compiler helpers and `_mcount` on 32-bit PowerPC, and correct glibc function bindings on 32-bit PowerPC and MIPS64 N64.
- Match glibc's weak `pthread_setcancelstate` in libc through 2.22 and the x86-64 `pthread_atfork` compatibility symbol in 2.43 and 2.44. The verbose ABI checker now explains known CentOS 7 and ARMv7 binding differences without filtering them.
- Correct port-specific glibc weak bindings for Linux syscalls, thread wrappers and long-double math functions, including PowerPC64LE and s390x.
- Match glibc's weak function aliases across library moves, including `dlvsym` before the 2.34 merge, and distinguish long-double compatibility wrappers from strong definitions.
- Restore weak function and data bindings in Linux glibc stubs so linkers can select stronger providers and executables see initialized values for `environ`, program names and time zone variables.
- Stop new unversioned links against retired Linux glibc symbols such as `cfree` from 2.26 and `__malloc_hook` from 2.34. Explicit version references still work.
- Warn when standalone `audit` cannot verify an explicit NetBSD or OpenBSD release pin from unversioned C library symbols.
- Link `pthread_atfork` on i686 GNU/Hurd through the wrapper that associates handlers with their shared library.
- Restore the original s390x symbol versions for new links to `setjmp`, `longjmp`, `getcontext` and related functions on glibc 2.20 and later.
- Breaking change for `cross-sysroot` library users: remove `glibc::Abilists`, `bsd::Abilists`, `glibc::ABILISTS` and `bsd::abilists`. Use `glibc::check_version` or `bsd::check_target` to validate a target.
- Generate glibc, Hurd, FreeBSD, NetBSD and OpenBSD stubs from upstream release snapshots, including glibc 2.44 on big-endian PowerPC and PowerPC64.
- Prefer caller `-L` directories over system libraries on glibc and BSD and over empty fallback archives on OpenHarmony.
- Share source-built Rust std safely between unwinding and `panic = "abort"` builds, including when `CARGO_PROFILE_RELEASE_PANIC` is set.
- Stop linking hard-float PowerPC binaries against soft-float-only glibc exports, and prefer project libraries over empty musl archives.
- Supply missing C arithmetic, atomic and instruction-cache helpers on BSDs, Haiku, Hurd, illumos, Solaris and OpenHarmony.
- Reuse compiler-rt on read-only caches even when only a wrapper has compiled code with embedded Clang.
- Keep exported portable Android compilers using their original cache when the caller changes `CARGO_PORTABLE_CACHE_DIR`. Support `cc -r` partial links and C `__int128` division on RISC-V Android.
- Report the Android C++ limitation in `doctor` for both backends even when the NDK or Clang is missing.
- Check required DragonFly and portable Android packs before compiling Rust's standard library from source.
- Clarify incomplete macOS deployment comparisons in `audit --diff` and report C++ limitations, missing MSVC manifest tools and ARM64-only UCRT imports in `doctor`.
- Include the Haiku license in release archives alongside the other notices printed by `--licenses`.
- Build and audit experimental `riscv64-linux-android` Rust and C binaries at API 35–37 with nightly Rust and the automatically downloaded portable Android pack.
- Cross-compile and audit Rust and C executables for `aarch64-unknown-illumos` on OmniOS Braich with nightly and `rust-src`.
- Build Rust and C executables and shared libraries for OpenHarmony without an SDK on AArch64, ARMv7, x86-64 and experimental LoongArch64.
- Cross-compile and audit Rust and C binaries for `x86_64-unknown-dragonfly` using DragonFly BSD 6.4.2 sources, nightly `rust-src` and Clang.
- Cross-compile and audit Rust and C for `x86_64-unknown-hurd-gnu` and `i686-unknown-hurd-gnu`, including Mach and Hurd RPCs.
- Cross-compile and audit Rust and C binaries for Haiku R1/beta6 on `x86_64-unknown-haiku` and modern `i686-unknown-haiku` without a Haiku SDK.
- Cross-compile and audit Rust and C binaries for `sparcv9-sun-solaris` with mold and SPARC-specific illumos headers.

## 0.10.3

- Warm linker aliases during `prepare` so builds can use a read-only cache.
  Support quoted and non-ASCII cache paths without linker scripts, including with wild.
- Resolve `-lgcc` on glibc and musl, and link the unwinder when `cc` explicitly
  links `-lc++` or `-lstdc++` on musl and OpenBSD.
- Fix long double runtime links on x86-64 OpenBSD, x86 FreeBSD and 32-bit SPARC Linux.
- Preserve macOS install names such as `@rpath/libfoo.dylib` and bare runpaths
  such as `@loader_path` and `@executable_path` in driver arguments.
- Time out stalled source and header downloads so the next mirror can respond.
- Avoid switching musl links to dynamic or reporting C++ runtime conflicts
  when a symbol passed to a linker option, such as `--trace-symbol` or
  `--init`, looks like a library request.
- Pass libraries to the linker as written instead of removing or renaming them.
  Every spelling the linker accepts now works for libraries that a target has
  under another name or inside libc, such as `-l m`, `-Wl,--library=m` and
  `-Wl,-l,stdc++`. Option values that look like libraries, as in
  `-Wl,--wrap,-lm`, are no longer lost.
- Preserve non-UTF-8 `PATH` entries when adding cross tools to Cargo's search path.
- Keep joined include options and `--target <triple>` out of linker inputs.
- Preserve a source-built sysroot when rustdoc uses a custom linker, and avoid
  passing nested Cargo builds a target sysroot flag that splits at spaces.
- Accept a concurrent MSVC SDK selection when the requested version is already active.
- Add built-in macOS link stubs for CoreBluetooth, CoreLocation, CoreMIDI,
  LocalAuthentication, ServiceManagement, UserNotifications (10.14+) and
  ScreenCaptureKit (12.3+) from the osxcross Open SDK.
- Remove static functions and constants from macOS framework stubs so links
  fail when they reference symbols the system does not export.
- Preserve `build.rustdocflags` when a multi-target build passes a source-built
  sysroot to rustdoc through a Cargo configuration array.
- Fix C links on x86-64 illumos and Solaris for `long double _Complex`
  multiplication and division and `__builtin_powil`.
- Fix `cc` and `c++` treating the directory in `-B dir` as a linker input.
- Reject paths that cannot round-trip through the wrapper config. Use unique
  temporary objects and response files, and switch cached MSVC SDKs atomically.

## 0.10.2

- Optimize source-built Rust standard libraries for all application profiles.
  This also fixes C-only soft-float links that failed with undefined `fmal`
  and `rintl` on ARMv4T.
- Supply missing MemorySanitizer headers for libc++ and user code when
  targeting `x86_64-unknown-linux-gnumsan` with embedded or system Clang.
- Reject FreeBSD releases before 14 in `doctor` and sysroot generation.
  Report missing MinGW import libraries and startup objects offline in `doctor`.
- Fix ELF partial links with `cc -r` and C complex division on Apple Silicon.
- Show runtime versions and Android imports in `audit --diff` text output
  without printing raw JSON.

## 0.10.1

- Support Linux glibc on ARMv4T, big-endian ARM (BE8), big-endian PowerPC64
  ELFv2, seven OpenEmbedded targets and three Vega targets with nightly Rust
  and `rust-src`. Vega also needs Clang to build static LLVM libunwind.
- Support `sparc64-unknown-netbsd` and `sparc64-unknown-openbsd` with `mold`
  and `sparc-unknown-linux-gnu` (32-bit SPARC V8+) with GNU `ld`
  (`elf32_sparc`) on `PATH`, using nightly Rust and `rust-src`, including
  C/C++ and ELF audits. On 32-bit SPARC Linux, `--runner qemu` uses
  `qemu-sparc32plus` and `--ld-path` selects the final linker by name or path.

## 0.10.0

- Build and audit Rust `staticlib` archives for the x86-64 iOS simulator
  (`x86_64-apple-ios`, default iOS 10.0), Mac Catalyst (ARM64 and x86-64), and
  tvOS, watchOS, and visionOS (ARM64 devices and simulators), and support
  standalone `cargo portable audit` for ARM64 iOS device and simulator static
  archives.
- Build and audit `arm64ec-pc-windows-msvc` binaries with Microsoft's hybrid
  ARM64 libraries, and support `i686-pc-windows-gnullvm` with LLVM-MinGW's
  32-bit UCRT libraries.
- Support Rust's `x86_64-unknown-linux-gnuasan`, `x86_64-unknown-linux-gnumsan`,
  and `x86_64-unknown-linux-gnutsan` targets with versioned glibc sysroots,
  instrumenting native C and C++ dependencies for `gnumsan`. Only these three
  sanitizer targets default to glibc 2.34 (older pins trigger a warning because
  Rust's sanitizer runtimes can abort at startup); `x86_64-unknown-linux-gnu`
  still defaults to glibc 2.17.
- Support `powerpc64-unknown-linux-gnu` (ELFv1) and `sparc64-unknown-linux-gnu`
  with `mold` on `PATH` (2.41.0 or newer recommended for SPARC64 C/C++ objects),
  including `--runner qemu` and ELF audits.
- Build for `i686-unknown-openbsd`, Thumbv7 NEON and 32-bit PowerPC (including
  SPE) on musl, ARMv6 and ARMv7 on FreeBSD and NetBSD, PowerPC on all three
  BSDs, PowerPC64 on OpenBSD, and big-endian AArch64 and little-endian MIPS on
  NetBSD with nightly Rust and `rust-src`.
- Recognize `wasm32-wasip3` in `targets` and `doctor` and link commands as
  WebAssembly components (native dependencies need a compiler with WASIp3
  cooperative threading support, such as Clang 23). Support explicit
  `--target wasm32-unknown-unknown` and `--target wasm32v1-none` for
  freestanding Rust builds without WASI or native wrappers, and build Rust
  enclave ELF files for `x86_64-fortanix-unknown-sgx` with rustup alone.
- Audit Android ELF executables and shared libraries in `cargo portable audit`
  and `cargo portable build --audit`, checking architecture, interpreter paths,
  strong system imports against `minSdk` (`libc`, `libm`, `libdl`, `liblog`),
  and Bionic loader requirements (PIE, text relocations, hash and relocation
  formats, and 16 KiB page alignment warnings).
- Compare ELF, Mach-O, and PE runtime requirements between releases with
  `cargo portable audit --diff <previous-binary> <current-binary>` and `--json`,
  tracking image kinds, deployment minimums, runtime symbol versions, Android
  API and loader requirements, ELF loader changes, and Mach-O symbol coverage
  separately from import changes.
- Reject incompatible libc dependencies in ELF shared libraries and detect
  MinGW UCRT/MSVCRT runtime mismatches in PE audits. Reject duplicate `--target`
  and `--sysroot` options and accept `--` before paths in `cargo portable audit`.
- Build source-built musl targets directly with Clang without host `make` or
  binutils, link C++ against `libgcc_s`, accept a checksum-verified local
  `musl-1.2.5.tar.gz` via `CARGO_PORTABLE_MUSL_SOURCE`, and include source,
  `musl-runtime`, and `rust-std` entries in `cargo portable cache`.
- Support Rust-only targets in `doctor` and `prepare`, and explain their
  native-toolchain restrictions in `env`, `sysroot`, `cc`, and `c++`. For Apple
  `staticlib` builds, reject unsupported binary, `cdylib`, and `dylib` outputs
  before compiling and scope artifact checks to Cargo's target output
  directories so host dependencies and unrelated ancestor directory names are
  ignored.
- Preserve targetless Cargo JSON output, multi-target coverage instrumentation
  and source-built sysroot paths containing spaces, and shell-encoded Rust flags
  in `env` (including Windows PowerShell 5.1). Align `doctor` with Cargo offline
  settings, reject conflicting deployment pins across all targets, accept
  repeated `--offline` flags, and report unsupported targets such as
  `thumbv8m.main-none-eabi` without mistaking dots in architecture names for
  version suffixes.
- Keep `-fuse-ld=` and `--ld-path=` out of the compile step so one-step C and
  C++ links work with `-Werror`, keep `-isysroot` out of linker arguments,
  handle mixed-case wrapper and linker names and long Android and WASI links on
  Windows, and make concurrent wrapper setup safe across threads and processes.

## 0.9.1

- Fix `stat`, `fstat`, and `wstat` links on 32-bit and 64-bit Windows GNU,
  including builds with `_FILE_OFFSET_BITS=64`.
- Link macOS `__builtin_available` and Objective-C `@available` checks in
  standalone C and Objective-C programs on both Intel and Apple Silicon.
- Keep wrapper header and preprocessor flags out of raw assembly builds so
  `.s` files compile with `-Werror` without hiding unused user arguments.
- Add `cargo portable env --json` for scripts that need environment variables
  and ordered `PATH` additions without evaluating shell commands.

## 0.9.0

- Expand the built-in macOS SDK using stubs from the 0BSD-licensed osxcross Open
  SDK (macOS 26.5), growing from 13 to 27 frameworks (adding
  ApplicationServices, AVFoundation, Carbon, Cocoa, CoreMedia, CoreVideo,
  DiskArbitration, ImageIO, Metal, MetalKit, OpenGL, QuartzCore, Vision, and
  WebKit, with umbrella framework re-exports and missing AVFoundation camera
  constants) and adding 20 `/usr/lib` system library stubs including `libz`,
  `libsqlite3`, `libcurl`, `libncurses` (and aliases such as `-lcurses`),
  `libxml2`, and `libresolv.9`, while keeping Zig's `libSystem`, bundled C++,
  and compatibility additions.
- Check linked Mach-O binaries against 127 macOS system library deployment-floor
  rules (across 14 libraries, including `libSystem`) when linking with the
  built-in SDK, even without `--audit` (bypassed when `SDKROOT` is set). Reject
  strong imports above the deployment target with target hints (preserving both
  architectures on `universal2`) and preserve weak references. Configure-style
  build script probes that strongly link against a newer macOS system symbol now
  fail below its deployment floor, so probe results can depend on the deployment
  target.
- Warn in `cargo portable audit` and `build --audit` (without changing the exit
  status) about incompatible strong macOS system library imports, including on
  binaries linked with a full SDK, and report per-slice `import_audit` findings
  (including weak references) in `--json` output.
- Build and cache the replacement secure-PLT profile runtime for
  `powerpc-unknown-linux-gnu` before Cargo invokes the linker in
  `cargo portable build` and `cargo portable env` when profile flags are set,
  avoiding `linker_messages` warnings that broke cold-cache builds under
  `CARGO_BUILD_WARNINGS=deny` or `-Dlinker-messages`.

## 0.8.2

- Pass the cached profile runtime directory to `rustc` with `-L all=` instead of
  `-L crate=` in builds and `cargo portable env`. Crates that depend on another
  instrumented crate now resolve `profiler_builtins` transitively instead of
  failing with `E0463`.
- Fix startup crashes in position-independent `powerpc-unknown-linux-gnu`
  binaries built with `-C profile-generate` or `-C instrument-coverage`. When
  the linker wrapper sees rustup's BSS-PLT `profiler_builtins` archive in a
  position-independent link, it builds the Clang-compiled secure-PLT runtime on
  demand and remaps the input with `--remap-inputs`. Checks, non-PIE links, and
  user linker flags stay unchanged.

## 0.8.1

- Add 10 tier-3 BSD targets on nightly with `rust-src` via source-built `std`:
  OpenBSD (`x86_64`, `aarch64`, `riscv64gc`, defaulting to OpenBSD 8.0 with
  emulated TLS, `libc++abi.so` unwind stubs, and `-z nobtcfi`), FreeBSD
  (`riscv64gc`, `powerpc64`, `powerpc64le`), and NetBSD (`aarch64`, `i586`,
  `i686`, and `riscv64gc`, defaulting to NetBSD 11.0 on `riscv64gc`).
- Support linking dynamic PIE executables with the portable Android backend
  using the updated `android-20261219` sysroot pack (`crtbegin_dynamic.o`,
  `crtend_android.o`, and Bionic's dynamic linker), enabling CLI binaries and
  configure link probes without the NDK.
- Support `arm-linux-androideabi` and `thumbv7neon-linux-androideabi` across
  both the NDK and portable Android backends, mapping both to the armeabi-v7a
  toolchain and libraries (with `-mfpu=neon` for `thumbv7neon`).
- Build and cache LLVM's profile runtime (`libprofiler-rt.a` and
  `profiler_builtins`) automatically when `-C profile-generate` or
  `-C instrument-coverage` is used on ELF targets whose rustup `std` omits it
  (glibc, musl, FreeBSD, NetBSD, illumos, and Solaris), passing `-Lcrate=` in
  both builds and `cargo portable env`.
- Respect the macOS deployment target in built-in framework stubs for
  `kIOMainPortDefault`, `SecTrustCopyCertificateChain`, and Core Audio process
  taps, supply missing `libobjc` exports, and keep `rfd` linking on the default
  Intel macOS target without requiring `UniformTypeIdentifiers` at launch
  (direct imports now suggest targeting macOS 11.0 or later).
- Run legacy `.ctors` and `.dtors` tables in `rust-lld` glibc links through
  dedicated `crtbeginS.o`/`crtendS.o` objects, fixing profile generation and
  sanitizer constructors on targets such as `s390x-unknown-linux-gnu` while
  keeping `mold` and `wild` links unchanged.
- Fix source-built `std` with `lto = "fat"` (`-Cembed-bitcode=yes`), C-only
  links pulling individual `compiler_builtins` helpers (`codegen-units`), and
  duplicate `--sysroot` flags when running `cargo portable build` inside
  `cargo portable env`.
- Fix `cargo portable build --audit` panicking on `x86_64-unknown-illumos` and
  `x86_64-pc-solaris`, and drop unsupported `--noexecstack` assembler flags on
  illumos and Solaris.
- Fix ARMv5 read-only atomic loads to prefer sync helpers, drop missing
  `-latomic` requests on portable Android, and keep Make wrapper paths usable
  when both the project and cache directories contain spaces.

## 0.8.0

- Support `x86_64-unknown-illumos` and `x86_64-pc-solaris` for Rust and C
  builds against the illumos sysroot headers and unversioned link stubs,
  including `audit` and `build --audit` checks for architecture and
  `/usr/lib/amd64/ld.so.1`. C++ is not supported on these targets.
- Support `powerpc-unknown-linux-gnu[.<glibc>]` (glibc 2.17 to 2.43) with
  secure-PLT C compilation, ELF auditing, and `qemu-ppc` runner support.
- Add 23 Linux targets, including `x86_64-unknown-linux-gnux32`,
  `i586-unknown-linux-musl`, soft-float ARM musl
  (`{arm,armv5te,armv7}-unknown-linux-musleabi`), and tier-3 glibc and musl
  targets (`aarch64_be`, MIPS, MIPS Release 6, `mips64-openwrt-linux-musl`,
  `riscv32gc`, and `s390x` musl). On nightly with `rust-src`, build and cache
  missing tier-3 standard libraries through `-Zbuild-std`, keeping them visible
  to `cargo doc` and multi-target builds and resolving unwinder references in
  source-built musl links.
- Add an experimental NDK-free Android backend on Linux
  (`CARGO_PORTABLE_ANDROID_BACKEND=portable`) using a pinned, SHA-256-verified
  AOSP sysroot for all four Android ABIs across API levels 21 through 37, with
  `CARGO_PORTABLE_ANDROID_SYSROOT` and `CARGO_PORTABLE_DATA` offline support.
  The `ndk` backend remains the default.
- Automatically run `rustup target add` when the selected rustup toolchain
  publishes a missing standard library. Offline and frozen builds refuse
  missing downloads, and `cargo portable doctor` reports what would be
  installed without modifying the toolchain.
- Add `cargo portable nm` to inspect ELF, Mach-O, and COFF objects and static
  archives without host binutils, and expose target-prefixed `nm` wrappers
  (`NM_<target>`, `CMAKE_NM`) for Autoconf and CMake. Also expose versioned
  LLVM `strip` beside cross-compilers, `llvm-mt` for MSVC manifests, and
  `install_name_tool` for Darwin targets on Windows.
- Add `cargo portable --licenses` to print bundled notices for vendored ABI
  data and LLVM `compiler-rt` ports, plus release-time Rust dependency
  licenses and source links in official binaries (`embedded-notices`). Switch
  header pack releases to `YYYYMMDD` tags and include upstream Darwin and Linux
  license texts.
- Extend `cargo portable audit --target` and `build --audit` to musl, FreeBSD,
  NetBSD, OpenBSD, illumos, and Solaris targets (checking architecture, loader
  paths, and `FBSD_1.x` symbol versions on FreeBSD), and audit target artifacts
  only.
- Check each consumer's mandatory ELF symbol version needs against resolved
  providers during `audit --recursive --sysroot`. Distinguish optional weak
  `GLIBC_*` imports from mandatory deployment requirements, verify `PT_DYNAMIC`
  bounds before relaxing glibc checks, and reject truncated or inconsistent
  ELF version-need tables.
- Vendor a freestanding LLVM `compiler-rt` subset built per target under the
  sysroot cache lock on native compilation and linked lazily last, and add
  `cargo portable prepare --compiler-rt` to prebuild builtins for links with
  prebuilt native inputs.
- Fix native runtime and ABI gaps across targets: ARMv6 baseline and Thumb
  helpers on 32-bit ARM glibc, `__sync_*` and 64-bit atomic helpers on 32-bit
  ARM and ARMv5, wide atomics across ELF and MinGW (honoring supplied
  `libatomic`), `__clear_cache` on AArch64 FreeBSD and MIPS glibc,
  extended-precision complex and PowerPC/x87 math helpers, freestanding
  `size_t` for Apple Clang targeting musl, MinGW Vista locale guards and lazy
  `VirtualAlloc2FromApp` API-set imports, `FBSDprivate_1.0` versions on
  FreeBSD `writev` and `fsync` stubs, `_IO_stdin_used` gating on legacy glibc
  stdio targets, and `compiler_builtins` unwind resolution on default C links.
- Warn about ambient host compiler, library, `pkg-config`, and CMake search
  paths in `cargo portable doctor`, and fingerprint `--native-prefix` contents
  in the shared wrapper key so header and library changes trigger rebuilds.
- Fix Cargo configuration and driver edge cases: apply `net.offline` before
  preparing targets and wrappers, respect external and `--config` target
  directories, keep `--isolated` and `cargo install` outputs keyed by
  deployment pin, resolve Cargo includes and flags from the invocation
  directory, link doctests with the target wrapper, reject conflicting
  deployment pins consistently, pair `universal2-apple-darwin` slices by Cargo
  target, keep Make compiler paths space-free, track per-input `-x` languages
  and driver-derived depfile names in `cc` and `c++`, surface missing offline
  headers hidden by `configure`, and point missing `mach/mach_vm.h` errors to
  a full macOS SDK.
- Document `cargo-auditable` cross-compilation, CI ELF runtime comparisons, and
  `cargo portable --licenses`, and streamline `README.md`.

## 0.7.3

- Expand prebuilt GitHub releases from 7 to 24 hosts, adding 32-bit Windows
  (`i686-pc-windows-msvc`), 8 GNU/Linux hosts (`i686`, `arm` soft and hard
  float, `armv7`, `loongarch64`, `powerpc64le`, `riscv64gc`, `s390x`), and 8
  static musl Linux hosts (`aarch64`, `i686`, `arm` and `armv7` hard float,
  `loongarch64`, `powerpc64`, `powerpc64le`, `riscv64gc`). GNU/Linux release
  binaries target glibc 2.17 or later, except `riscv64gc` (2.29) and
  `loongarch64` (2.36). Bundled Clang stays on the six `x86_64` and `aarch64`
  GNU/Linux, macOS, and Windows releases. The added hosts use external Clang or
  Zig for C and C++.
- Reduce startup overhead in C and C++ wrappers and standalone
  `cargo portable cc` and `cargo portable c++` commands. Standalone commands
  expand response files before deciding whether to prepare a linker sysroot, so
  compile-only invocations (`-c`, `-S`, `-E`) skip linker setup and no longer
  require an installed Rust target. Object-only links resolve Clang only when a
  dependency needs it. On Unix, single-step compiler invocations replace the
  process with Clang directly unless they need to inspect macOS SDK diagnostics.
  Warm invocations reuse cached system Clang versions, automatic G++ paths for
  `-stdlib=libstdc++`, and local `CARGO_PORTABLE_DATA` extraction hints by file
  identity, repair invalid metadata under the cache lock, and still work with
  read-only caches.
- Fingerprint linker wrappers per target in multi-target builds by passing
  `-Clinker=<wrapper>` through `CARGO_TARGET_<TRIPLE>_RUSTFLAGS` when no global
  `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `--config`, or explicit per-target
  linker override is set. Preserve `build.rustflags` and existing per-target
  environment flags on each target.

## 0.7.2

- Embed the Linux and macOS C header packs in GitHub release binaries on every
  host behind the `embedded-headers` feature. Source builds leave
  `embedded-headers` off by default and download header packs on demand. The
  Linux pack covers glibc, musl, and Linux UAPI headers. Each embedded pack
  verifies its pinned SHA-256 digest and unpacks into the cache on first use, so
  Linux and macOS C builds can run offline from an empty cache.
  `CARGO_PORTABLE_DATA` and `CARGO_PORTABLE_DATA_URL` take precedence over the
  embedded packs.

## 0.7.1

- Defer unpacking the embedded Clang archive until a native wrapper runs, so
  pure Rust builds skip Clang extraction during setup. Store the embedded
  archive in one static buffer instead of duplicating it in release binaries.
- Require GitHub CLI (`gh attestation verify`) build attestation verification
  in `cargo portable self update` before extracting or running a release
  archive. The verified attestation entry must match both the platform archive
  name and the SHA-256 digest of the downloaded bytes. `--dry-run` still checks
  release availability without `gh`.
- Validate ELF `PT_INTERP` paths in `cargo portable audit --target` and build
  `--audit` against the target's standard dynamic linker path. With
  `--recursive --sysroot`, follow symlinks at the exact interpreter path inside
  the sysroot and check the loader's ELF architecture, bitness, and byte order.
- Answer `xcrun [--sdk macosx] --show-sdk-path` and `--show-sdk-version` in the
  Linux macOS `xcrun` fallback using `SDKROOT`. Always export
  `MACOSX_DEPLOYMENT_TARGET` with the target's baseline deployment version,
  using the ARM64 minimum for `universal2`, so `cc-rs` matches the target
  deployment floor.
- Verify the Visual Studio package manifest's SHA-256 digest from the channel
  manifest before parsing it in `cargo portable fetch-msvc-sdk`.
- Add `CARGO_PORTABLE_I686_RUST_STD` to supply a local
  `rust-std-1.99.0-i686-pc-windows-gnu.tar.xz` archive for offline
  `i686-pc-windows-gnu` builds, checked against the pinned SHA-256 digest.
- Lower the workspace MSRV from Rust 1.98 to Rust 1.89.0.
- Publish the user guide with Zensical at
  [cargo-portable.netlify.app](https://cargo-portable.netlify.app/), add an
  Android JNI and iOS static library guide (`docs/guides/mobile.md`), and check
  documentation builds with `--strict` in CI.

## 0.7.0

- Embed Clang and its built-in headers in GitHub releases (except Linux musl
  hosts) behind the `embedded-clang` feature (off by default for source
  builds). GNU/Linux and macOS hosts reuse the active `rustc` toolchain's
  shared LLVM 23.1 library with matching macOS deployment targets, and Windows
  MSVC hosts bundle standalone Clang 22.
- Add `cargo portable clang` to run the bundled Clang driver directly without
  fallback or sysroot wrapping. Warn when builds fall back to system Clang or
  Zig, validate bundled compilers and explain fallback in `cargo portable
  doctor`, fail fast on invalid `CLANG` overrides, pin the selected compiler
  in generated wrappers, repair incomplete compiler caches under a lock, and
  compile independent sources in parallel during multi-file `cargo portable
  cc` and `c++` builds.
- Add `cargo portable self update [--dry-run] [--version <version>]` (enabled
  in GitHub releases via the `self-update` feature) to update shell and
  PowerShell installations after checking the install receipt, archive SHA-256
  checksum, and `--version`, preserving rollback on Windows.
- Add `riscv64a23-unknown-linux-gnu[.<glibc>]` with a glibc 2.39 floor,
  `-march=rva23u64` for Clang, and support in ELF auditing, QEMU runs, CMake,
  and LTO.
- Add dynamic-default Linux musl targets for `riscv64gc`, `loongarch64`, and
  big-endian ELFv2 `powerpc64`, linking executables and `cdylib`s dynamically
  by default and supporting static executables with
  `-C target-feature=+crt-static`.
- Add `aarch64-apple-ios[.<version>]` and `aarch64-apple-ios-sim[.<version>]`
  for SDK-free Rust `staticlib` builds via `cargo portable build --lib`,
  isolating intermediate build directories by deployment version and verifying
  Mach-O architecture, platform, and deployment commands in produced archives.
- Add `{aarch64,x86_64,i686}-linux-android.<minSdk>` and
  `armv7-linux-androideabi.<minSdk>` for Rust and C JNI `cdylib` builds using
  a local Android NDK r28 or newer (`ANDROID_NDK_HOME`) with an explicit API
  level (`minSdk` 21 or higher).
- Support static GNU `libstdc++` on GNU/Linux targets through
  `CARGO_PORTABLE_GXX=<g++>` (for Cargo, CMake, and `cargo portable env`
  wrappers) or `-stdlib=libstdc++` (for standalone `cargo portable c++`),
  while keeping `libc++` as the default. Gate glibc header availability
  (`threads.h` at 2.28 and `sys/single_threaded.h` at 2.32) on the pinned
  glibc version.
- Add a built-in Mach-O static librarian fallback for `xcrun libtool -static`
  and a target-local `libtool` wrapper on Linux hosts when `llvm-libtool-darwin`
  is unavailable, supporting universal archives, `-arch_only`, `-filelist`,
  `@response` files, `-L`/`-l` searches, `-D`, `-no_warning_for_no_symbols`,
  and `-warnings_as_errors`. Avoid passing conflicting Darwin deployment flags.
- Bootstrap GNU/Linux release binaries and bundled Clang against glibc 2.17
  with static `libstdc++`, verify pinned Clang build attestations during
  packaging, and publish GitHub build attestations for release archives and
  MSIs.

## 0.6.0

- Add `cargo portable targets [--json]` to list supported Rust-to-clang
  mappings, deployment baselines, and installed Rust targets, and
  `cargo portable doctor --target <spec> [--project] [--native-prefix <dir>]
  [--json]` to check toolchain, SDK, cache, and advisory project native
  dependencies without preparing a sysroot or downloading assets.
- Add `cargo portable prepare --target <spec>... [--cxx] [--offline]` to warm
  sysroots, `rust-mingw`, C headers, and optional `libc++`/`libc++abi` caches,
  and `cargo portable cache <dir|list|verify|clean>` to inspect, verify
  SHA-256 fingerprints, and clean managed cache entries. Honor Cargo's
  `--offline` and `--frozen` flags and `CARGO_NET_OFFLINE`.
- Add `--audit` to Cargo build commands to check produced executables, shared
  libraries, and merged `universal2` binaries after Cargo succeeds, and
  `--isolated` to keep outputs for different target version pins separate under
  `target/cargo-portable/isolated/`.
- Expand `cargo portable audit` with `--json` output, `--deny-absolute-rpath`,
  ELF `GLIBCXX_*`/`CXXABI_*`/`GCC_*` symbol version and `RPATH`/`RUNPATH`
  reporting, `--recursive --sysroot <root>` transitive ELF dependency checking
  via `lddtree`, Mach-O slice and deployment version auditing, and Windows
  PE32/PE32+ import and runtime auditing.
- Support `.major.minor[.patch]` deployment target suffixes on
  `*-apple-darwin` and `universal2-apple-darwin`. Export `kIOMainPortDefault`
  in the generated macOS IOKit stub, provide an `xcrun libtool -static`
  fallback via `llvm-libtool-darwin` on Linux, and diagnose missing `SDKROOT`
  paths or `sys/syscall.h` failures with actionable hints.
- Add `--native-prefix <dir>` to Cargo build commands, `cargo portable env`,
  `cargo portable doctor --project`, and `cargo portable cc`/`c++` to overlay
  target headers, libraries, CMake search paths, `bindgen` include paths, and
  `pkg-config` directories without replacing the generated sysroot.
- Add `--runner <qemu|wine|wasmtime>` and `--runtime <root>` to
  `cargo portable run` and `cargo portable test` while letting existing Cargo
  runner configuration take precedence.
- Support Clang 16 to 19 and Apple Clang 15 to 16 alongside newer Clang
  releases by selecting a matching `libc++` 18 or `libc++` 22 pack, invalidate
  native wrapper directories when the compiler or driver changes, and isolate
  CMake build outputs across toolchains.
- Export `BINDGEN_EXTRA_CLANG_ARGS_<target>` for host glibc and musl targets
  and feature-selected dependencies, keep `pkg-config` off host defaults when
  partial search overrides are set, and use the target linker when compiling
  C/C++ source read from stdin.
- Link standalone `wasm32-wasip2` commands as components, diagnose unsupported
  `aarch64-pc-windows-gnu` targets with a hint to use `gnullvm` or `msvc`, warn
  and ignore known ELF-only `-z` linker options on MinGW, fall back to hard
  links and copies when Unix filesystems reject wrapper symlinks, and pass
  targetless Cargo subcommands through while stripping version suffixes from
  `cargo portable metadata --filter-platform`.
- Rewrite `README.md` into a concise landing page, add a user guide under
  `docs/` covering `messense/setup-cargo-portable` for GitHub Actions and
  `napi-rs` cross-builds, and add a weekly application compatibility workflow
  for pinned crates.io packages.

## 0.5.1

- Run `cargo portable install` and `cargo portable env` outside a Cargo project
  without `Cargo.toml` or `CARGO_TARGET_DIR`. Wrappers go in `--target-dir` or
  `CARGO_TARGET_DIR` when set, and otherwise in a toolchain-keyed cache
  directory under `<cache>/wrappers/<key>/` instead of an unrelated project's
  `target/`.
- Pass extra and third-party Cargo subcommands such as `cargo portable nextest
  run` and `cargo portable tree` through with the cross environment, and place
  `--target` after the subcommand's leading words. Forward `cargo portable help
  <subcommand>` to Cargo, and print a hint when `+toolchain` follows
  `portable`.
- Extend the generated macOS SDK with link stubs for CoreText, CoreAudio,
  AudioToolbox, and UniformTypeIdentifiers, plus expanded CoreGraphics symbols
  and `CGShieldingWindowLevel` in AppKit, so crates such as `cpal`, `font-kit`,
  and `rfd` link without Xcode or `SDKROOT`.
- Print `cargo-portable: note:` hints alongside the original tool output when a
  glibc build links with `+crt-static`, when a guarded `pkg-config` probe fails
  to find a library, or when a compile under the generated macOS SDK fails on a
  missing framework header such as `Cocoa/Cocoa.h`.

## 0.5.0

- Extend the generated macOS SDK with link stubs for AppKit, CoreFoundation,
  CoreGraphics, CoreServices (FSEvents), Foundation, IOKit, OpenDirectory,
  Security, SystemConfiguration, `libobjc`, and `libiconv` so crates such as
  `iana-time-zone`, `ctrlc`, `notify`, and `rustls-native-certs` link without
  Xcode or `SDKROOT`.
- Populate `MaximumDeploymentTarget` and `CanonicalName` in the generated
  macOS `SDKSettings.json` so Clang 20 and Clang 22 accept the SDK, and print
  an `SDKROOT` hint when a link fails on a missing framework or symbol.
- Add FreeBSD system library stubs (`libgeom`, `libkvm`, `libmemstat`,
  `libdevstat`, and `libprocstat`) so crates such as `sysinfo` link on
  FreeBSD targets.
- Export versioned `libgcc_s` DWARF frame registration symbols
  (`__register_frame*` and `__deregister_frame*`) on GNU Linux targets for
  JITs such as Wasmtime and Zellij.
- Compile sysroot helper objects with `--edition=2021` so projects pinned to
  older toolchains such as Rust 1.84 can generate sysroots, and print the
  active `rustc` version and sysroot path when a target's standard library is
  missing.
- Guard `pkg-config` from host libraries on all glibc targets, including when
  the target matches the host triple, unless explicit `PKG_CONFIG_*` search
  paths are set.
- Prepend target-prefixed cross tools to `PATH` (and emit prepended and
  appended entries in order in `cargo portable env`) so pre-installed cross
  compilers do not shadow `cargo-portable`'s pinned sysroot wrappers.
- Resolve native unwinder references against Rust's bundled libunwind on
  static musl targets, including when a dependency ships its own `libunwind.a`.
- Use clang's CL frontend for MSVC dependencies so `libffi-sys` selects
  Clang assembly on x64 and `libz-ng-sys` finds its static library.
- Support case-insensitive MSVC SDK library names and Debug builds of CMake
  projects that predate CMP0091.
- Let CMake find dependencies built for the same Cargo target via `cmake-rs`.

## 0.4.1

- Use the workspace's lockfile for bindgen detection so a parent project's
  `Cargo.lock` won't suppress target headers on the first build.
- Provide target-prefixed compilers and archivers for `configure --host`,
  keeping vendored builds such as `sasl2-sys` from using the host compiler.
- Fix CMake cross builds such as bundled `sdl2-sys`: filter include paths
  from object links, provide `install_name_tool` for macOS targets on Linux,
  and build `libdxguid.a` from MinGW headers on demand.

## 0.4.0

- When `cargo-portable` creates the Cargo `target/` directory before Cargo
  does (to place wrapper links in `target/cargo-portable`), it now also writes
  `target/CACHEDIR.TAG`, matching Cargo's behavior (existing directories are
  left untouched).
- Added `{x86_64,aarch64,i686}-pc-windows-msvc` targets. `cargo portable
  fetch-msvc-sdk` downloads Microsoft's Visual C++ runtime and Windows SDK
  from Microsoft's Visual Studio servers after you accept Microsoft's
  license, checking each file's SHA-256; `CARGO_PORTABLE_MSVC_SDK` uses an
  existing SDK in `xwin splat`'s layout instead. It fetches Visual C++ 14.51
  unless `--crt-version` says otherwise, since later runtimes' C++ headers
  require clang 22. C and C++ compile with clang
  against Microsoft's headers and STL, and links run `rust-lld` as
  `lld-link`.

## 0.3.2

- Fixed `*-windows-gnu` builds of `windows-sys` 0.60 and later, and so of
  anything on current tokio, mio, or dirs: rustc's raw-dylib imports run
  `<arch>-w64-mingw32-dlltool`, which `cargo-portable` now provides itself
  (appended to `PATH`, so an installed binutils `dlltool` still wins;
  `cargo portable env` prints it as an addition to the shell's own `PATH`),
  instead of failing with `error calling dlltool ... No such file or directory`.
- `BINDGEN_EXTRA_CLANG_ARGS_<target>` is now exported by default for cross
  targets when `Cargo.lock` lists `bindgen` (or has not been written yet), so
  `bindgen` parses the target's headers instead of the host's `/usr/include`
  (`'bits/libc-header-start.h' file not found` for `librocksdb-sys` and
  others). Set `CARGO_PORTABLE_BINDGEN=0` to turn it off, or `1` to also set
  it for the host triple.
- Links now map library names build scripts copy from gcc toolchains:
  `-lstdc++` links the bundled `libc++` on Linux and BSD, and on
  `*-windows-gnu`, `-lwinpthread` links rust-mingw's `libpthread` and
  `-latomic` is dropped (fixes `snmalloc-sys`).
- `cc -dumpmachine` and `cc -dumpversion` now answer like clang instead of
  failing in `rust-lld` (libbpf's Makefile).

## 0.3.1

- Fixed links with clang's `--ld-path=` (for example
  `-Clink-arg=--ld-path=/usr/bin/mold`): it now selects mold or wild like
  `-fuse-ld=`, taking precedence as in clang, instead of reaching `rust-lld`
  as `unknown argument '--ld-path=...'`.

## 0.3.0

- Added dynamic linking for musl targets: with
  `-C target-feature=-crt-static`, Rust `cdylib`s (such as musllinux Python
  extensions) and binaries link against `libc.musl-<arch>.so.1`, Alpine's
  soname that auditwheel requires, and load `/lib/ld-musl-<arch>.so.1`. The
  unwinder links statically, so libc is the only dependency. `-shared` links
  by `cargo portable cc` are dynamic too, instead of copying `libc.a` into
  the shared object.
- Added `cargo portable cc` and `cargo portable c++` to compile and link C
  and C++ for a target outside Cargo with the same driver, sysroot, and
  headers that Cargo builds use, for example
  `cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello`.
- Fixed C++ exceptions in executables linked by the `cc`/`c++` driver on
  Linux and BSD (one-step builds, CMake, autoconf): ELF links now pass
  `--eh-frame-hdr` as gcc does, so a thrown exception is no longer
  `std::terminate`. Links done by `rustc` already passed it.
- Added `cargo portable audit [--target <arch>-unknown-linux-gnu.<glibc>] <file>...`
  to report an ELF file's architecture, interpreter, direct dependencies, and
  minimum glibc, and to fail with the offending symbols when it exceeds the
  target's glibc version.
- Added mold and wild as linkers for Linux targets: `-fuse-ld=mold` or
  `-fuse-ld=wild` (for example `-Clink-arg=-fuse-ld=mold` in rustflags)
  now links with that program instead of being ignored. wild is used on
  `x86_64`, `aarch64`, `riscv64gc`, and `loongarch64`; other targets keep
  `rust-lld` and print a note.
- Downloads now verify HTTPS certificates with the operating system's trust
  store instead of a bundled Mozilla root list, so corporate CAs and
  TLS-inspecting proxies work without extra setup. On Linux, `SSL_CERT_FILE`
  and `SSL_CERT_DIR` select the CA bundle.

## 0.2.0

- Added WASI C++ support (`libc++` and `libc++abi` built with
  `-fno-exceptions`), a `wasm-ld` linker wrapper delegating `wasm32-wasip2`
  to `wasm-component-ld`, and the `wasm32-wasip1-threads` target.
- Added opt-in `cargo portable fetch-macos-sdk [--version <ver>] [--list]` to
  download and extract Apple's Command Line Tools macOS SDK from
  `swcdn.apple.com` in pure Rust (`xar`, `pbzx`, and `cpio`) with no external
  tools.
- Added `cargo portable env --bindgen` and `CARGO_PORTABLE_BINDGEN=1` to
  export `BINDGEN_EXTRA_CLANG_ARGS_<target>` with POSIX shell quoting for
  `bindgen`.
- Added automatic `pkg-config` host-leak guarding on cross targets unless
  target `PKG_CONFIG_*` variables are explicitly configured.
- Added comma-separated mirror URL fallback in `CARGO_PORTABLE_DATA_URL` with
  pinned SHA-256 verification preserved across mirrors (opt out with
  `CARGO_PORTABLE_DATA_UNVERIFIED=1`), plus weekly Zig update automation in
  `.github/workflows/zig-update.yml`.
- Provided compiler-rt `__atomic_*` helpers in `libc_nonshared.a` across
  Linux glibc, BSD, and 32-bit musl (`i686` and 32-bit ARM), and dropped
  `-latomic` on BSD links.
- Hardened clang and linker defaults: `--no-default-config` and
  `-internal-externc-isystem` / `-internal-isystem` for clang, cached
  case-insensitive VFS overlay (`-ivfsoverlay`) for MinGW headers on
  non-Windows hosts, `--build-id=sha1` on Linux ELF, `--no-insert-timestamp`
  and `-mno-incremental-linker-compatible` on MinGW, `-headerpad_max_install_names`
  and `-no_warn_duplicate_libraries` on macOS, overridable `--dynamic-linker`,
  and `riscv64gc` ABI and ThinLTO flags.
- Expanded test and CI coverage with host-independent `object`-based ELF, PE,
  and Mach-O header verification tests, a cross-target `bindgen` fixture,
  mixed-case `<Windows.h>` checks in `cdriver`, one-step WASI C++ checks, and
  `i686-unknown-linux-musl` in the nightly `-sys` crate corpus.

## 0.1.0

First release.

- `cargo portable build|check|clippy|test|run|rustc|doc|install --target
  <target>` cross compiles with only the rustup toolchain: `rustc` as the
  assembler and `rust-lld` as the linker.
- glibc targets at any version from 2.17 (`x86_64-unknown-linux-gnu.2.17`),
  with stub libraries generated from glibc's ABI lists, for `x86_64`,
  `aarch64`, `armv7`, `armv5te`, `i686`, `powerpc64le`, `s390x`, `riscv64gc`
  and `loongarch64`.
- Static musl targets for `x86_64`, `aarch64`, `i686`, `powerpc64le`, `arm`
  and `armv7` (`musleabihf`) via rustup's self-contained musl.
- macOS (`aarch64`, `x86_64` and `universal2-apple-darwin`) targets from any
  host.
- Windows targets for `{x86_64,i686}-pc-windows-gnu` and
  `{x86_64,aarch64}-pc-windows-gnullvm`, with `rust-mingw` import libraries
  and on-demand import libraries generated from mingw-w64 `.def` files.
- FreeBSD (`x86_64`, `aarch64`, `i686`) and NetBSD (`x86_64`) targets with a
  release suffix (`x86_64-unknown-freebsd.15`), using stub libraries from
  zig's BSD symbol lists.
- C and C++ through a stock clang (C++ needs clang 20 or Apple clang 17) or
  zig's bundled one, with a per-OS split header pack built from zig 0.17.1
  (revision `0.17.1-3`) and libc++ built per target, plus C support for
  `wasm32-wasip1` and `wasm32-wasip2`.
- `cc`, `c++`, `ar` and `ranlib` wrappers that also work as plain compilers
  for CMake, autotools and other build systems.
- `cargo portable env` (with optional `--cmake` toolchain file) prints the
  environment for plain cargo, CI scripts and maturin; `cargo portable
  sysroot` prints a target's sysroot.
