# Architecture

This document explains how `cargo-portable` and `cross-sysroot` work under
the hood, how each target family is supported without external cross
toolchains, and how data files and tests are maintained.

## Workspace layout

The workspace has two crates:

- [`crates/cross-sysroot`](crates/cross-sysroot): library that prepares and
  caches target sysroots (glibc/BSD stub shared libraries, startup objects,
  macOS `.tbd` SDK, MinGW import libraries), discovers `clang` / `zig`,
  loads target headers, and builds `libc++`/`libc++abi`.
- [`crates/cargo-portable`](crates/cargo-portable): CLI (`cargo portable`)
  and multi-call wrapper executable (`cc`, `c++`, `ar`, `ranlib`, `nm`, `wasm-ld`),
  plus universal2 Mach-O merging via `fat-macho` and `cargo portable audit`,
  which reads ELF symbol version requirements with `goblin`. The audit CLI
  parses each input once. `commands::audit` renders both root and recursive
  ELF results. `audit::resolver` resolves the graph and re-exports the legacy
  reporting functions from `audit::report` for library callers.
  `audit --diff` passes two same-format reports to
  `audit::diff` instead of applying target or recursive checks. ELF reuses the
  parser's `requires_interpreter` flag to distinguish a missing loader from
  static linking. Target checks also reject foreign libc sonames, glibc
  version requirements and Android ABI markers. Bare `libc.so` alone does
  not identify a runtime. Standalone `audit` remembers explicit NetBSD and
  OpenBSD release pins so it can warn that unversioned C library symbols
  cannot establish a minimum release. Diffs distinguish executables from shared libraries and
  compare numeric runtime version floors per provider and version family.
  The text renderer names the provider and version or Android import;
  `--json` retains the structured values. When a previous Mach-O slice has
  no known macOS minimum, the text output flags the incomplete comparison.
  A newly known minimum alone does not establish a regression.
  Android ELF audits read symbol versions from `DT_VERSYM`
  even without section headers. Diffs compare mandatory imports and loader
  features against the previous API floor, separately from the declared API.
  Mach-O compares known imports by architecture before filtering
  them for deployment warnings. Symbol comparisons require coverage on both
  sides, while framework loads come directly from load commands.

## Portable Android

`scripts/build-android-sysroot.sh` builds one link-only pack from pinned
AOSP and LLVM sources. For each ABI it builds static libunwind at the
minimum API, then generates versioned stubs and Bionic startup objects per
API. `scripts/android-api.py` derives the audit table from those stubs.
The audit ignores imports available at the ABI's baseline.

`doctor` reports Rust and C support independently of SDK and compiler
discovery. Neither Android backend supports C++ through cargo-portable.

Portable `cc -r` passes only the translated inputs and options to the linker.
For final links the portable backend searches an empty `libgcc.a` after
caller libraries to satisfy legacy `-lgcc` requests. Rust's `compiler_builtins`,
compiler-rt and libunwind provide the runtime symbols.
On final C links the driver searches a weak Rust personality after
`compiler_builtins` for helpers such as RISC-V `__divti3`. The archive is
cached by target outside the pack, which can be shared or read-only. Exported
wrappers pin `runtime_root` for both this archive and compiler-rt so changing
the caller's cache does not change link inputs. Older wrappers fall back to
the embedded bundle's cache or the current cache.

RISC-V starts at API 35 and uses only the portable backend. Clang and the
pack generator target `rv64gcv_zba_zbb_zbs` with LP64D and Bionic's
`asm-riscv` headers. The linker uses `/system/bin/linker64` and 4 KiB
pages, matching [AOSP's RISC-V configuration](https://android.googlesource.com/platform/build/soong/+/refs/heads/main/cc/config/riscv64_device.go).
Rust's tier-three target uses the existing nightly `rust-src` build-std
cache. `prepare_for_targets` resolves the mandatory portable sysroot before
building std, using the same cache and local overrides as the link.
Run `RUSTUP_TOOLCHAIN=nightly bash scripts/ci-android.sh riscv64`
with the published pack or set `CARGO_PORTABLE_ANDROID_SYSROOT` to a local build to
check C and Rust links, the JNI export and API boundaries without a device.

## Wrapper model and environment scoping

`Target::parse` looks for a version suffix after the architecture component.
Dots in architectures such as `thumbv8m.main` belong to the triple. Explicit
unsupported targets fail before wrapper setup. Without `--target`, Cargo
commands pass through, even if Cargo selects a target from its configuration.
For freestanding WebAssembly, SGX and Apple static libraries, `doctor` checks
Rust prerequisites without probing native tools. `prepare` installs only
the Rust standard library for these targets. `env`, `sysroot`, `cc` and
`c++` explain that these Rust-only builds have no native toolchain.

For each target, `Setup::prepare` writes wrappers in `target/cargo-portable/<target>/<key>/`.
The key hashes the wrapper config (including Clang's path and version) and
the driver's version, path, size and modification time. This makes `cc-rs`
rebuild native objects even when both compilers use the same libc++ pack.
Setup validates the line-based UTF-8 config before creating any links. It
hashes and writes the same bytes, rejecting values containing CR or LF.
Each directory contains:

- Links to the `cargo-portable`
  executable named `cc`, `c++`, `clang-cl`, `ar`, `ranlib`, `nm`, `wasm-ld`, `lld-link`,
  and `pkg-config`. Unix prefers symlinks. On filesystems that reject them,
  and on Windows, setup tries hard links and then copies.
- For cross targets except MSVC and WASI, a `bin/` subdirectory containing
  `<triple>-gcc`, `-cc`, `-g++`, `-c++`, `-ar`, `-ranlib` and `-nm` for Autoconf.
  Prepending this subdirectory to `PATH` makes target-prefixed tools use
  `cargo-portable`'s pinned sysroot instead of any pre-installed cross
  toolchain, while unprefixed host compilers such as `gcc` stay untouched.
  On Linux and Windows, Darwin targets also get `install_name_tool` here.
  That name selects LLVM's Mach-O editor in the Rust toolchain's `rust-objcopy`,
  which CMake requires even for static libraries. Windows links or copies
  `rust-objcopy.exe` directly when available. Linux uses a wrapper to set
  `LD_LIBRARY_PATH` so the editor finds `libLLVM`. On Linux, a separate
  `darwin-bin/` under the wrapper root goes last on `PATH` so an installed
  `xcrun` wins over the fallback for `xcrun libtool -static`.
- For `*-windows-gnu`, a shared `target/cargo-portable/bin/` with a link
  named `<arch>-w64-mingw32-dlltool` (`dlltool.exe` on Windows hosts), the
  name rustc looks up for raw-dylib imports. It is appended to `PATH`, so a
  binutils `dlltool` on `PATH` wins. `implib` parses rustc's `.def` file and
  `ar_archive_writer` writes the import library as `llvm-dlltool` does.
  `EXPORTAS` imports the symbol by its exact export name, while a
  GNU `==` alias can resolve to an ordinal through its target's linker name.
- A `config` file storing the resolved target spec, sysroot path, user
  `SDKROOT` (if any), `rust_sysroot`, `rust_lld` path, and resolved `clang`
  path, zig builtins path, and version line. For embedded Clang, setup pins
  the archive-specific executable path, cache root and shared Rust LLVM path
  without unpacking the driver. The first native wrapper extracts and probes
  it under the cache lock, publishing its exact version alongside the driver.
  Wrapper setup and standalone `cc` use the bundled major and archive identity
  so extraction changes neither Cargo's compiler path nor the compiler-rt
  archive selected by `prepare --compiler-rt`. One-step links use the archive
  returned by compilation directly. Standalone object-only links use the last
  recorded driver selection. If it is missing, they can derive the embedded
  driver's identity from the host Rust sysroot without running Clang.
- A `toolchain.cmake` file for `env --cmake`.

`cargo portable install` builds outside the current project, so its
wrappers go under `--target-dir` or `CARGO_TARGET_DIR` when set, and
otherwise under `<cache>/wrappers/<key>/`, keyed by the Rust sysroot,
`cargo-portable` version, `SDKROOT`, compiler path and version, and Zig
builtin headers path. `cargo portable env` uses the same cache directory
when run outside a Cargo project.

`cargo portable cc` and `cargo portable c++` expand response files before
deciding whether to prepare a linker sysroot. On Darwin, dyld paths such as
`@rpath/libfoo.dylib` and bare runpaths such as `@loader_path` pass through
when no response file exists. Compile-only commands use the same header flags
as the wrappers without requiring the Rust target.
Standalone commands cache Clang versions and automatic G++ paths only for
ELF drivers in `/usr/bin` or Linux's `/usr/lib/llvm-N/bin` after resolving
symlinks. Scripts and custom installations get a live probe. Compiler and local archive
metadata are optional: a read-only cache can still serve warmed builds. Hosts
without Unix file change stamps skip these metadata shortcuts.
Object-only links resolve Clang only if they need it, for example to build
libc++. On shared LLVM hosts, embedded Clang uses the selected Rust
toolchain's LLVM version and sysroot, detecting them only if needed.

For repeated compiles, use the wrappers from `cargo portable env` so setup
resolves `rustc`, `rust-lld`, and `clang` once. On Unix, compile-only `cc`
and `c++` commands replace themselves with Clang unless they need to inspect
diagnostics for missing macOS SDK headers. Library calls and multi-step
compiles still wait for Clang. Compare two release builds on x86_64 Linux
with `scripts/bench-wrappers.py <before> <after>`; add `--standalone` to
measure the commands without generated wrappers.

`cargo-portable` exports only target-scoped variables (`CARGO_TARGET_<T>_LINKER`,
`CC_<t>`, `CXX_<t>`, `AR_<t>`, `RANLIB_<t>`, `CXXSTDLIB_<t>`, and optionally
`CMAKE_TOOLCHAIN_FILE_<t>` with `--cmake` and `BINDGEN_EXTRA_CLANG_ARGS_<t>`
with `--bindgen`), plus `PATH` for cross tools. `Setup::apply` preserves the
native `PATH` even when the UTF-8 `Setup.env` view cannot represent it.
Shell and JSON exports describe only the directories to add. Build commands export
`BINDGEN_EXTRA_CLANG_ARGS_<t>` for cross targets and host glibc or musl
when the workspace's `Cargo.lock` lists `bindgen`, is absent, or the command
selects extra features. Other builds avoid the header pack download. `CARGO_PORTABLE_BINDGEN`
forces it on (`1`) or off (`0`). Cross targets and glibc targets matching
the host get target-scoped `PKG_CONFIG_LIBDIR` and `PKG_CONFIG_SYSROOT_DIR`
so `pkg-config` cannot select host libraries outside the sysroot, and
`PKG_CONFIG_<t>` naming the `pkg-config` wrapper, which runs the first other
`pkg-config` or `pkgconf` on `PATH` and, when a query fails, names the
variables that supply target libraries. Explicit search path or sysroot
settings take precedence, and a user's `PKG_CONFIG` keeps the guard but
replaces the wrapper. Build scripts and proc
macros keep using the host toolchain, and user `RUSTFLAGS` / `.cargo/config.toml`
settings remain intact.

### Host-triple builds

Cargo applies `target.<host>.linker` to build scripts and proc macros as
well (`target-applies-to-host` is unstable), which would rebuild every host
artifact whenever you alternate between the host triple and another target.
[`commands/rustflags.rs`](crates/cargo-portable/src/commands/rustflags.rs)
combines the user's effective flags with the linker and optional Rust sysroot
in `Setup::rust_targets` for both Cargo and `env`. Profiler and multi-target
sysroot preparation use these paths directly. `Setup::env` remains the
rendered environment for library users.
When `cargo portable <cmd>` builds a single target, `linker_in_rustflags` in
[`rustflags/cargo.rs`](crates/cargo-portable/src/commands/rustflags/cargo.rs)
passes `-Clinker=<wrapper>` ahead of the user's flags in
`CARGO_ENCODED_RUSTFLAGS`. Nested Cargo calls that clear encoded flags can
still use Setup's target-specific sysroot unless its path contains spaces,
which Cargo would split. Tests also pass the linker and sysroot to rustdoc alongside the
user's rustdoc flags. A custom target rustdoc linker does not suppress the
rustc wrapper or rustdoc's sysroot. With `--target`, rustflags apply
only to target artifacts, so host artifacts stay cached. Cargo also gives
each set of rustflags its own build script output directory, keeping CMake
from reusing another compiler's configuration.

For multiple targets, Cargo splits target rustflags on spaces. A source-built
sysroot path with spaces goes into a per-target `--config` array instead.
The [`env` exporter](crates/cargo-portable/src/commands/rustflags/env.rs)
cannot supply command-line overrides, so it uses `CARGO_ENCODED_RUSTFLAGS`
when necessary. Multiple targets then share one sysroot with a `rustlib`
directory for each triple and must have the same effective Rust flags.

### Driver translation (`cc`, `c++`, `ar`, `ranlib`, `nm`)

Standalone `-r` links of sources and objects skip target `rust-std` setup
on ELF, WASI and portable Android. Android source inputs still need the
portable headers. WASI also skips setup when both startup files and default
libraries are disabled. Named libraries, linker scripts and opaque inputs
retain normal preparation, not additional `-L` paths. Other standalone links use
`cross_sysroot::prepare_native`. macOS, Windows MSVC
and NDK-backed Android use SDK link inputs and skip target `rust-std` setup.
Other targets use Rust-built startup objects, compiler builtins or native
libraries from the target distribution. Portable Android needs the target
for its weak personality archive and compiler builtins. Cargo builds, `env`,
`prepare` and `sysroot` still prepare the Rust target on every platform.

- **Compile-only invocations** (`-c`, `-E`, `-S`, `-M`, `-MM`, `-fsyntax-only`,
  `--version`, `-dumpmachine`, `-dumpversion`, `-print-*`, `-v` with no
  inputs) strip any incoming `--target`/`-target` (working around `cc-rs` passing
  `arm-unknown-linux-gnueabihf` for `armv7`) and invoke `clang` with the
  header pack flags. Clang receives `--no-default-config` (on Clang 16+,
  Apple Clang 15+, and `zig clang`) to ignore host `.cfg` files, plus
  `-Xclang -internal-externc-isystem` for glibc headers (or
  `-Xclang -internal-isystem` on other targets) so clang's builtin headers
  stay ahead of libc without shadowing user `-isystem` paths. `riscv64gc`
  and `riscv64a23` select `-march=rv64gc` and `-march=rva23u64` respectively.
  Both add `-mabi=lp64d` and `-mllvm -enable-machine-outliner=never`.
  32-bit `powerpc` adds `-msecure-plt`, matching Rust and the only PLT
  `rust-lld` links. MinGW adds `-mno-incremental-linker-compatible`
  (reproducible COFF timestamps) and, on non-Windows hosts, a cached
  case-insensitive JSON VFS overlay (`-ivfsoverlay`) over `any-windows-any`
  headers.
- **Link-only invocations** translate gcc-style link lines into `rust-lld`
  arguments (`-flavor gnu`, `darwin`, or `wasm`). Driver target options,
  include flags and search prefixes (`-Bdir` or `-B dir`) stay out of the
  linker inputs. Like `gcc`, `cc` adds
  startup objects and default libraries (`-lc`, and `-lc++` for `c++`)
  unless `-nostartfiles`, `-nodefaultlibs`, or `-nostdlib` is present
  (`rustc` passes `-nodefaultlibs`, and `-nolibc` on `gnullvm`). ELF partial
  links (`-r`) leave startup objects, default libraries, PIE and the loader
  to the final link. On ELF targets
  `-lstdc++` defaults to bundled `libc++` for build scripts written for gcc.
  GNU/Linux builds can opt into GCC's C++ headers and static archive with
  `CARGO_PORTABLE_GXX` or `-stdlib=libstdc++`. Setup records an explicit G++
  in the wrapper config. For the flag alone, wrappers cache the discovered
  paths by target and G++ file identity. Only the archive path reaches
  the linker, keeping GCC's library search paths out of the sysroot. Default
  flags stay deterministic and overridable: Linux ELF adds `--build-id=sha1`
  (unless `--build-id*` or `-r` is given), ELF executables and shared
  libraries get `--eh-frame-hdr` as with gcc (without it, C++ exceptions
  terminate), `riscv64gc` and `riscv64a23` add
  `--plugin-opt=-target-abi=lp64d` for LTO, glibc and BSD skip their default
  `--dynamic-linker` when the caller passes an explicit one, MinGW adds
  `--no-insert-timestamp`, and macOS adds `-headerpad_max_install_names` and
  `-no_warn_duplicate_libraries`. ThinLTO passes through to `rust-lld` for
  pure-Rust `-Clto=thin` builds and for cross-language LTO when the clang
  bitcode version matches `rustc`'s LLVM version. At 4096 bytes or more,
  the driver writes the link arguments after the startup options to a
  temporary response file using the linker's quoting rules. For Linux
  targets, the last `-fuse-ld=mold` or
  `-fuse-ld=wild` (overriding the `-fuse-ld=lld` rustc passes), or the last
  `--ld-path=`, which clang lets override any `-fuse-ld=`, runs that
  linker with the same GNU ld arguments instead; wild also gets `-m
  <emulation>`, since it otherwise assumes the host architecture, and runs
  only on `x86_64`, `aarch64`, `riscv64gc`, and `loongarch64` (it rejects
  other emulations, and its `powerpc64le` output crashes). Any other
  `-fuse-ld=` value or target falls back to the target's default linker:
  mold for ELFv1 PowerPC64 glibc and SPARC64 targets (Linux glibc, NetBSD,
  OpenBSD and Solaris), GNU `ld` (`-m elf32_sparc -nostdlib`) for 32-bit SPARC Linux
  glibc, and `rust-lld` elsewhere. Builds check for mold or GNU `ld` even with
  cached stubs unless the caller supplies a linker. `doctor` warns about
  SPARC64 unaligned relocations before mold 2.41.
  ELF and WebAssembly LLD links request POSIX response-file quoting even
  on Windows. Compile-only commands discard linker selectors.
- **One-step invocations** (`cc x.c -o x`, used by autoconf and CMake
  compiler probes) keep `-fuse-ld=` and `--ld-path=` out of the compile
  step and separate compile and link flags (including two-token
  flags such as `-I <dir>`, `-D <def>`, `-L <dir>`, `-l <lib>`, and
  `-framework <Name>`), compile each source to a temporary `.o`, and link
  with the selected linker.
- **`ar` and `ranlib`** are implemented in pure Rust using
  `ar_archive_writer` and `object`, supporting `@rsp` files and rejecting
  non-basename extraction paths on `ar x`.
- **`nm`** uses `object` to read ELF, Mach-O and COFF symbols directly,
  including archive members. Autoconf can inspect foreign objects even
  when the host's `nm` cannot read their format.

## Sysroot generation by platform

Sysroot generation normally uses `rustc --emit=obj`, `core::arch::global_asm!`
and `rust-lld`. Source-built musl, Vega and OpenHarmony also need Clang. ELFv1 PowerPC64 glibc
and SPARC64 targets (Linux glibc, NetBSD, OpenBSD and Solaris) use mold, and 32-bit
SPARC Linux glibc uses GNU `ld` (`elf32_sparc`).

Within `cross-sysroot`, `cabi.rs` reads GNU, BSD, Haiku and illumos snapshots
and `cabi/asm.rs` emits ELF definitions and version scripts. The format and
embedded databases are private. `elf.rs` runs scoped jobs, assembles and links stubs, and emits
common definitions such as `__dso_handle`. Each family chooses its linker,
symbols, version maps, sonames and startup code.

When rustup has no prebuilt std, `Toolchain::build_std` uses nightly Cargo's
release profile at opt-level 3. Debug and release applications share this
cached std. It supports unwinding regardless of the application's panic
strategy, with `panic_abort` alone compiled for abort. It retains bitcode
for LTO and splits `compiler_builtins` into small objects so C-only links
can pull in individual helpers.

### Linux glibc

OpenEmbedded and Vega keep their vendor triples for rustc and build-std.
`gnu_arch::VENDOR_TARGETS` maps them to the corresponding GNU targets for
glibc symbols, Clang and supplemental compiler-rt sources. Vega starts at
glibc 2.35 and has no shared `libgcc_s`. `unwind.rs` builds static
`libunwind.a` from rust-src with Clang for Rust and native links.

Big-endian PowerPC64 ELFv2 shares the ELFv2 startup code, symbol versions
and `/lib64/ld64.so.2` loader with little-endian PowerPC64. Clang uses
`-mabi=elfv2` with the big-endian triple. For `armeb`, the linker converts
instructions to BE8 in shared libraries and executables, not relocatable objects.

The x86-64 `gnuasan`, `gnumsan` and `gnutsan` targets keep their Rust
triples so rustc instruments Rust code and links the matching sanitizer
runtime. They share the ordinary `x86_64-unknown-linux-gnu` sysroot at the
requested glibc version. Building it needs that target's `core`: instrumenting
the startup objects would put ASan redzones in the constructor table.
Clang uses the ordinary GNU triple. For `gnumsan` it also passes
`-fsanitize=memory` so native writes update the shadow memory Rust reads.
Clang searches `rt/sanitizer` headers extracted into the cache after its own
headers, so libc++ and user code can include the MSan interface even when
the compiler ships without compiler-rt.
Standalone executables link rustc's MSan archive. Rust links supply their
own copy, and shared objects rely on the loading executable's runtime.
The default is glibc 2.34 because the prebuilt runtimes call
`sysconf(_SC_SIGSTKSZ)`. Older explicit pins trigger a warning in Cargo
commands, `doctor` and target-aware audits. ELF symbol versions alone cannot
express the minimum for a `sysconf` argument.

Big-endian PowerPC and PowerPC64 use the same Linux snapshots as the other
ports. The 32-bit hard-float ABI uses glibc's `powerpc32/fpu` lists to
exclude soft-float-only functions and data.

[`crates/cross-sysroot/src/glibc.rs`](crates/cross-sysroot/src/glibc.rs)
selects an exact target and release from `linux-gnu.cabi` and generates:

- Stub shared libraries (`libc.so.6`, `libm.so.6`, `libpthread.so.0`,
  `libdl.so.2`, `librt.so.1`, `libutil.so.1`, `libresolv.so.2`,
  `ld-linux*.so.*`) exporting each symbol only at the versions present in
  the requested glibc release.
- `Scrt1.o` (ported from glibc's `sysdeps/<arch>/start.S`), `crtbeginS.o`
  (`__dso_handle`), and a `libgcc_s.so.1` stub. On 32-bit SPARC, the
  quad-precision long double helpers use the `GCC_LDBL_4.0.0` version.
- `lld/crtbeginS.o` and `lld/crtendS.o`, which rust-lld links use instead of
  `crtbeginS.o`. They run the `.ctors` and `.dtors` tables that GCCs built
  without `--enable-initfini-array` emit, rustup's s390x profiler runtime
  among them, the way GCC's crtstuff.c does. GNU ld, mold and wild move those
  tables into `.init_array` and `.fini_array` themselves; rust-lld doesn't.
- `libc_nonshared.a` holding glibc's nonshared wrappers (`stat`, `mknod`,
  `__libc_csu_init` on glibc < 2.34) plus compiler-rt helpers that clang-built
  C calls and Rust's `compiler_builtins` lacks: `__atomic_*` helpers (built
  from [`crates/cross-sysroot/src/rt/atomic.rs`](crates/cross-sysroot/src/rt/atomic.rs)),
  `__cpu_model` on x86, `__clear_cache` on ARM, `__aeabi_read_tp` on
  32-bit ARM (using the `0xffff0fe0` kernel helper on `armv4t` and `armv5te`), and the
  `__sync_*` helpers on 32-bit ARM (built from
  [`crates/cross-sysroot/src/rt/arm_sync.rs`](crates/cross-sysroot/src/rt/arm_sync.rs)
  on the `0xffff0fc0` and `0xffff0fa0` kernel helpers), which clang calls
  for atomics when it targets cores older than ARMv6.

`Target::default_linker` supplies the same choice to ELF stub generation,
linker preflight, `doctor`, and final links before user overrides. It selects mold on
`powerpc64-unknown-linux-gnu`, `sparc64-unknown-linux-gnu`,
`sparc64-unknown-netbsd`, `sparc64-unknown-openbsd` and `sparcv9-sun-solaris`. `rust-lld` rejects
ELFv1 objects, SPARC64 thread-local storage relocations, and SPARC64
`R_SPARC_64` relocations in PIC/PIE objects. ELFv1 enters through a descriptor
in `.opd` that supplies the TOC. It selects GNU `ld` with
`-m elf32_sparc -nostdlib` for `sparc-unknown-linux-gnu` (neither `rust-lld`
nor `mold` supports 32-bit SPARC), Clang compiles C/C++ with `-mcpu=v9` to
match Rust's V8+ ABI, and `clang/vfs.rs` aliases `gnu/stubs-32.h` and
`gnu/lib-names-32.h` to Zig's 64-bit SPARC generated headers. SPARC64 uses the
V9 stack bias and passes the loader's finalizer from `%g1`; 32-bit SPARC has
no stack bias. SPARC `global_asm!` still requires `asm_experimental_arch`, so
the generator scopes `RUSTC_BOOTSTRAP` to each generated crate in its rustc
subprocess.

The driver selects the linker once, then uses it to build the link line and
run the command. [`Linker::plan`](crates/cargo-portable/src/link/plan.rs)
keeps startup options such as lld's `-flavor` and MinGW's `-m` on the command
line. The [platform-specific builders](crates/cargo-portable/src/link) supply
the body, so BFD's startup `-nostdlib` cannot suppress the driver's runtime.
They share one [argument reader](crates/cargo-portable/src/link/args.rs), which
unpacks `-Wl,` and `-Xlinker`.

Only the linker can tell a library from another option's value, as in
`-Wl,--wrap,-lm`, so the driver never removes or renames a library the caller
names. Where a target has that library under another name or inside libc,
[`Config::stub_lib_dirs`](crates/cargo-portable/src/link/stubs.rs) adds a search
directory with an empty archive or a copy of the real archive keyed by its
contents. Thin archives and linker scripts stay in place behind an `INPUT`
script so their relative references still resolve. `prepare` warms
the same directories, including the separate `-lstdc++` alias with `--cxx`.
On glibc and musl, `-lgcc` falls back to an empty archive because Rust supplies
the compiler builtins. For C++ runtime and musl linkage decisions, `requested_libraries` skips
known option operands, including symbol names passed through `-Wl` or
`-Xlinker`. MinGW uses a separate best-effort scan to find missing imports.
Neither scan edits the command.

For glibc, musl, OpenHarmony, BSD and Solaris/illumos, [`elf::Link`](crates/cargo-portable/src/link/elf.rs)
translates driver arguments once, applies the selected libc's rules, then
combines startup objects, user inputs and trailing libraries in that order.
On glibc and BSD, caller `-L` directories precede the sysroot. On musl and
OpenHarmony, empty archives for libraries folded into libc come after the
caller's directories too.
For example:

- On 32-bit ARM with glibc < 2.23, `rust-lld` places `.ARM.exidx` between
  `.rel.dyn` and `.rel.plt`, which breaks `BIND_NOW` in older `ld.so`
  (glibc bug 14341), so `-z lazy` is appended.
- `-latomic` (passed unconditionally on 32-bit targets by crates such as
  `openssl-sys`) finds an empty archive because `libc.so` groups
  `libc_nonshared.a`, which supplies the `__atomic_*` helpers. Its directory
  comes last, so a libatomic the caller supplies wins.

### OpenHarmony

`scripts/ohos-pack.py` combines OpenHarmony's public musl headers and libc
export map with its musl fork's architecture headers and startup sources,
Linux UAPI headers and LLVM libunwind sources. The `ohos` part has separate
ARM and LP64 symbol lists because ARM has EABI helpers and time64 redirects.
`ohos.rs` builds a link-only `libc.so` with sized data symbols, startup
objects, nonshared helpers and static `libunwind.a`. ARM EHABI needs unwind
tables in the unwinder itself for Rust to catch a panic. On x86-64, Clang
uses binary128 `long double`, so compiler-rt supplies quad complex helpers
without adding another copy of the atomic runtime.

`elf::Link::ohos` links dynamic PIEs and shared objects. Executables use
`/lib/ld-musl-<arch>.so.1` (`arm` for ARMv7). Clang uses native ELF TLS
instead of depending on emulated TLS helpers. Only execution needs the
platform loader. An ELF audit cannot establish API-level availability.

### Linux musl

Targets without rustup std build musl 1.2.5 and its startup objects from
source with `-Os`, link dynamically and use the system `libgcc_s.so.1`. Thumbv7 NEON
uses ARMv7 hard float with `-mthumb -mfpu=neon` and ARM EHABI unwind symbols.
PowerPC SPE adds `-mspe` to the PowerPC triple and uses `ld-musl-powerpc-sf.so.1`
instead of the ordinary `ld-musl-powerpc.so.1`. On a source cache miss,
`CARGO_PORTABLE_MUSL_SOURCE` supplies the same SHA-256-pinned tarball locally.
`crates/cross-sysroot/src/musl/source.rs` implements the archive and startup
object rules of the pinned Makefile with the selected Clang driver and the
Rust archive writer. Review these rules and generated headers when updating
musl. Dynamic C++ links use `libgcc_s` for unwinding on these targets.
On a cold offline build or with a local archive, setup validates the source
before compiling Rust std unless a cached runtime or sysroot suffices.

Targets with prebuilt std use rustup's `self-contained` musl (`crt1.o`, `rcrt1.o`, `crti.o`, `crtn.o`,
`crtbegin*.o`, `crtend*.o`, `libc.a`, `libunwind.a`). As in an installed musl,
`-lm`, `-lpthread`, `-ldl`, `-lrt`, `-lutil`, `-lcrypt`, `-lresolv` and `-lxnet`
find empty archives because `libc.a` holds their code. These fallbacks follow
the caller's search directories; the real `-lgcc_s` unwinder alias still
precedes them. On 32-bit x86 and 32-bit
ARM musl, [`crates/cross-sysroot/src/musl.rs`](crates/cross-sysroot/src/musl.rs)
builds a `libc_nonshared.a` with the `__atomic_*` helpers (plus the
`__sync_*` helpers and the weak EH personality routine on 32-bit ARM, and
`__stack_chk_fail_local` on i386),
which the link driver appends even under `-nodefaultlibs` or `-shared`.

Links with `-shared`, or non-static links that ask for `-lgcc_s` (rustc's
default on `riscv64gc`, `loongarch64` and `powerpc64`, or an explicit
`-C target-feature=-crt-static`), are dynamic: a shared object must not carry
its own copy of `libc.a`, and static musl has no `libgcc_s`. Every other link
stays static.
`musl.rs` generates a stub `libc.so` from the default-visibility symbols of
rustup's `libc.a`, following Alpine's soname convention `libc.musl-<arch>.so.1`.
For big-endian PowerPC64, which Alpine does not ship, the `powerpc64` loader
accepts `libc.musl-ppc64.so.1` as itself like any other `libc.*` name.
The link driver searches the stub ahead of the self-contained
directory, uses `Scrt1.o` and `--dynamic-linker=/lib/ld-musl-<arch>.so.1` for
executables, and resolves `-lgcc_s` to the self-contained `libunwind.a`.
The output then needs only libc: minimal musl systems have no `libgcc_s`, and
a wheel repaired on a glibc host would bundle glibc's.
On musl and OpenBSD, `cc` links that explicitly name `-lc++` or `-lstdc++`
get the same default unwinder as `c++` links.

### Haiku

Both x86 targets build std from source. `cross-sysroot/src/haiku.rs` builds
link-only DSOs from `data/haiku.cabi` (regenerate together with
`data/haiku.LICENSE` via `python3 -I scripts/update-cabi.py haiku`) and the
shared unwinder list. C builds use the `haiku` header pack part derived from
R1/beta6 sources. Neither path needs a Haiku installation. C++ and static
executables are unsupported.

Haiku's runtime_loader calls `_start(argc, argv, env)` in an `ET_DYN`
image without `PT_INTERP`. `start_dyn.o` sets libroot's argument and thread
state before calling `main`. Executables and shared libraries export version
and ABI markers from `init_term_dyn.o`, including through rustc's cdylib
export filter. On hybrid x86 this selects the modern `/boot/system/lib/x86`
libraries instead of GCC 2. Haiku and NetBSD share `elf::frame_crt` to
register `.eh_frame` with libgcc_s for unwinding. Links against libroot
search `libc_nonshared.a` for wide atomics on both Haiku targets.

### FreeBSD, NetBSD, and OpenBSD

[`crates/cross-sysroot/src/bsd.rs`](crates/cross-sysroot/src/bsd.rs) selects
the newest CABI snapshot for the port no newer than the requested release.
It generates versioned (`FBSD_1.x`) or unversioned stub libraries,
`libc_nonshared.a` (with `__atomic_*` helpers grouped into `libc.so`),
`Scrt1.o`, `crtbeginS.o`, and (on NetBSD) `crtendS.o` for `.eh_frame`
registration. C compiles receive `-fPIE` because clang defaults to non-PIC on
BSD while binaries link PIE. FreeBSD startup calls `__libc_start1`, so
both `doctor` and sysroot generation require FreeBSD 14 or later.
FreeBSD 15 adds `libsys` and moves `libutil` from `.so.9` to `.so.10`.
`-latomic` and the `-lgcc` rustc names on `powerpc64le` FreeBSD
find empty archives because `compiler_builtins` supplies those helpers.
FreeBSD's ARMv6, ARMv7, RISC-V and PowerPC ports build std from source.
PowerPC enters Rust's implementation of the C `_start` directly. ARM passes
the stack arguments and loader registers through a shim to the same routine.
[`bsd/start.rs`](crates/cross-sysroot/src/bsd/start.rs) also handles the
NetBSD ARM, MIPS, PowerPC and SPARC64 and OpenBSD PowerPC and SPARC64 entry
conventions. MIPS exports `__start` as well as `_start` for rust-lld's default
entry point.

NetBSD ports other than `x86_64` build std from source. On SPARC64 the
`libgcc_s` stub exports `__register_frame_info` and `__deregister_frame_info`
at `GCC_3.0` so mold keeps `crtbeginS.o`'s weak imports for ld.elf_so.
RISC-V snapshots start at NetBSD 11.0, so `riscv64gc` defaults to that
release. Executables
on this port bind lazily because NetBSD's RISC-V ld.elf_so fails when it
eagerly binds a PLT slot to an undefined weak function.

BSD native links search `libm` with `--as-needed` for compiler-rt's complex
division helpers. On x86 OpenBSD and DragonFly, compiler-rt also supplies
x87 complex multiplication and integer powers. RISC-V OpenBSD uses `sysarch`
to synchronize the instruction cache. RISC-V FreeBSD registers and requests
`MEMBARRIER_CMD_PRIVATE_EXPEDITED_SYNC_CORE`, which runs `fence.i` on CPUs
active in the process. A rejected syscall leaves only the local fence.
FreeBSD 14's `sysarch` returns `ENOTSUP` and its RISC-V context switch uses
`sfence.vma`, not `fence.i`. Even on success this cannot cover migration to
a previously inactive CPU. JITs need CPU affinity and execution-side fences.

OpenBSD has no rustup standard library, so it uses the source-built std of
tier-three Linux targets. On i686, `_start` reads argc, argv and envp from
the original stack and passes ld.so's cleanup function from `%edx` as the
fourth argument to `___start` on a 16-byte aligned stack.
The standard library calls `getexecpath` from the OpenBSD 8.0 snapshot.
Rust's unwinder links the system `libc++abi.so`,
which gets a stub with LLVM libunwind's `_Unwind_*` functions, and
`compiler_builtins` links `libcompiler_rt.a`, which holds the `__atomic_*`
helpers and `__emutls_get_address` for OpenBSD's emulated TLS
([`crates/cross-sysroot/src/rt/emutls.rs`](crates/cross-sysroot/src/rt/emutls.rs)).
`crtbeginS.o` defines the stack protector's `__guard_local`, which ld.so
randomizes (`PT_OPENBSD_RANDOMIZE`, emitted by both `rust-lld` and `mold`).
`rust-lld` links get `-z nobtcfi`, since rustc emits no IBT or BTI landing
pads (omitted for SPARC64 `mold` links), and lose the host's `/usr/lib` that
`compiler_builtins` adds. Clang before 21 crashes on OpenBSD's stack guard on
AArch64, so it compiles there with `-fno-stack-protector`.

### DragonFly BSD

[`scripts/dragonfly-pack.py`](scripts/dragonfly-pack.py) reads a pinned
DragonFly 6.4.2 source checkout. The `dragonfly` part carries public headers,
the x86-64 `lib/csu` sources, upstream notices, and assembly and version scripts
generated from the libc and libm symbol maps and other libraries' declarations.
The maps omit ELF types, so the generator records data sizes and marks `errno`
and `_ThreadRuneLocale` as TLS. The unversioned `libpthread.so.0` stub uses
`libthread_xu` aliases in preference to libc's fallback thread functions.
Even Rust-only links need this pack, so preparation resolves it before
building std. The target suffix names the ABI (`.6.4`), not the patch release.

[`bsd/dragonfly.rs`](crates/cross-sysroot/src/bsd/dragonfly.rs) builds the
stubs and compiles the startup files with Clang. `Scrt1.o` supplies both
DragonFly notes, initializes TLS, then asks `/usr/libexec/ld-elf.so.2` to run
constructors. The libc stub references `environ` and `__progname` to export
them from the executable. Rust requests `libgcc_pic.a` for unwinding. As on
Vega, [`unwind.rs`](crates/cross-sysroot/src/unwind.rs) builds it from
`rust-src`. The sysroot cache key includes the Rust and pack versions.

To reproduce the pack separately, run `python3 -I scripts/build-header-pack.py
--dragonfly-only YYYYMMDD DIR` with the date from `data.rs`. Use a dedicated
directory because this also writes `SHA256SUMS`. `--dragonfly-source PATH`
selects a local checkout of the pinned commit. Set `CARGO_PORTABLE_DATA` to
`DIR` and build `tests/fixtures/{dragonfly,hello,ctest}` with nightly for
`x86_64-unknown-dragonfly` using one `--target-dir`. On Linux, run
`scripts/ci/test-dragonfly.sh dfly-x86_64-6.4.2_REL.iso TARGET_DIR/x86_64-unknown-dragonfly/debug`
with xorriso and QEMU. Only this runtime test uses the release ISO. The build
never reads libraries or headers from the guest.

### GNU/Hurd

The `i686` and `x86_64` ports share the glibc ABI reader, x86 startup
assembly and `libgcc_s` generator with Linux. Both use glibc 2.41 and a
GNU ABI note with OS 1. The interpreters are `/lib/ld.so` on i686 and
`/lib/ld-x86-64.so.1` on x86-64. HTL's `libpthread.so.0.3` and `librt`
remain separate. The `libc.so` linker script groups `libc.so.0.3` with
`libmachuser.so.1` and `libhurduser.so.0.3` under `AS_NEEDED` for RPCs.

The two RPC lists are empty upstream, so
[`build-hurd-pack.py`](scripts/build-hurd-pack.py) runs
MiG with each target's Mach headers and glibc's Machrules. It records
public and internal calls, server dispatchers and routine table sizes for
[`cabi/gnu.py`](scripts/cabi/gnu.py). The `hurd` pack
contains the installed headers and licenses, never target binaries.
On x86-64 Linux with gcc-multilib, flex, bison and gawk, run
`python3 -I scripts/build-hurd-pack.py YYYYMMDD OUT_DIR` in a separate
output directory to verify the tables and build just this part. Add
`--update-abi` to regenerate RPC inventories after changing source pins,
then regenerate `hurd-gnu.cabi` with the GNU generator.

Build `tests/fixtures/hurd` with nightly and `rust-src` and run `hurd-probe`
in the corresponding Debian GNU/Hurd VM. It checks Mach port rights, compares
Hurd `io_stat` with C and Rust metadata in a thread, then catches a panic.

### illumos and Solaris

Zig has no illumos or Solaris libc data, and Solaris 11.4's own headers and
libraries are not open source. The x86-64 and SPARC targets use the illumos
project's sysroot archive `20210501-e0b4275f34-v0`, the one Rust's CI builds
the illumos standard library against.
[`scripts/cabi/illumos.py`](scripts/cabi/illumos.py) (`python3 -I
scripts/update-cabi.py illumos`) reads the functions, objects, weak bindings
and co-located data aliases its amd64 libraries export (`libc`, `libm`,
`libsocket`, `libnsl` and the others rustc and common build scripts link)
from their dynamic symbol tables into `data/illumos.cabi`, including
`SUNWprivate` symbols, which the headers use: `assert` calls
`__assert_c99`. The generator uses the matching illumos `libc/port/mapfile-vers`
to distinguish amd64 and SPARC V9 exports, including the `_Qp_*` quad-precision
helpers and the object versus function definitions of `__flt_rounds`.
The `illumos` header pack part holds the archive's `usr/include`. For SPARC,
Clang and bindgen search `include/sparcv9-illumos` first. The pack builder
reads the `install_h` lists in `uts/sparc` at the sysroot's source revision
so register sets, contexts and stack layouts match V9 rather than x86.

ARM64 illumos instead targets OmniOS Braich 151059, whose kernel identifies
the [arm64-gate revision](https://github.com/richlowe/illumos-gate/tree/1ba5fbc24a02c87b2b4d3e8d635d5af58338826e).
[`scripts/illumos-arm64.py`](scripts/illumos-arm64.py) selects public headers
from `head` and `uts/common` using the package manifests, then installs the
`uts/aarch64` machine headers into a separate `illumos-arm64` part (`--pack`).
`scripts/cabi/illumos.py` reuses its mapfile parser to evaluate the LP64 ARM
branches into the `aarch64` target of `data/illumos.cabi`, including
`libm.so.0` rather than `libm.so.2`. `-lposix4` resolves to `librt.so.1` and
libc supplies the `-lssp` symbols. Neither generation nor compilation reads a
guest SDK or guest libraries.

[`crates/cross-sysroot/src/solarish.rs`](crates/cross-sysroot/src/solarish.rs)
generates unversioned stub libraries from `data/illumos.cabi`, plus the shared
`libgcc_s.so.1` stub and `libc_nonshared.a` with the `__atomic_*` helpers.
`crt1.o` follows illumos' `usr/src/lib/crt`: `_start` hands argc, argv and
`ld.so.1`'s exit handler to `_start_crt`, which sets `_environ` and
`___Argv`, calls `__fpstart` on x86 and ARM64 and runs `main`; `ld.so.1` runs the init and
fini arrays. On SPARC, argc follows the register window at `%sp + 2047 + 128`
and `%g1` holds the exit handler. `crt1.o` also defines `_lib_version`,
`__xpg4` and `__xpg6`, as the `values-Xa.o`
and `values-xpg6.o` objects that GCC and Clang link do, and the libc stub
refers to them so they land in the executable's dynamic symbol table, where
libc and libm look them up. `crtbegin.o` defines `__dso_handle`.

On ARM64, the initial SP points to argc, argv starts eight bytes later and
`x2` holds the exit handler. Braich's `libgcc_s` needs explicit unwind table
registration: `rust-lld` defines `__eh_start` at `ADDR(.eh_frame)` for links
with `crt1.o`, which calls `__register_frame` before `main`. Without it,
even a caught Rust panic aborts. The [guest fixture](tests/fixtures/illumos/README.md)
checks this path, argv and C thread-local storage across Rust threads.

Solaris 11.4 runs binaries built against these libraries as it runs those
built on older Solaris releases. Its stubs add `__sysconf_xpg7` and
`__xnet7_socket`, which Rust's libc crate links on Solaris. A C function that
illumos added after the fork links for Solaris too, but fails at run time if
Solaris lacks it.

The link driver translates rustc's Solaris ld flags `-z ignore` and
`-z record` to `--as-needed` and `--no-as-needed`, uses
`/usr/lib/amd64/ld.so.1`, `/usr/lib/ld.so.1` (ARM64) or `/usr/lib/sparcv9/ld.so.1` as the interpreter,
and passes `--hash-style=sysv`,
since `ld.so.1` does not read `DT_GNU_HASH`. Executables are not PIE, as with
rustc's own illumos and Solaris links. C compiles target
`x86_64-pc-solaris2.11`, `aarch64-unknown-solaris2.11` or `sparcv9-sun-solaris2.11`, and illumos adds `-D__illumos__` as its GCC does.
Compiler-rt supplies x87 long double complex multiplication, division and
integer powers. The driver adds `-lm` under `--as-needed` because `__divxc3`
uses libm's `fmaxl`, `logbl` and `scalbnl`.
C++ is rejected: libc++ supports neither OS.

### Apple static libraries

`crates/cargo-portable/src/commands/apple.rs` builds Rust `staticlib` crates
for iOS, Mac Catalyst, tvOS, watchOS and visionOS without macOS wrappers or an
SDK. It rejects unambiguous binary and dynamic library requests before
setup, leaving workspace selection to Cargo. It filters out libraries built for host build scripts before validating
target outputs. It sets the platform's deployment variable and separates Cargo build
directories by triple and deployment version. `audit/apple/targets.rs` maps
Rust triples to Mach-O platforms, deployment floors and Clang spellings.
`crates/cargo-portable/src/audit/apple.rs` checks every Mach-O member. Modern
objects identify the platform in `LC_BUILD_VERSION`; for legacy
`LC_VERSION_MIN_IPHONEOS`, ARM64 means device and x86-64 means simulator.
Legacy ARM64 `LC_VERSION_MIN_TVOS` and `LC_VERSION_MIN_WATCHOS` identify
devices. Each object must have one deployment command. `audit/ios.rs`
keeps the public iOS API restricted to iOS device and simulator archives.
All members must resolve to one triple. The highest minimum must equal the
build target, or be no higher than the requested standalone audit target.

### macOS

For `aarch64` and `x86_64`, `-fuse-ld=mold` selects the `ld64.mold`
driver from mold 3.1.0 or newer. `link/mold.rs` probes the requested
driver with `-v` at link time and preserves its name because mold selects
Mach-O by `argv[0]`. Both linkers use the same Darwin arguments, response
files and generated-SDK output checks. Only `rust-lld` gets `-flavor darwin`;
it remains the default and handles linker-plugin LTO.

For linker-plugin LTO, `link/darwin.rs` passes `-object_path_lto <output>.lto`
unless the caller supplies a path or strips debug information. `rustc` runs
`dsymutil` after `rust-lld` exits, so the native objects must survive the link.
The linker arguments don't distinguish packed debug info from a build without
debug info, so both can leave objects in the Cargo target directory.

[`crates/cross-sysroot/src/darwin.rs`](crates/cross-sysroot/src/darwin.rs) builds
a minimal SDK from Zig's `libSystem.tbd` (with aliases for `libc`, `libm`,
`libpthread`, `libdl`, `libinfo`, and `librpcsvc`) and `SDKSettings.json`.
`arm64e.x1-*` entries are stripped from `targets:` lists so `rust-lld` in
Rust 1.99 and older can parse Xcode 27 `.tbd` files.
On Apple Silicon, compiler-rt supplies `__divdc3` and `__divsc3` for C
complex division because the arm64 libSystem stub lacks those exports.

`scripts/update-macos-stubs.py` copies the framework and `usr/lib` stubs
from a checksum-pinned release of the
[osxcross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk), which
builds them from Apple's open source and public documentation only (0BSD).
The script runs `fw_doc` from a checksum-pinned upstream commit for seven
new frameworks and eight existing ones where upstream removed static
declarations. It reads symbol introduction versions for the new frameworks
from upstream's documentation lists.
SDK assembly and Mach-O audits share `darwin::framework_floor` for
UserNotifications (10.14), UniformTypeIdentifiers (11.0) and ScreenCaptureKit (12.3).
The script skips the Open SDK's `libSystem` and `libc++`/`libc++abi`: C++ links use
the libc++ that cargo-portable builds. `libresolv` is the Open SDK's
`libresolv.9`, since `resolv.h` renames its functions to `res_9_*`, which
only that library exports. The script adds the Objective-C classes and the
few private or renamed functions that crates import but the Open SDK omits.
It moves a few exports newer than the default deployment targets, such as
`kIOMainPortDefault`, to `data/macos-additions.json`, and the SDK adds each
back only when the deployment target is new enough.
Frameworks go under `System/Library/Frameworks/<name>.framework` for normal
`-framework` lookup, and libraries go under `usr/lib` as `<name>.tbd` plus the
Open SDK's other names, such as `libcurses.tbd`. Each stub is also written at
its install name with a `.tbd` extension, where `rust-lld` looks for
re-exported libraries such as Cocoa's AppKit and CoreServices'
CoreFoundation. The cache
key includes the stub contents. An explicit `SDKROOT` replaces the generated
SDK entirely.

On macOS hosts, `SDKROOT` is left unset in the Cargo environment so host
build scripts compile with Xcode's SDK; any user-set `SDKROOT` is captured
into the wrapper `config`, and `rustc`'s `xcrun`-derived `-isysroot` is
ignored during linking. On macOS, `toolchain::lld_command` prepends the
toolchain's `lib/` directory to `DYLD_FALLBACK_LIBRARY_PATH` so `rust-lld`
in Rust 1.98.0 to 1.99.0 finds `libLLVM.dylib` when invoked directly
(`rust-lang/rust#163947`).

`universal2-apple-darwin` expands to both `aarch64-apple-darwin` and
`x86_64-apple-darwin`, reads Cargo's JSON compiler-artifact messages on
`build`, and merges executables, `.dylib`, and `.a` outputs with `fat-macho`.

[`crates/cross-sysroot/src/macos_sdk.rs`](crates/cross-sysroot/src/macos_sdk.rs)
implements the opt-in `cargo portable fetch-macos-sdk` subcommand in pure
Rust. It fetches Apple's public `.sucatalog` plist from `swscan.apple.com`,
discovers `CLTools_macOS*_SDK.pkg` entries, downloads the chosen release from
`swcdn.apple.com`, extracts `MacOSX*.sdk` directly through `xar`, `pbzx`, and
`cpio` with no external tools, and stores the SDK under
`cross_sysroot::cache`.

### Windows (`windows-gnu` and `windows-gnullvm`)

Because rustup does not offer `rust-mingw` on non-Windows hosts,
[`crates/cross-sysroot/src/download.rs`](crates/cross-sysroot/src/download.rs)
downloads the matching `rust-mingw` tarball from `static.rust-lang.org` and
verifies its `.sha256` file. Offline, `doctor` checks for the same cached
sysroot or local archives as the build, including separate i686 GNU startup
objects. Preparation validates archive contents.

PE audits reject direct imports of only the opposite MinGW runtime:
`windows-gnu` expects MSVCRT and `windows-gnullvm` expects UCRT. A static,
mixed or delay-only runtime does not establish the target ABI.

- **`windows-gnu`**: compiles C with `-D__MSVCRT_VERSION__=0x600`, adds
  `__sys_nerr` / `__sys_errlist` compat shims, and synthesizes `__imp_*`
  pointer objects into `libmsvcrt.a` and `libmingwex.a` for symbols newer
  mingw-w64 headers declare `dllimport`. For `i686-pc-windows-gnu`, both
  `rust-mingw` and `crt2.o`/`dllcrt2.o` come from Rust 1.99 (the last
  release with working 32-bit `rust-mingw` and `crt2.o`), and rustup's
  `rsbegin.o` and `rsend.o` are patched so DWARF panic unwinding works under
  `rust-lld`. The sysroot copies rust-mingw's `libpthread.a` to MSYS2's name,
  `libwinpthread.a`, because lld's MinGW driver reads no linker scripts.
- **`windows-gnullvm`**: links UCRT and `libunwind` like `llvm-mingw`.
  Rust publishes no `rust-mingw` for `i686-pc-windows-gnullvm`, so this target
  takes only i686 archives and `crt2.o`/`dllcrt2.o` from a SHA-256-pinned
  LLVM-MinGW UCRT release. The startup objects must match `libmingw32.a`'s
  private symbols. These archives keep their original import pointers: a
  synthetic `__imp___fpreset` would redirect the startup wrapper to itself.
  Host tools, DLL runtimes and LLVM-MinGW's libc++ are skipped. When
  a link names a Windows DLL import library absent from `rust-mingw`,
  `cross_sysroot::mingw_import_lib` generates `lib<name>.a` on demand with
  `rust-lld -flavor link /lib /def:` from the preprocessed mingw-w64 `.def`
  files in the `windows` header pack part. An empty `libuuid.a` satisfies
  CMake's default `-luuid`.

For both MinGW targets, `-ldxguid` needs GUID data rather than DLL imports.
If no library is available, clang builds `libdxguid.a` on demand by defining
`INITGUID` before including the DirectX headers.

### Windows MSVC (`windows-msvc`)

[`crates/cross-sysroot/src/msvc_sdk.rs`](crates/cross-sysroot/src/msvc_sdk.rs)
implements `cargo portable fetch-msvc-sdk` the way `xwin` does, in about 600
lines and with no external tools. It reads Visual Studio's release channel
(`aka.ms/vs/18/stable/channel`) and package manifest, then downloads, per
architecture, the Visual C++ runtime headers and libraries (`Desktop` and
`Store` VSIX packages, which are zip archives) and the Windows SDK and
Universal CRT MSI installers. `msi` reads each installer's `Directory`,
`Component`, `File`, and `Media` tables to map files to cabinets, so only the
cabinets holding wanted files are fetched. Cabinets are MSZIP, and every
folder is inflated once, front to back, with `miniz_oxide` (the `cab` crate
restarts a folder for every file, which takes minutes for the SDK's 1,600
headers). Every payload is checked against the manifest's SHA-256. Debug
runtime libraries and C++/WinRT headers are skipped. Libraries are written
lowercase, with hard links for the `Kernel32.lib` and `KERNEL32.lib`
spellings objects name. The result uses `xwin splat`'s layout under
`cache/msvc-sdk/<crt>_<sdk>-<arch>`. After preparing all requested architectures,
the fetch command atomically replaces `cache/msvc-sdk/current` so builds read
either the previous or the new version pair. `CARGO_PORTABLE_MSVC_SDK` overrides it.

When the downloaded catalog differs from the channel's SHA-256,
[`msvc_sdk/signature.rs`](crates/cross-sysroot/src/msvc_sdk/signature.rs)
verifies both signed documents and requires matching Visual Studio 18 release
identities. The signed digest covers the original bytes through the comma
before the final `signature` field. The RSA signature covers the formatted
`signInfo` and `keyInfo` contents. The verifier pins Microsoft Root CA 2011
and requires a currently valid Microsoft Corporation code signing certificate.
It does not use countersignatures to extend validity or check revocation online.
This fallback never applies to VSIX, MSI, or cabinet payloads.

`prepare` checks MSVC targets before warming any sysroots. Only online
`prepare` with explicit `CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true` and no
SDK override can fetch a missing SDK. It fetches all requested MSVC
architectures together because `current` selects one version pair for all.

- `arm64ec-pc-windows-msvc` shares the `aarch64` SDK cache and requires
  hybrid libraries. `discovery/msvc.rs` warns when `ucrt.lib` has native
  ARM64 imports but no EC or x64 imports. It also reports a missing manifest
  tool as optional for MSVC builds. Clang still targets
  ARM64EC, and `/machine:arm64ec` distinguishes EC links from ARM64X.
  The COFF archive index omits weak anti-dependencies in standard and BigObj
  members so fallback thunks don't hide CRT imports. Archive rewrites discard
  the previous EC index. Audit reads `CHPEMetadataPointer` in AMD64 images
  using the load configuration's own size, even with a legacy directory size.
- `CC_<t>` and `CXX_<t>` both name the `clang-cl` wrapper. It runs the
  configured clang with `--driver-mode=cl` so cc-rs, CMake and build scripts
  agree on the compiler frontend. The explicit `cargo portable cc` and
  `cargo portable c++` commands keep their GNU-style interface.
- Compiles use `--target=<arch>-pc-windows-msvc`, the SDK's five include
  directories as `-internal-isystem`, and on non-Windows hosts a cached
  case-insensitive VFS overlay over them. The wrappers default to Rust's
  `/MD` (or `/MT` under `+crt-static`). C++ uses Microsoft's
  STL, so no `libc++` is built and `CXXSTDLIB_<t>` is not set.
- `CARGO_TARGET_<T>_LINKER` is the `lld-link` wrapper. rustc passes it
  link.exe-style arguments; by default it runs `rust-lld -flavor link` with them plus
  `/Brepro`, `/ignore:4099`, and the SDK's `/libpath:`s. On non-Windows hosts
  a separate VFS overlay makes SDK library names case-insensitive, too.
  CMake calls the same linker directly. GNU-style link lines such as
  `cc x.c -o x.exe` go through `cc` and are translated
  to `lld-link` options, with `msvcrt` (or `libcmt`) and `oldnames` as
  default libraries. Response files use Windows quoting.
- Both drivers accept `-fuse-ld=mold` for `x86_64-pc-windows-msvc`.
  `cc/msvc/response.rs` extracts linker selectors from rustc's UTF-16
  response files without applying GNU escaping to Windows paths.
  `link/mold.rs` probes `mold-link --version` for the link.exe driver.
  It searches libraries case-insensitively, so only LLD gets the library
  overlay and `-flavor link`. The compiler still uses its header overlay.
  For `/manifestinput`, the driver exposes a versioned `llvm-mt` under
  its unversioned name on the mold child process's `PATH`.
- `ar` writes COFF archives and also accepts cc-rs's `lib.exe`-style
  `-out:<lib> <objects>` form, which cc-rs uses for every MSVC archiver not
  named `llvm-ar`.
- Build commands always export `CMAKE_TOOLCHAIN_FILE_<t>` and
  `CMAKE_GENERATOR_<t>=Ninja` for MSVC targets: cmake-rs otherwise looks for
  Visual Studio, and CMake's Windows-clang support needs the toolchain file's
  `CMAKE_RC_COMPILER` and `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreadedDLL`.

### Fortanix SGX

`cargo portable build --target x86_64-fortanix-unknown-sgx` prepares the
selected compiler's standard library and leaves linking to rustc's `rust-lld`.
This CLI-only route bypasses `Setup`: the Rust target supplies the enclave
runtime and linker options, and there is no C sysroot or driver mapping.
The build stops at the ELF file, before SGXS conversion and signing.

### Freestanding WebAssembly

The CLI routes `wasm32-unknown-unknown` and `wasm32v1-none` to
[`commands/wasm.rs`](crates/cargo-portable/src/commands/wasm.rs) before native
target expansion. It prepares the selected compiler's rustup packages and
passes the triples to Cargo, preserving rustc's linker and feature defaults.
`wasm32v1-none` ships `core` and `alloc` without `std`. Neither target has a
`Libc` mapping, C wrappers, WASI imports supplied by cargo-portable or an
Emscripten SDK. Build them separately from targets that need wrappers.

### WASI

`wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, and `wasm32-wasip1-threads` get `cc`, `c++`,
`ar`, `ranlib`, and `wasm-ld` wrappers using wasi-libc's headers from the
`wasi` header pack part. `CARGO_TARGET_WASM32_WASIP*_LINKER` points to the
`wasm-ld` wrapper in [`crates/cargo-portable/src/cc/wasi.rs`](crates/cargo-portable/src/cc/wasi.rs).

- Pure-Rust and C-only links pass straight through to `rust-lld -flavor wasm`
  (or sibling `wasm-component-ld` on WASIp2 and WASIp3) without invoking clang.
- When the link line references `-lc++` or `-lc++abi`, the wrapper builds
  `libc++` and `libc++abi` once with `-fno-exceptions` (single-threaded on
  `wasm32-wasip1`, `wasm32-wasip2`, and `wasm32-wasip3`, POSIX threads enabled on
  `wasm32-wasip1-threads`) and prepends `-L <libcxx_dir>`.
- Standalone `cc` and `c++` links use the same component linker for WASIp2 and WASIp3
  commands and `rust-lld -flavor wasm` otherwise. They use rustup's
  `self-contained/crt1-command.o` and `libc.a` (plus `--import-memory`,
  `--export-memory`, `--shared-memory`, and `--max-memory=1073741824` on
  `wasm32-wasip1-threads`).
- WASIp3 requires objects built for cooperative threading (Clang 23 works).
  rustc passes `--cooperative-threading` itself. Standalone links add it for
  final commands only, leaving relocatable objects as core Wasm.

## Profile runtime

rustc links the `profiler_builtins` crate for `-C profile-generate` and
`-C instrument-coverage`, and rustup's std lacks it wherever Rust's dist
image builds without `--enable-profiler` (rust-lang/rust#79556).
[`crates/cross-sysroot/src/profiler.rs`](crates/cross-sysroot/src/profiler.rs)
compiles LLVM's profile runtime from
[`crates/cross-sysroot/src/rt/profile`](crates/cross-sysroot/src/rt/profile)
with the target's header flags and the defines of rust-src's
`library/profiler_builtins/build.rs`, archives it, and builds that crate's
`#![no_core]` `lib.rs` with the selected `rustc` (`RUSTC_BOOTSTRAP=1` for
its features), bundling the archive. The crate needs no other Rust library,
so one build serves the prebuilt and the source-built std alike. It is cached
by target spec, since the glibc headers differ by version, and by the
`rustc -vV` output.

The shared resolver adds `-Lall=<dir>` when the target's effective
rustflags (or the global ones in a multi-target build) request either
option and the target's library directory has no `libprofiler_builtins-*`,
so a later rustup std that ships one wins. Multi-target builds pass per-target
profiler paths as Cargo configuration arrays to preserve spaces and include
any build flags the target setting would mask. `cargo portable env` exports
profiler paths for the flags set when it runs. Only Linux, FreeBSD, NetBSD, illumos and
Solaris are ported: they bound the profile sections with `__start_` and
`__stop_` symbols, as `InstrProfilingPlatformLinux.c` expects. The raw
profile layout must match the counters rustc's LLVM emits, so a rustc whose
LLVM major differs from the vendored sources' gets an error instead of a
runtime.

On `powerpc-unknown-linux-gnu`, rustup's runtime uses BSS-PLT calls that
crash in a PIE linked with rust-lld's secure PLT. The replacement is built
before cargo runs, since rustc reports anything the linker prints as a
`linker_messages` warning. When the linker wrapper sees the installed runtime
in a position-independent link, it passes `--remap-inputs` to rust-lld. The glob
matches the hashed filename even when LTO copies it into a temporary
directory. Checks and non-PIE executables keep the installed runtime.

## Header pack, libc++, and caching

[`scripts/build-header-pack.py`](scripts/build-header-pack.py) builds split
`.tar.xz` parts (`linux`, `darwin`, `windows`, `wasi`, `freebsd`, `netbsd`,
`openbsd`, `libcxx`, and `libcxx18`) from pinned Zig releases without executing `zig`,
verifying each upstream Zig tarball and `libcxx.zig` against
`UPSTREAM_SHA256`. [`scripts/sources.py`](scripts/sources.py) holds the verified
downloads, `data.rs` pins and archive writer that the pack builders, stub
generators and CABI generators share.
The `illumos` part comes from the separately pinned illumos sysroot.
The `illumos-arm64` part has its own source archive and CDDL license.
Each part is published on GitHub Releases (`data-YYYYMMDD`) and checked against
the sha256 pins in
[`crates/cross-sysroot/src/data.rs`](crates/cross-sysroot/src/data.rs).
Pull requests build and verify the pack on Ubuntu 24.04 before running workspace
tests and packaging binaries. The Release workflow stages the PR's Linux and
Darwin tarballs with `scripts/download-headers.py` and uses the local libc++
sources for the cold C++ smoke test. Tag builds still fetch published assets,
so publish the pack before merging a change to its pins. Both paths verify the
Linux and Darwin hashes before compiling with `embedded-headers`. Neither
archive is in the source crates. On first use, each embedded pack unpacks into
the same cache entry as a verified download. Explicit local data and mirror
settings take precedence. Other parts still download on demand.
For local `CARGO_PORTABLE_DATA` tarballs the cache records the extraction
directory name by file identity so warm compiles skip reading the compressed bytes.
Extraction still uses the content digest, so a matching local tarball can
warm the download cache for offline builds.
Pack and musl source downloads allow 30 seconds each for DNS and connection
setup and 60 seconds per read or write, with no total transfer deadline.
`CARGO_PORTABLE_DATA_URL` accepts one or more comma-separated mirror base
URLs. `download::fetch_any_verified` tries them in order and verifies every
download against the pinned SHA-256, rejecting a mirror on checksum mismatch
and falling back to the next URL unless `CARGO_PORTABLE_DATA_UNVERIFIED=1` is
set for custom packs. Because `liblzma` output can vary across OS versions,
the pinned hashes are built and verified in CI on `ubuntu-24.04` via
[`scripts/check-header-pack.sh`](scripts/check-header-pack.sh).
[`.github/workflows/zig-update.yml`](.github/workflows/zig-update.yml) runs
[`scripts/check-zig-update.py`](scripts/check-zig-update.py) weekly on
`ubuntu-24.04` to detect new Zig releases, refresh upstream hashes and
vendored ABI data, verify the rebuilt pack, and open an update PR.

For C++, [`crates/cross-sysroot/src/libcxx.rs`](crates/cross-sysroot/src/libcxx.rs)
compiles `libc++` and `libc++abi` in parallel with the active clang. Clang
16–19 and Apple clang 15–16 use `libcxx18` from Zig 0.13.0, built as C++20.
Newer compilers use `libcxx`, built as C++23. Both user code and the runtime
use the same pack's headers and configuration. The archive cache separates
the two variants by part name, target, pack version, and clang version.

Every cache entry in [`crates/cross-sysroot/src/cache.rs`](crates/cross-sysroot/src/cache.rs)
is built in a temporary directory under a file lock and renamed into place.
[`crates/cross-sysroot/build.rs`](crates/cross-sysroot/build.rs) hashes
`crates/cross-sysroot/src` into `CROSS_SYSROOT_SRC_HASH` so generator
changes never reuse stale cached sysroots. It skips `tests/` directories
under `src` so editing test modules and fixtures does not invalidate cached sysroots.
Cache management includes `rust-std`, `musl-runtime` and `sources` entries
with matching ownership receipts. MinGW and musl keys include the Rust commit
date when available. Musl separates rustup and source-built standard libraries.

[`cache/prune.rs`](crates/cross-sysroot/src/cache/prune.rs) recognizes a single
`VERSION` pair in generator-keyed namespaces and older dated `data` parts.
It keeps newer releases and opaque keys. `Entry::try_prune` takes the sibling
publication lock without waiting and rechecks the receipt before measuring or
deleting the tree. Readers take no lock on cache hits, so run maintenance
between builds, especially when sharing the root across versions.

## CABI v2 snapshot format

`scripts/update-cabi.py` selects a source module in `scripts/cabi/`. Each
module reads pinned inputs and returns snapshots to the shared encoder
in `codec.py`. Repeat `--mirror` to try alternate roots in order.
Pass `--check` to regenerate in memory and compare the unpacked header and
inflated body bytes across zlib implementations without replacing the
checked-in snapshots. The encoder writes a separate database for each of
`linux-gnu`, `hurd-gnu`, `freebsd`, `netbsd`, `openbsd`, `illumos`, and
`haiku`. The sysroot cache key hashes the selected database. Family-specific
code owns target aliases, release selection and stub policy. The codec answers
exact lookups only.

- The uncompressed header (at most 64 KiB) contains `CABI`, byte `2`, the
  header payload byte length, the family, sorted target keys, sorted numeric
  release triples, and a target-major support bitmap. This lets callers reject
  unsupported pairs without inflating the database. Each target starts a new
  row of `ceil(releases / 8)` bytes, starting with release zero in the low bit.
  Unused bits are zero.
- One zlib stream holds the [CABI v2 body](docs/reference/cabi.md). The
  encoder sorts coverage masks by target presence and logical bytes, then
  writes all rows for each target together. Each library lists its SONAMEs
  and symbol names. A global dictionary stores distinct variant chains in
  encoded byte order. One chain ID per name completes the body.
- `cabi/body.rs` transposes coverage back to contiguous masks, decodes each
  chain once and checks every assignment against its library. The minimum
  definition of a storage group covers every member with the same kind and
  size. Every covered cell needs a second member before family filtering.
  `cabi/asm.rs` allocates storage for the first surviving member of each ID.
- Builders use `stub_<library>` for Rust crate names and temporary objects
  so parallel jobs cannot overwrite startup or unwinder files. The generator
  and builders restrict library keys to ASCII identifiers without `.` or `$`.
  FreeBSD filters private definitions before checking assembler tokens.

`python3 -I scripts/tests/test_cabi.py` checks the encoder against the shared
fixtures, comparing inflated bytes across zlib versions. Regenerate them only
for deliberate contract changes with `--write-fixture`, then run
`cargo test --locked -p cross-sysroot cabi` to check Rust selection and
malformed input handling.

### GNU libc and Hurd

`python3 -I scripts/update-cabi.py gnu` generates `data/linux-gnu.cabi`
and `data/hurd-gnu.cabi` from the release tarballs in `scripts/cabi/glibc.sha256`.
Pass `--mirror file:///path/to/glibc` to use a local copy. The Linux matrix
covers the 21 ABI keys used by `gnu_arch.rs` from glibc 2.17 through 2.44,
subject to the Rust floors. More restrictive aliases still need their own
floor checks. Each release supplies its own lists, including the pre-2.23
grouped format and the older `ports/` tree. This preserves library moves
such as `pthread_sigmask` moving from libpthread to libc in 2.32. The first
PowerPC64 ELFv2 lists appeared in 2.19, so the 2.17 and 2.18 cells are
inferred by filtering those lists to the requested symbol version.

GNU `.abilist` files give names, versions, types and object sizes. They do
not identify weak bindings or defaults. The generator normally marks the
newest numeric label per library and name as default. On Linux,
`scripts/cabi/compat.py` clears defaults for
aliases glibc keeps only for old binaries. It reads the pinned SunRPC version
map and string inline definitions and scopes the other exceptions by library,
release and ABI. Use the first release with a compatibility-only definition,
not the symbol's original version label or a distribution backport. For
example, `cfree@GLIBC_2.2.5` on x86-64 stops accepting unversioned references
in 2.26. Before 2.32, treat optional obsolete SunRPC exports as available
when upstream still allowed them.

`scripts/cabi/bindings.py` restores known weak Linux definitions after
default selection. Check the public definition in the pinned source, including
architecture overrides, hidden aliases and version macros. For example, from
2.26 `libc_hidden_def` makes `read` strong while `write` stays weak.
Keep rules scoped to the defining library: `dlvsym` is weak in libdl but
strong in libc after the 2.34 merge. For long double, check the symbol's
first version against the port's `LONG_DOUBLE_COMPAT_VERSION` and check
for a port-specific implementation. On s390x, for example, `acoshl` has
a versioned strong default while the newer `canonicalizel` is weak.
On powerpc64le the first version of `acoshl` is 2.17, so the same alias
macro selects a weak definition. The IBM `asinhl` implementation calls
`long_double_symbol` directly and stays strong. Check compatibility versions
separately: s390x `expl@GLIBC_2.2` uses a weak intermediate alias while
`expl@@GLIBC_2.4` stays strong. Unknown bindings stay strong.

Check included headers too. In libc, `libc-lockP.h` weakens the public
`pthread_setcancelstate` through 2.22. In 2.23 it weakens the internal name
instead. On x86-64 in 2.43 and 2.44, `stackinfo.h` pulls in `link.h` while
`pthread_atfork_compat.c` renames `__pthread_atfork` to `__dyn_pthread_atfork`.
The weak pragma reaches the compatibility symbol without making it a default.

Port overrides matter even at the same word size. SPARC32 keeps the default
`__sqrtl_finite` in `e_sqrtl.c`. PowerPC32 retains the `libgcc-compat.S`
helpers and `_mcount` only for old binaries, and versions `makecontext` and
`chown` directly. Its `lchown` stops being weak in 2.21. MIPS N64 uses
separate `stat64` implementations for `globfree64` from 2.27 and for `ftw64`
and `fts64_*` through 2.43. In 2.44 the tree walkers use weak aliases based
on matching file offset types instead. N64 versions `posix_fadvise64` directly.

For release boundaries, build the shared `.os` objects with the port's
glibc Makefiles and inspect the versioned aliases, not just the C names.
For example, PowerPC32 and SPARC32 both have weak `isinfl@GLIBC_2.0`,
but at `GLIBC_2.4` PowerPC32 weakens `__isinfl` and SPARC32 weakens `isinfl`.
On both ports the old `expl` and `vasprintf` versions become weak in 2.29,
while the old `strtold_l` becomes strong in 2.43. On MIPS N64 the floating-point
environment aliases become weak in 2.21 even though their label is `GLIBC_2.2`.

GNU and BSD stubs give co-located data aliases such as `environ` (`__environ`),
`sys_errlist` (`_sys_errlist`), `sys_nerr` (`_sys_nerr`), and NetBSD's `tzname`
(`_tzname`) and `_C_ctype_` (`_C_compat_bsdctype`) the same address as their
canonical definitions so linkers copy both names when a non-PIC executable uses
the variable. BSD extraction groups ordinary section definitions by section,
address, kind and positive size. GNU ABI lists lack addresses, so `gnu.py`
matches explicit pairs by version (`sys_nerr` / `_sys_nerr`) or a unique
same-kind, same-size candidate (`signgam` / `__signgam`). Ambiguous mappings
fail generation. Each stub DSO emits a version script
containing only the version labels its own exports define. ELF stubs align
8-byte objects to 8 bytes even on 32-bit targets and objects of at least 16
bytes to 16 bytes because linkers infer copy alignment from the stub. On
x86-64, `tzset` can write the two `__tzname` pointers with a single instruction
requiring that alignment.

On Linux and Hurd, `pthread_atfork` stays compatibility-only so new links
use the DSO-aware nonshared wrapper. On Linux, 32-bit file I/O names such as
`open64` keep their `GLIBC_2.1` defaults when libpthread's `GLIBC_2.2`
aliases join libc. On s390x, glibc 2.20 reverted the 2.19 jump buffer
change, so libc again defaults to `GLIBC_2.2` for the affected jump and
context functions and `GLIBC_2.11` for `__longjmp_chk`. From 2.22, libpthread's
`longjmp` and `siglongjmp` are compatibility-only except on PowerPC, where
`pt-longjmp.c` still defines the VMX-aware defaults.
Skip absolute markers, GCC unwinder and legacy Hurd CThreads
entries. From 2.34 the Linux snapshots omit libpthread, libdl, librt and
libutil, which the stub builder supplies as empty archives.

`uv run scripts/check-glibc-abi.py STUB_DIR RUNTIME_LIB_DIR` compares the
generated Linux DSOs with the same architecture and release of glibc.
Point both directories at the files named by their sonames. The comparison
covers numeric `GLIBC_*` definitions, treating IFUNCs as functions, and checks
co-located data alias storage (`alias`). It exits 1 on differences and
`--verbose` lists the affected symbols. `compat-only` means the stub makes a
symbol available to new links while the runtime provides it only for old
binaries. `default` flags a mismatch when the runtime has a default version.
`--verbose` marks known binding differences with `[known: …]`. These still
count as differences and still cause exit 1.

`scripts/cabi/glibc_comparison.py` records 87 CentOS 7 backports (17 libc
exports on each of five ports plus `pthread_once` in both x86 libpthread
builds) and three Debian ARMv7 assembly choices (`stpcpy` in 2.31 and 2.41,
`ffs` in 2.31). A note requires the exact runtime GNU build ID and a strong
stub paired with an otherwise identical weak export, including symbol version,
default status, kind and size. Recheck the source before adding a new build.

The `glibc-abi` CI job runs `uv run scripts/check-glibc-abi.py --pinned
target/debug/cargo-portable` after `cargo build --locked`. Use the job's
nightly toolchain, targets, `rust-src` and SPARC linker on Linux. Each row of
`scripts/cabi/glibc-runtimes.sha256` gives the target and release, package
library directory, loader relative to it, package SHA-256 and immutable URL.
Debian Snapshot file IDs locate packages; SHA-256 verifies every download and
cache hit before extraction. The job never installs or runs the libraries.

Pinned mode checks the complete DSO set for each release. It requires the
exact differences in `scripts/cabi/glibc_references.py`: the 90 bindings above,
50 CentOS resolver defaults and three CentOS symbol-presence differences.
New, changed and disappearing differences all fail CI. When updating pins,
review `--verbose` output against the distribution and upstream sources before
changing the expectations. Never regenerate them from the stubs under test.

Hurd uses the exact glibc pin and architectures from `build-hurd-pack.py`.
It retains HTL libpthread and librt and reads the four checked-in MiG
inventories in `scripts/cabi/` generated by that script. Refresh them first when changing
Hurd sources. Machrules emits the public RPC as a weak alias of `__call`;
the routine tables are unversioned objects with target-specific sizes.

### FreeBSD release sets

`uv run scripts/update-cabi.py freebsd` generates `data/freebsd.cabi`
from `https://archive.freebsd.org/old-releases` or a `--mirror` with the
same layout. `scripts/cabi/freebsd.sha256` pins `base.txz` and `lib32.txz` from
the release manifests and ARM `GENERICSD.img.xz` from the image checksums.
The generator reads UFS through pytsk3 without mounting or executing the
image. Allow 5 GiB of temporary disk space for one expanded image.

The 14.0 and 15.0 snapshots use the armv7 hard-float image for the existing
shared ARM key, not a separately verified ARMv6 build. In 15.0 the i386 and
32-bit PowerPC libraries come from amd64 and powerpc64 `lib32` respectively,
with `ld-elf32.so.1` from the parent base set. The shared BSD reader keeps
`DT_SONAME` values, ELF version labels (including private ones), compatibility
aliases, default bits, weak bindings, `STV_PROTECTED` visibility, co-located
data aliases and TLS sizes. IFUNCs become link-only functions.
Only libc's `__sys_writev` and `__sys_fsync` are exposed from the private
namespace for snmalloc. The snapshots also supply `libgeom`, `libkvm`,
`libmemstat`, `libprocstat`, `libdevstat` and, from 15.0, `libsys`.

### OpenBSD release sets

`uv run scripts/update-cabi.py openbsd` generates `data/openbsd.cabi`
without Zig or an OpenBSD build. `scripts/cabi/openbsd.sha256` pins the `base`
sets for all seven supported ports at 7.8, 7.9 and 8.0. To add a release,
take the `baseNN.tgz` digest from each port's official `SHA256` file and
add its path relative to `https://cdn.openbsd.org/pub/OpenBSD/`. The full
download is about 6 GiB. `--mirror file:///path/to/OpenBSD` uses local sets
with the same layout and checksum checks.

The maintainer script uses pyelftools to read defined dynamic exports from
libc, libm, libpthread, libutil, libexecinfo and ld.so. It skips linker
boundaries and treats SPARC64 libc's untyped `_mcount` as a function. Other
untyped exports require review. `cargo test -p cross-sysroot openbsd_cabi`
checks the 7.8 through 8.0 libc and libutil changes without downloading sets.

### NetBSD release sets

`uv run scripts/update-cabi.py netbsd` generates `data/netbsd.cabi`
from 10.1 (NetBSD archive) and 11.0 and 11.1 (NetBSD CDN). Verify new
sets against `binary/sets/SHA512` before recording their SHA256 digests
and `NetBSD-X.Y/` paths in `scripts/cabi/netbsd.sha256`. A local `--mirror`
can serve all three release directories. All three BSD generators use
`scripts/cabi/bsd.py` for archive handling and dynamic ELF symbol selection.

NetBSD keeps ARMv6 and ARMv7 separate because only ARMv6 exports
`__cpu_simple_lock`. Both x86-32 Rust targets use the i386 set. RISC-V
starts at 11.0. For `mipsel`, use the O32 soft-float libraries and loader
from `evbmips-mips64el` (`base.tgz` in 10.1, `base32.tgz` in 11.x).
The native `evbmips-mipsel` set uses hard float. Its 15 additional atomic
helpers from Zig's table are absent from the soft-float libc and must not
be assumed available there. `cargo test -p cross-sysroot netbsd_cabi`
checks the snapshot matrix offline.

## Maintaining data and upstream risks

- **Refreshing Darwin metadata**: run `scripts/update-data.py <zig version>`,
  which validates the Zig tarball against `UPSTREAM_SHA256` and copies
  `libSystem.tbd` and `SDKSettings.json`. ABI snapshots update independently.
- **Upstream Rust changes to watch**:
  - `rust-lang/rust#163942`: moving mingw CRT objects into `rust-mingw`.
  - `rust-lang/compiler-team#993`: switching `windows-gnu` from msvcrt to UCRT.
  - `rust-lang/libc#5507`: 64-bit `time_t` default on 32-bit Linux targets below glibc 2.34.
  - `rust-lang/rust#149175`: `self-contained` directory layout reorganization.

## Testing

[`scripts/ci-test.sh`](scripts/ci-test.sh) builds and runs the fixtures in
`tests/fixtures` and `tests/corpus`. Each binary it runs must exit 0 and print
the output listed in [`scripts/ci/run-fixture.sh`](scripts/ci/run-fixture.sh),
which `scripts/ci/bsd-run.sh` shares:

- `hello`: pure Rust built with no C toolchain on `PATH`.
- `rustlib`: `linkme` and `inventory` registries, a `cdylib` loaded via
  Python `ctypes`, and a `cargo test` binary, plus a freshness check proving
  host artifacts do not rebuild across target switches.
- `ctest`: `ring` and bundled SQLite through `cc-rs`.
- `cpptest`: C++ with `libc++`, exceptions, threads/TLS, and a host-C build
  dependency (`hostc`).
- `cdriver`: one-step `c++` compilation (including `#include <Windows.h>` on
  MinGW to exercise the case-insensitive VFS overlay) and CMake with
  `env --cmake` (including a `find_path(stdio.h)` check against host leaks).
- `bindgen`: automatic glibc flags and explicit `env --bindgen` elsewhere,
  checking that C and Rust agree on a libc-dependent type size, pointer
  width, and parsing `<Windows.h>` under `libclang` on Windows targets.
- `sysdeps`: `libz-ng-sys` (CMake) and `tikv-jemalloc-sys` (autoconf).
- `wasic`: C via `cc-rs`, one-step `cc`, and one-step `c++` (`wasicpp`) for
  `wasm32-wasip1` and `wasm32-wasip2`, run under Wasmtime in Linux CI.
- `crates/cargo-portable/tests/binary_format/`: host-independent
  integration tests inspecting built ELF (`PT_INTERP`, `DT_VERNEED`, SHA-1
  `NT_GNU_BUILD_ID`), PE (`TimeDateStamp == 0`, `<Windows.h>` VFS overlay),
  and Mach-O (`LC_BUILD_VERSION` or `LC_VERSION_MIN_MACOSX`) headers directly
  with `object`.
- `tests/corpus`: nightly real-world `-sys` crate suite (`aws-lc-rs`,
  `openssl-sys` vendored, `zstd-sys`, `bzip2-sys`, `libgit2-sys`, and
  glibc ABI probes), run by
  [`.github/workflows/nightly.yml`](.github/workflows/nightly.yml) across
  glibc, musl (including `i686-unknown-linux-musl`), macOS, and FreeBSD
  alongside the extended Linux C/C++ architecture matrix (`powerpc`,
  `powerpc64le`, `s390x`, `riscv64gc`, `loongarch64`, `armv5te`). The probes
  build for glibc 2.17, 2.33, and 2.34, and `ci-test.sh run` checks that each
  binary binds the symbol versions its glibc introduced: `__xstat` before 2.33
  and `stat@GLIBC_2.33` after, `pthread_create`/`dlsym`/`timer_create@GLIBC_2.34`
  with no `libpthread`/`libdl`/`librt`, and on 32-bit targets from 2.34
  `_TIME_BITS=64` (`__stat64_time64`, `__clock_gettime64`, `__fcntl_time64`).
- `ci-test.sh pgo`: the `hello` fixture built with `-C profile-generate` for
  targets whose rustup std lacks `profiler_builtins`. On Linux it runs under
  `qemu-user`, its profile goes through `llvm-profdata merge`, and the
  `-C profile-use` rebuild must not warn under `-pgo-warn-missing-function`.
  `scripts/ci/bsd-run.sh` checks that the BSD, illumos and Solaris builds write
  a profile.
- MinGW startup objects: `ci-test.sh build` checks that the `crt2.o` and
  `dllcrt2.o` each windows-gnu(llvm) link uses, the prepared sysroot's copy
  (i686) or rust-std's `self-contained` one, are COFF objects for the
  target's machine.
- A non-blocking nightly job builds and runs a few fixtures with nightly
  Rust, as early warning for link-line and rust-std layout changes.

PR CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) cross-builds
on Linux, macOS, Windows, `linux-zig`, and `windows-zig`, and runs every
host's binaries on Linux (`qemu-user` with CentOS 7's `ld-2.17.so` for
glibc 2.17), macOS (native + Rosetta), Windows (native + 32-bit Python for
i686 `cdylib`), and FreeBSD, NetBSD, OmniOS and Solaris 11.4 QEMU VMs
(`scripts/ci/bsd-run.sh`).
Before running a glibc binary, the Linux run job checks it with
`cargo portable audit --target <target>`, so a binary built for the wrong
architecture or needing a newer glibc than its target fails. It uses the
Linux build job's `cargo-portable`, or builds one when that job failed.
