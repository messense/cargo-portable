# Architecture

This document explains how `cargo-portable` and `cross-sysroot` work internally, how each target family builds without external cross toolchains, and how ABI snapshots, header packs, caches, and tests are maintained.

## Workspace layout

The Cargo workspace contains two crates, while `tests/fixtures/` and `tests/corpus/` hold standalone Cargo projects excluded from the workspace.

### `crates/cross-sysroot`

[`crates/cross-sysroot`](crates/cross-sysroot) prepares and caches target sysroots, discovers or unpacks Clang, manages header packs, and builds target runtime archives. Its library code emits no CLI output or exit codes.

| Module | Responsibility |
| --- | --- |
| [`target.rs`](crates/cross-sysroot/src/target.rs), [`gnu_arch.rs`](crates/cross-sysroot/src/gnu_arch.rs) | Target triple parsing, release suffixes, default linker selection, header pack part and capability helpers, and vendor triple mapping. |
| [`toolchain.rs`](crates/cross-sysroot/src/toolchain.rs), [`toolchain/`](crates/cross-sysroot/src/toolchain) | Host `rustc` and `rust-lld` probing, child process execution (`toolchain/process.rs`), `rustup` target and channel manifest helpers (`toolchain/rust_std.rs`), and nightly `build-std`. |
| [`cache.rs`](crates/cross-sysroot/src/cache.rs), [`cache/prune.rs`](crates/cross-sysroot/src/cache/prune.rs) | Lock-guarded atomic cache entries, typed cache namespaces and prune policies, metadata lookups, and obsolete entry pruning. |
| [`data.rs`](crates/cross-sysroot/src/data.rs), [`digest.rs`](crates/cross-sysroot/src/digest.rs), [`download.rs`](crates/cross-sysroot/src/download.rs) | Pinned header pack extraction, private SHA-256 helpers re-exported through `data`, verified downloads, and mirror fallback. |
| [`cabi.rs`](crates/cross-sysroot/src/cabi.rs), [`cabi/body.rs`](crates/cross-sysroot/src/cabi/body.rs), [`cabi/asm.rs`](crates/cross-sysroot/src/cabi/asm.rs), [`elf.rs`](crates/cross-sysroot/src/elf.rs), [`parallel.rs`](crates/cross-sysroot/src/parallel.rs) | Private CABI v2 reader, ELF stub assembly and version script emission, `elf::Workspace` and linker-script helpers, and bounded order-preserving parallel builders. |
| [`clang.rs`](crates/cross-sysroot/src/clang.rs), [`clang/`](crates/cross-sysroot/src/clang) | Clang and Zig discovery (`ClangFlavor` / `ClangVersion`), embedded Clang extraction, compile flags, and case-insensitive VFS overlays. |
| [`compiler_rt.rs`](crates/cross-sysroot/src/compiler_rt.rs), [`libcxx.rs`](crates/cross-sysroot/src/libcxx.rs), [`profiler.rs`](crates/cross-sysroot/src/profiler.rs), [`unwind.rs`](crates/cross-sysroot/src/unwind.rs), [`rt/`](crates/cross-sysroot/src/rt) | Parallel supplemental compiler-rt builtins, `libc++` and `libc++abi` builds, `profiler_builtins`, static `libunwind`, and fallback runtime archives. |
| [`glibc.rs`](crates/cross-sysroot/src/glibc.rs), [`musl.rs`](crates/cross-sysroot/src/musl.rs), [`ohos.rs`](crates/cross-sysroot/src/ohos.rs), [`android.rs`](crates/cross-sysroot/src/android.rs), [`bsd.rs`](crates/cross-sysroot/src/bsd.rs), [`bsd/`](crates/cross-sysroot/src/bsd), [`haiku.rs`](crates/cross-sysroot/src/haiku.rs), [`solarish.rs`](crates/cross-sysroot/src/solarish.rs), [`darwin.rs`](crates/cross-sysroot/src/darwin.rs), [`mingw.rs`](crates/cross-sysroot/src/mingw.rs), [`mingw/dist.rs`](crates/cross-sysroot/src/mingw/dist.rs) | Per-family sysroot generation, MinGW archive downloads, and SDK resolution. |
| [`macos_sdk.rs`](crates/cross-sysroot/src/macos_sdk.rs), [`macos_sdk/`](crates/cross-sysroot/src/macos_sdk), [`msvc_sdk.rs`](crates/cross-sysroot/src/msvc_sdk.rs), [`msvc_sdk/`](crates/cross-sysroot/src/msvc_sdk) | Pure-Rust Apple (`catalog`, `xar`, `pbzx`, `cpio`, `xml`) and Microsoft (`catalog`, `vsix`, `msi`, `cab`, `signature`) SDK downloaders and unpackers. |
| [`ar.rs`](crates/cross-sysroot/src/ar.rs), [`stub_libs.rs`](crates/cross-sysroot/src/stub_libs.rs), [`env_vars.rs`](crates/cross-sysroot/src/env_vars.rs) | Archive writing, empty stub archive generation, and centralized environment variable names. |

### `crates/cargo-portable`

[`crates/cargo-portable`](crates/cargo-portable) provides the library API, the `cargo portable` CLI, and the multi-call wrapper binary dispatched by `argv[0]`.

| Module | Responsibility |
| --- | --- |
| [`argv0.rs`](crates/cargo-portable/src/argv0.rs), [`cli.rs`](crates/cargo-portable/src/cli.rs), [`cli/`](crates/cargo-portable/src/cli), [`commands.rs`](crates/cargo-portable/src/commands.rs), [`commands/`](crates/cargo-portable/src/commands) | Multi-call `argv[0]` dispatch, CLI option parsing (`options`, `audit`, `cargo`, `parse`), Cargo passthrough, `env`, `prepare`, `cache`, `sdk`, `sysroot`, `audit`, Apple static libraries, and freestanding Wasm routes. |
| [`cli/target.rs`](crates/cargo-portable/src/cli/target.rs), [`apple_targets.rs`](crates/cargo-portable/src/apple_targets.rs) | Shared target recognition and Apple archive target metadata for command parsing, standalone iOS drivers, discovery, and auditing. Commands decide which targets they support. Native expansion handles universal2; Apple deployment validation runs only when a command needs it. |
| [`setup.rs`](crates/cargo-portable/src/setup.rs), [`wrapper.rs`](crates/cargo-portable/src/wrapper.rs), [`cmake.rs`](crates/cargo-portable/src/cmake.rs), [`native_prefix.rs`](crates/cargo-portable/src/native_prefix.rs) | Target expansion, wrapper directory materialization, `toolchain.cmake` generation, and `--native-prefix` content fingerprinting. |
| [`commands/rustflags.rs`](crates/cargo-portable/src/commands/rustflags.rs), [`commands/rustflags/`](crates/cargo-portable/src/commands/rustflags) | Rust linker, sysroot, and profiler flag assembly for Cargo and `env`. |
| [`cc.rs`](crates/cargo-portable/src/cc.rs), [`cc/`](crates/cargo-portable/src/cc), [`libstdcxx.rs`](crates/cargo-portable/src/libstdcxx.rs) | `cc`, `c++`, `clang-cl`, `wasm-ld`, and `lld-link` drivers, standalone mode, and optional GNU `libstdc++` discovery. |
| [`link.rs`](crates/cargo-portable/src/link.rs), [`link/`](crates/cargo-portable/src/link) | Linker selection (`rust-lld`, `mold`, `wild`, GNU `ld`), argument parsing, stub library directories, and per-platform link builders. |
| [`archive.rs`](crates/cargo-portable/src/archive.rs), [`nm.rs`](crates/cargo-portable/src/nm.rs), [`dlltool.rs`](crates/cargo-portable/src/dlltool.rs), [`libtool.rs`](crates/cargo-portable/src/libtool.rs), [`pkg_config.rs`](crates/cargo-portable/src/pkg_config.rs) | Pure-Rust `ar`, `ranlib`, `nm`, MinGW `dlltool`, Linux `libtool` fallback, and `pkg-config` environment scoping and wrapper. |
| [`audit.rs`](crates/cargo-portable/src/audit.rs), [`audit/`](crates/cargo-portable/src/audit) | Static ELF, Mach-O, PE, and Apple archive auditing, recursive `DT_NEEDED` resolution, and audit diffing. |
| [`universal2.rs`](crates/cargo-portable/src/universal2.rs), [`runner.rs`](crates/cargo-portable/src/runner.rs), [`discovery.rs`](crates/cargo-portable/src/discovery.rs), [`discovery/`](crates/cargo-portable/src/discovery), [`self_update.rs`](crates/cargo-portable/src/self_update.rs) | Universal2 Mach-O merging via `fat-macho`, target runners (`qemu`, `wine`, `wasmtime`), target listing and environment discovery (`doctor`), and self-update. |

## Target resolution, wrappers, and environment scoping

### Target parsing and Rust-only routes

`Target::parse` looks for a version suffix after the architecture component so dots inside architectures such as `thumbv8m.main` remain part of the triple. Explicit unsupported targets fail before wrapper setup begins. Without `--target`, Cargo commands pass straight through even when Cargo selects a target from `.cargo/config.toml`.

Freestanding WebAssembly, Fortanix SGX, and Apple static libraries have no native toolchain wrappers in `cargo-portable`:

- `doctor` checks Rust prerequisites without probing native compilers or SDKs.
- `prepare` installs only the Rust standard library for these targets.
- `env`, `sysroot`, `cc`, and `c++` report that these Rust-only builds have no native toolchain.

### Wrapper directory layout and caching

For each target, `Setup::prepare` writes wrappers under `target/cargo-portable/<target>/<key>/`. The key hashes the serialized wrapper config (including Clang's path and version), the driver executable's version, path, size, and modification time, and the content fingerprint of any `--native-prefix` tree computed by [`native_prefix.rs`](crates/cargo-portable/src/native_prefix.rs). Hashing the compiler identity forces `cc-rs` to rebuild native objects even when two compilers share one `libc++` pack. Setup validates the line-based UTF-8 `config` payload before creating any links, rejects values containing CR or LF, and hashes the exact bytes it writes.

[`atomic_file.rs`](crates/cargo-portable/src/atomic_file.rs) publishes `config`, `toolchain.cmake` and `meson-cross.ini` by replacing each changed file from the same directory. Concurrent readers see complete files, and unchanged exports retain their timestamps. On Unix, `config` stays private. CMake and Meson exports respect the umask on creation and retain their mode on replacement.

Each wrapper directory contains the following files and subdirectories:

- Links to the `cargo-portable` executable named `cc`, `c++`, `clang-cl`, `ar`, `ranlib`, `nm`, `wasm-ld`, `lld-link`, and `pkg-config`. Unix prefers symlinks. Windows and Unix filesystems that reject symlinks fall back to hard links and then file copies.
- For cross targets other than MSVC and WASI, a `bin/` subdirectory containing `<triple>-gcc`, `<triple>-cc`, `<triple>-clang`, `<triple>-g++`, `<triple>-c++`, `<triple>-clang++`, `<triple>-ar`, `<triple>-ranlib`, and `<triple>-nm` for Autoconf. Prepending `bin/` to `PATH` routes target-prefixed tools to the pinned sysroot without touching unprefixed host compilers such as `gcc`.
- On Linux and Windows hosts targeting Darwin, `install_name_tool` inside `bin/`. That `argv[0]` selects LLVM's Mach-O editor in the Rust toolchain's `rust-objcopy`, which CMake requires even for static libraries. Windows links or copies `rust-objcopy.exe` directly when available. Linux dispatches through `cargo-portable` so it can prepend the Rust toolchain's `lib/` directory to `LD_LIBRARY_PATH` for `libLLVM`.
- On Linux hosts targeting Darwin, a `darwin-bin/` subdirectory appended last on `PATH` so an installed `xcrun` wins over the fallback for `xcrun --show-sdk-path`, `xcrun --show-sdk-version`, and `xcrun libtool -static`.
- For `*-windows-gnu`, a shared `target/cargo-portable/bin/` directory containing `<arch>-w64-mingw32-dlltool` (`dlltool.exe` on Windows hosts), appended to `PATH` so a binutils `dlltool` on `PATH` takes precedence. [`dlltool.rs`](crates/cargo-portable/src/dlltool.rs) uses `implib` to parse `rustc`'s `.def` file and `ar_archive_writer` to write the import library as `llvm-dlltool` does. `EXPORTAS` imports symbols by exact export name, while a GNU `==` alias can resolve to an ordinal through its target's linker name.
- A `config` file recording the resolved target spec, sysroot path, user `SDKROOT` (if any), `rust_sysroot`, `rust_lld` path, resolved `clang` path, Zig builtins path, and compiler version line.
- A `toolchain.cmake` file emitted by [`cmake.rs`](crates/cargo-portable/src/cmake.rs) for `env --cmake` and MSVC builds.
- With `env --meson`, [`commands/env/meson.rs`](crates/cargo-portable/src/commands/env/meson.rs) writes `meson-cross.ini` and exports `MESON_CROSS_FILE_<t>` in shell and JSON output. The file names the target wrappers and sets Meson's `host_machine` from the Rust target. It clears host `pkg-config` search paths and sets `sys_root` from the wrapper config, or searches only `--native-prefix` without rebasing absolute `.pc` paths.
- Both toolchain files name the target `ranlib` wrapper. Meson sets `strip` only when setup supplied a sibling LLVM tool. A `STRIP` override prevents that automatic selection. CMake discovers strip itself.

The CLI interprets `portable-` links for the above prefixed tools as standalone subcommands. Target-prefixed links in `bin/` with a `../config` use that configuration, even if broken. Otherwise the prefix supplies `--target=<spec>` for compiler drivers and the equivalent `--format` for `ar` and `ranlib`; `nm` reads the object format directly. Only the `.exe` suffix is stripped so version pins survive dispatch.

`cargo portable ld`, `portable-ld` and `<target>-ld` are standalone only. [`link/raw.rs`](crates/cargo-portable/src/link/raw.rs) normalizes the target with the compiler aliases and invokes `Toolchain::lld` with GNU emulation, Darwin architecture and deployment version, MSVC machine, or WebAssembly flavor. It leaves response files to LLD and bypasses the compiler link plan, sysroot and target `rust-std` setup. Generated `wasm-ld` and `lld-link` names still dispatch through their configured wrappers first.

For embedded Clang, setup pins the archive-specific executable path, cache root, and shared Rust LLVM path without unpacking the tarball. The first native wrapper extracts and probes the driver under the cache lock and publishes its exact version alongside the binary. Wrapper setup and standalone `cc` key `compiler-rt` by the bundled major version and archive identity so extraction changes neither Cargo's compiler path nor the archive selected by `prepare --compiler-rt`. One-step links use the archive returned by compilation directly. Standalone object-only links read the last recorded driver selection from cache metadata, or derive the embedded driver's identity from the host Rust sysroot without running Clang.

`cross-sysroot/build.rs` pins the executable length and SHA-256 from the bundled archive. Extraction and warm setup verify the digest before probing. Standalone `cc` repeats verification on a version-cache miss, including when file identity changes or cannot be determined. Warm wrappers check the file type, length, required headers and LLVM link without hashing the driver per compile. Same-size corruption after setup may go unnoticed until setup or `cache verify` runs again. Use a cache with trusted writers.

`prepare --cxx`, source-built musl, OpenHarmony, DragonFly and Vega select embedded Clang's shared LLVM from the Rust toolchain chosen for preparation. DragonFly reuses one compiler for startup files and libunwind. Explicit `CLANG` still takes precedence.

`cargo portable install` builds outside the current project, so its wrappers go under `--target-dir` or `CARGO_TARGET_DIR` when set. Otherwise they go under `<cache>/wrappers/<key>/`, keyed by the Rust sysroot, `cargo-portable` version, `SDKROOT`, compiler path and version, and Zig builtin headers path. `cargo portable env` uses the same cache location outside a Cargo project.

### Experimental locked native dependencies

The [native-lock fixture](tests/fixtures/native-lock/Cargo.toml) shares OpenSSL across Linux ARM64, both macOS architectures and both Windows MSVC targets and adds ALSA on Linux. All official release binaries include the solver. Source builds opt in with `cargo build --features native-lock`. Run `cargo portable native lock` in the fixture with that binary on `PATH`. Commit the workspace-root `Portable.lock` alongside `Cargo.lock`. Even without the feature, the CLI can run `cargo portable build --target aarch64-unknown-linux-gnu` and, once cached, `--offline`.

To share [module declarations](crates/cargo-portable/src/commands/native/manifest.rs), list targets once:

```toml
[workspace.metadata.portable.native]
targets = [
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
    "powerpc64le-unknown-linux-gnu",
    "riscv64gc-unknown-linux-gnu.2.39",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin.11.0",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
]
modules.openssl = ">=3,<4"
target.linux.modules.alsa = "*"
target.macos.modules.libuv = "*"
target.aarch64-unknown-linux-gnu.modules.libcrypto = { package = "openssl", version = ">=3.5" }
```

Keys name pkg-config modules. Use `"*"` to discover a provider or a comma-separated set of conda comparisons such as `">=3,<4"` to constrain its **package version** during discovery and joint solving. Bare versions such as `"3"` have no implicit Cargo compatibility range and are rejected. Use `{ package = "name" }` with an optional `version` to select a particular provider. Several modules may share one package; it must satisfy all their bounds and supply each `.pc` file. A build script or `.pc` dependency still checks the reported module version, which can differ from the package version (e.g. `freetype2`).

Different modules accumulate. For the same key an OS declaration (`linux`, `macos` or `windows`) replaces the whole shared requirement, and an exact target overrides both. Quote dotted keys such as `"libxml-2.0"` and `"aarch64-unknown-linux-gnu.2.28"`. Selectors must match declared targets.

`cargo portable native lock` keeps current pins, resolves missing or changed requests and removes undeclared entries. `--target <spec>` forces a refresh of just that entry. [Writers](crates/cargo-portable/src/commands/native/lockfile.rs) serialize updates and replace the JSON file once, after all solves succeed. Version 3 stores the normalized module map, virtual packages and archive pins per target including the glibc or macOS floor. Builds select one target per invocation and never rewrite the lock. A different floor for a declared triple requires its own entry.

Only `Portable.lock` v3 is supported. Regenerate older experimental locks from the module declarations after moving the old file aside.

Only [the lock command](crates/cargo-portable/src/commands/native.rs) uses [Rattler](crates/cargo-portable/src/commands/native/solve.rs). It verifies conda-forge shards from the [target platform](crates/cross-sysroot/src/native.rs) and `noarch` over HTTPS and solves for the target architecture and OS independently of the host. Linux requests use Linux 5.10 and the target glibc floor (minimum 2.17). Review lock changes as trusted build inputs. Each solve allows up to 100 candidate names and 64 selected `.conda` archives under 32 MiB each.

macOS declarations use `osx-arm64` (default 11.0) or `osx-64` (default 10.12). The deployment version sets `__osx`. Bare declarations ignore the lock writer's environment. Builds match the explicit suffix, then `MACOSX_DEPLOYMENT_TARGET`, then the architecture default. Forced Cargo overrides are rejected. [Replay](crates/cross-sysroot/src/native/macho.rs) checks thin Mach-O dylibs for the target CPU, macOS minimum and a relocatable `@rpath` install name. Native builds point `openssl-sys` at locked SSL before it searches Homebrew. Supply versioned dylibs separately at runtime. Replay adds no cache rpath and does not handle Universal2 packages or framework flags.

RISC-V defaults to glibc 2.29. The example explicitly requests 2.39 because the available RISC-V OpenSSL 3 packages require it. Use the same suffix when building. The solver never raises the floor automatically. Replay requires PowerPC64LE ELFv2 and RISC-V LP64D shared objects for those targets. The built-in pkg-config reader accepts bare ASCII macro names such as `-DPKGCONFIG_IS_NOT_STATIC` in `Cflags` only, not assignments or function-like macros.

MSVC uses `win-64` or `win-arm64` with `__win`. Discovery and replay treat `Library/` as the prefix and reject text replacements that leave a build prefix behind. [COFF validation](crates/cross-sysroot/src/native/coff.rs) accepts short imports for one DLL matching the target CPU and import descriptor. The `cc`, `clang-cl` and `lld-link` drivers supply the locked library directory and check for competing `.lib` files in the working directory, `/LIBPATH` directories and the semicolon-separated `LIB` environment variable. `/DEFAULTLIB:foo` requests `foo.lib`. Locked `clang-cl` and `lld-link` links require flat response files and UTF-8 arguments. The `clang-cl` wrapper checks `/clang:-Xlinker` and `/clang:-Wl,` inputs alongside native `/link` arguments and skips linker setup for syntax checks such as `/Zs`.

Locked `clang-cl` links check `/clang:-llibssl` and `/clang:-l /clang:libssl` as requests for `libssl.lib`. Locked MSVC links reject nonempty `LINK` and `_LINK_`, and `clang-cl` links also reject `CL` and `_CL_`. Pass flags explicitly so the wrappers can inspect them. Compile-only invocations remain unaffected. These checks diagnose explicit conflicts; they do not verify the files the linker opens for implicit COFF directives such as `#pragma comment(lib, "foo.lib")`.

`openssl-sys` skips pkg-config on MSVC, so replay sets target-prefixed `OPENSSL_DIR` and `OPENSSL_STATIC=0` for locked SSL. MSVC and native macOS require dynamic OpenSSL. Leave `OPENSSL_LIBS` unset or use the platform default (`libssl:libcrypto` on MSVC, `ssl:crypto` on macOS). Other build scripts may still choose vcpkg or bundled sources. Replay does not emulate vcpkg, override Cargo `links`, supply the [MSVC SDK](#windows-msvc-windows-msvc) or install runtime DLLs.

[Archive downloads](crates/cross-sysroot/src/native/archive/fetch.rs) overlap during projection. The window holds at most four archives and 64 MiB of compressed data, including the archive being processed. Projection consumes verified archives in lock order and reads scratch hits on demand.

Each unpacked archive stream must be under 64 MiB and each payload file under 48 MiB. The same limits apply to transitive packages, even when the build needs only a few headers.

[Provider discovery](crates/cargo-portable/src/commands/native/solve/discover.rs) tries a module's name and variants with common library prefixes, suffixes and ABI versions. It probes one solver-selected build per candidate name, rejects ambiguous matches and solves verified providers together with explicit providers. Each selected provider archive must contain its module before projection. For example, use `modules."libxml-2.0" = { package = "libxml2-devel" }` or `"*"` because `libxml2` alone lacks the `.pc` file. Missing `Requires` and `Requires.private` modules can introduce additional packages in later rounds without replacing previous selections.

Discovery probes at most 16 distinct speculative archives over three rounds. Checking selected providers, including explicit ones, does not spend that budget. If a versioned module has no name match, the solver checks whether one of the other roots supplies it, then solves with the additional bound before pinning builds. For example, `modules.libcrypto = ">=3.5"` can share the `openssl` provider above.

The solver loads dependency shards on demand. It temporarily omits edges to unloaded names, restores those edges across all builds when a selected record needs them and solves again. It accepts a selection only when no selected build has deferred dependencies. Unused historical builds need not consume the 100-name budget.

Discovery and replay recognize `lib/pkgconfig` and `share/pkgconfig`, preferring the former at query time. Manifest inspection and projection share an HTTP agent and temporary downloads until the command exits. If a `.pc` file needs a missing public library or dedicated include directory, discovery tries related packages within the same probe budget. A candidate must depend on the exact requesting package version and build and supply the missing path. The solver checks compatibility together but adds only the archives supplying build inputs to the lock. For example, the [downstream fixture](tests/fixtures/native-corpus/Cargo.toml) needs `glib` for `glibconfig.h` and `glib-tools` for the linker alias, without installing Python. Invalid metadata and version conflicts still fail. Replay never searches for packages or creates an HTTP agent on a prefix cache hit.

Cargo builds and `install --path` use `cargo metadata --no-deps` for the selected project and reject stale requests, conflicting `--native-prefix` or explicit `PKG_CONFIG` overrides. Registry and Git installs ignore the caller's workspace. `doctor --project` checks the request against `Portable.lock` without downloading packages or probing host pkg-config. [Replay](crates/cross-sysroot/src/native.rs) checks archive sizes, hashes and identities on a cache miss. `native-v2` keys the local projection by generator version, cache root, pins and modules, then verifies its tree against a local receipt at build setup. Moving the cache or changing the generator requires a fresh projection, but the same `Portable.lock` still works.

No package scripts run. Only headers (including `lib/*/include`), reachable `.pc` files and public shared link inputs survive. Text headers use the published prefix for relocation. The [Rust query engine](crates/cross-sysroot/src/native/pc.rs) follows private requirements for includes only, drops runtime search paths and rejects unsupported flags and include or library paths outside the prefix. It does not implement static linking, general CMake discovery or runtime installation. The fixture needs OpenSSL 3 at runtime and ALSA on Linux. Manual prefixes and standalone `env` retain their existing behavior.

Replay copies resolved aliases so it works without filesystem hard links. The query engine expands `pcfiledir` with ordinary absolute paths and canonicalizes only for containment checks. It passes glibc link flags such as `-ldl` through to the target sysroot without projecting those libraries from conda packages.

`Portable.lock` pins the inputs cargo-portable supplies. It does not certify everything the project links or loads. Locked wrappers carry the verified tree digest in their identity so Cargo can reuse matching builds. They require a matching prefix receipt and never fall back to host pkg-config. Numeric constraints apply to both `Requires` and `Requires.private`. List every module consumed directly by a build script in `native.modules`: a private dependency supplies includes but not link inputs. For example, `libz-sys` can silently build bundled zlib if a curl lock omits `zlib` from that list.

Locked builds reject Cargo `[env]` overrides that replace target pkg-config and conflicting OpenSSL root, library or include directories when the prefix provides SSL or crypto. Linux and MSVC drivers check direct inputs and search for competing providers only for requested libraries. On Linux a second `libssl.a` on a search path conflicts with `-lssl` even if it loses, but does not affect `-llocal`.

On macOS the driver checks opened inputs in the linker's `-dependency_info` report, including weak and implicit requests, even with an explicit `SDKROOT`. Failed lookups and losing directories do not count. A numeric suffix such as `libz.1.tbd` also matches the reserved name `z`. A conflict removes the output or withholds the image from stdout. These records identify link inputs, not the headers used during compilation or libraries loaded at runtime.

The [projection](crates/cross-sysroot/src/native/archive.rs) keeps headers from packages that own a reachable `.pc` file (including `Requires.private`) or a public link input. An alias belongs to the package declaring it. Other packages contribute headers only within explicitly requested subdirectories of `include/` or `lib/*/include`. A shared `-I` for the prefix's entire `include/` never opts in unrelated packages. For example, the ARM64 macOS fixture uses locked libxml2 but the SDK's `iconv.h` and iconv library together.

For a shared missing input, discovery considers every requesting archive and requires one unambiguous supplier pinned to the exact build of at least one requester. The verified prefix reserves public link names and library names from packages whose headers remain visible. For a library alias it checks both the declaring archive and the resolved backing file's archive. For example, `glib-tools` declares the GObject alias, but `libglib` supplies the library and headers. Linking `-lgobject-2.0` requires declaring `gobject-2.0` even when another installation supplies it. This check cannot associate separate packages without a connecting alias. Custom build scripts, linker scripts, symbol interposition and transitive runtime dependencies remain the project's responsibility.

### Environment scoping and host-triple builds

`cargo-portable` exports only target-scoped variables so build scripts and proc macros keep the host toolchain and existing `RUSTFLAGS` or `.cargo/config.toml` settings stay intact.

- Build and env setup export `CARGO_TARGET_<T>_LINKER`, `CC_<t>`, `CXX_<t>`, `AR_<t>`, `RANLIB_<t>`, `CXXSTDLIB_<t>`, and optionally `CMAKE_TOOLCHAIN_FILE_<t>` with `--cmake` and `BINDGEN_EXTRA_CLANG_ARGS_<t>` with `--bindgen`, plus `PATH` entries for cross tools.
- `Setup::apply` preserves the native `PATH` even when the UTF-8 `Setup.env` map cannot represent non-UTF-8 entries. Shell and JSON exports report only the directories to add.
- Build commands automatically export `BINDGEN_EXTRA_CLANG_ARGS_<t>` for cross targets and host glibc or musl builds when the workspace `Cargo.lock` lists `bindgen`, when `Cargo.lock` is absent, or when the command enables extra features. Other builds skip downloading the header pack. `CARGO_PORTABLE_BINDGEN` forces it on (`1`) or off (`0`).
- Cross targets and glibc targets matching the host receive target-scoped `PKG_CONFIG_LIBDIR` and `PKG_CONFIG_SYSROOT_DIR` to keep host libraries out of the build, plus `PKG_CONFIG_<t>` pointing at the `pkg-config` wrapper. That wrapper invokes the first other `pkg-config` or `pkgconf` on `PATH` and, when a query fails, prints the variables that supply target libraries. Explicit search path or sysroot variables take precedence. An explicit `PKG_CONFIG` keeps the isolation variables while replacing the wrapper.
- [`runner.rs`](crates/cargo-portable/src/runner.rs) translates `--runner qemu|wine|wasmtime` into `CARGO_TARGET_<T>_RUNNER`. For `--runner qemu`, `--runtime <root>` validates that the target loader exists under `<root>` and exports `QEMU_LD_PREFIX` instead of embedding `-L` in the runner command so spaces in `<root>` do not split arguments.

Cargo applies `target.<host>.linker` to build scripts and proc macros because `target-applies-to-host` is unstable, which would rebuild host artifacts whenever you switch between the host triple and another target. [`commands/rustflags.rs`](crates/cargo-portable/src/commands/rustflags.rs) avoids that problem by combining the user's effective flags with the linker and optional Rust sysroot in `Setup::rust_targets` for both Cargo and `env`. Profiler and multi-target sysroot preparation read `Setup::rust_targets` directly, while `Setup::env` remains the rendered environment for library callers.

- For single-target `cargo portable <cmd>` builds, `linker_in_rustflags` in [`commands/rustflags/cargo.rs`](crates/cargo-portable/src/commands/rustflags/cargo.rs) prepends `-Clinker=<wrapper>` ahead of user flags in `CARGO_ENCODED_RUSTFLAGS`. Nested Cargo invocations that clear encoded flags can still inherit Setup's target-specific sysroot unless the path contains spaces, which Cargo splits. Test commands also pass the linker and sysroot to `rustdoc` alongside user rustdoc flags, and a custom target rustdoc linker does not suppress the `rustc` wrapper or `rustdoc` sysroot. With `--target`, rustflags apply only to target artifacts, keeping host artifacts cached and giving each rustflags combination its own build script output directory so CMake does not reuse another compiler's cache.
- For multi-target builds, Cargo splits per-target rustflags on spaces, so a source-built sysroot path containing spaces goes into a per-target `--config` array.
- [`commands/rustflags/env.rs`](crates/cargo-portable/src/commands/rustflags/env.rs) cannot pass `--config` flags to Cargo, so it falls back to `CARGO_ENCODED_RUSTFLAGS` when needed. Multiple targets then share one sysroot with a `rustlib` directory per triple and must share identical effective Rust flags.

## Compiler, linker, and tool drivers

### Standalone `cc` and `c++` preparation

`cargo portable cc` and `cargo portable c++` expand nested `@response` files before selecting the target. On Darwin, dyld paths such as `@rpath/libfoo.dylib` and bare runpaths such as `@loader_path` pass through unchanged when no matching response file exists. `cc/standalone.rs` normalizes short targets and CPU spellings only at the CLI boundary. Generated wrappers keep their configured target.

An omitted target or `native` defaults to the binary's build target. Static Linux musl builds check the loader paths from `cross_sysroot::musl::ldso` and `cross_sysroot::glibc::ldso` without spawning subprocesses. Only an absent musl loader and a present GNU loader select the corresponding supported GNU triple, preserving the architecture and ABI suffix. This check is local to `DriverArgs::parse` because archive commands also use the shared target normalizer.

Standalone ARMv7 hard-float GNU and musl drivers keep their target and deployment pin when cc-rs appends the matching unversioned `arm` triple. Conflicting ABIs and pins still fail.

Command parsers consume `--offline` alongside other options so it cannot be stripped from an operand. `env` and `doctor --project` accept at most one nonempty `--manifest-path`. Cargo commands forward their flags, including `--frozen`, and stop interpreting options at `--`. Startup applies the parsed policy before running the command. Downloads, environment exports and build diagnostics use `env_vars::is_offline` (exactly `true` or `1`). `prepare`, `sysroot` and `env` reuse the configuration loaded at startup even when it contains no layers.

Standalone drivers register lazy Cargo settings at CLI startup. `Toolchain::probe_for_driver` resolves `rustc` and `download::offline` checks `net.offline` from the same cached configuration. `--offline` or `CARGO_NET_OFFLINE` takes precedence. System Clang compiles using cached headers skip Cargo config entirely. Config errors stop downloads, and generated wrappers and library callers retain their environment-only policy.

`cc/args.rs` classifies driver options by phase and operand count for target parsing, probe detection and phase splitting. Exact options take precedence over joined prefixes. `-F` and `-arch` apply to both phases. `link/args.rs` owns linker operand counts and interprets forwarded `-Wl,` and `-Xlinker` values after the split. `driver_flags` skips forwarded values, while `linker_flags` scans raw linker arguments without decoding forwarding a second time. Both skip option operands, including output names that look like flags.

`cc/query.rs` shares linker selection with actual links. Program queries skip target setup, using config-free links for `ar`, `ranlib` and `nm` or LLVM tools on `PATH` for WebAssembly. Sysroot queries report the selected SDK or link directory. Library and builtins probes inspect the target link plan without compiling inputs or invoking the linker. The Android NDK driver handles its own probes.

Preparation avoids unnecessary target `rust-std` downloads whenever possible:

- Compile-only invocations apply the same header flags as generated wrappers without requiring the Rust target.
- Standalone relocatable (`-r`) links of source files and objects skip target `rust-std` setup on ELF, WASI, and portable Android. Android source inputs still require the portable headers. WASI also skips setup when both startup files and default libraries are disabled. Named libraries, linker scripts, and opaque inputs keep normal preparation, whereas plain `-L` flags do not force it.
- Other standalone links call `cross_sysroot::prepare_native`. macOS, Windows MSVC, and NDK-backed Android use SDK link inputs and skip target `rust-std` setup. Hexagon Linux builds its own static C runtime. All other targets require the Rust target for startup objects, compiler builtins, or native libraries, including portable Android's weak personality archive and `compiler_builtins`. Cargo builds, `env`, `prepare`, and `sysroot` always prepare the Rust target.
- Standalone iOS `cc` bypasses native sysroot preparation entirely. [`cc/ios.rs`](crates/cargo-portable/src/cc/ios.rs) uses the Apple archive target parser for device and simulator deployment pins and rejects conflicting architecture and width flags. Without an SDK Clang uses `-nostdlibinc`. With an explicit `-isysroot` or `SDKROOT`, Clang and the shared [Darwin link driver](crates/cargo-portable/src/link/darwin.rs) use the same SDK and deployment version. Both compile paths supply Zig's builtin headers explicitly for `zig clang`. Links use `rust-lld` without macOS stubs or target `rust-std`. Cargo setup and `doctor` still treat iOS as a Rust static library target without native wrappers.
- The iOS driver checks forwarded option operands before adding compiler flags or native library paths. iOS linker and SDK path queries use the Rust toolchain and selected SDK, not host Clang. With SDK dispatch headers, default links search an archive of compiler-rt's `os_version_check.c` built for that Clang, SDK and deployment triple. Only references such as `__builtin_available` and `@available` pull the object into the link.
- Standalone iOS `c++` uses the same driver with `--driver-mode=g++`. It disables host C++ header discovery and adds the selected SDK's `usr/include/c++/v1` unless standard C++ includes are disabled. The Darwin linker adds `-lc++` before `-lSystem` unless `-nostdlib++` or a general default-library suppression flag is present.

Standalone commands resolve bare `CLANG` names on `PATH` for each cache lookup. They cache system Clang version probes and automatic G++ path lookups only for ELF drivers under `/usr/bin` or Linux's `/usr/lib/llvm-N/bin` after resolving symlinks. Compiler and local archive metadata shortcuts are optional so a read-only cache still serves warmed builds. Hosts without Unix file change stamps skip these metadata shortcuts. Object-only links resolve Clang only when they need it, such as when building `libc++`.

For standalone links and shared-LLVM embedded compiles, [`toolchain/driver.rs`](crates/cross-sysroot/src/toolchain/driver.rs) asks a recognized rustup proxy's sibling `rustup which rustc` to resolve the compiler. A direct managed `rustc` path skips that lookup. On Unix, [`selection.rs`](crates/cross-sysroot/src/toolchain/driver/selection.rs) remembers only whether rustup confirmed the exact installation named by `RUSTUP_TOOLCHAIN` or a version-12 settings default. The default shortcut requires an empty overrides table and checks every ancestor for `rust-toolchain` and `rust-toolchain.toml` on each invocation. Shorthand requiring expansion, linked installations, system settings and unfamiliar `RUSTUP_*` variables keep live resolution. The confirmation depends on the process architecture, proxy and compiler file identities, settings contents and whether selection was explicit. Removing the installation prevents reuse.

The probe cache identifies the selected executable, Rust driver and LLVM libraries by path and file stamps. It stores `rustc -vV` output only after checking the sysroot against the installation directory. Custom launchers keep live probes. Standalone embedded Clang separately caches a successful loader probe by extracted executable and shared LLVM identity. Loader overrides disable these shortcuts. Cargo setup and `doctor` retain their existing discovery paths.

For universal Mach-O `rustup` and `rustc` binaries, the probe cache reads the fat32 or fat64 architecture table (up to 32 entries) and checks the host slice's bounds and 64-bit executable header. Both the table and the slice must identify the running process's architecture (arm64 or x86-64). The outer magic alone also matches Java class files.

For repeated compiles, prefer the wrappers from `cargo portable env` so setup resolves `rustc`, `rust-lld`, and `clang` once. On Unix, compile-only `cc` and `c++` commands replace themselves with Clang via `exec` unless they must capture diagnostics for missing macOS SDK headers. Library calls and multi-step compiles wait for the child process. Compare two release builds on x86-64 Linux with `scripts/bench-wrappers.py <before> <after>`, adding `--standalone` to benchmark invocations without generated wrappers.

### Compile, link, and one-step translation

Compile-only invocations (`-c`, `-E`, `-S`, `-M`, `-MM`, `-fsyntax-only`, `--version`, `-dumpmachine`, `-dumpversion`, `-print-*`, or `-v` with no inputs) discard linker selectors, strip incoming `--target` or `-target` flags (working around `cc-rs` passing `arm-unknown-linux-gnueabihf` for `armv7`), and invoke Clang with target header flags:

- Clang 16 and newer, Apple Clang 15 and newer, and `zig clang` receive `--no-default-config` so host `.cfg` files do not leak into cross builds.
- glibc headers use `-Xclang -internal-externc-isystem` and other targets use `-Xclang -internal-isystem`, keeping Clang's builtin headers ahead of libc without shadowing user `-isystem` paths.
- `riscv64gc` passes `-march=rv64gc` and `riscv64a23` passes `-march=rva23u64`. Both add `-mabi=lp64d` and `-mllvm -enable-machine-outliner=never`.
- 32-bit `powerpc` adds `-msecure-plt`, matching Rust and the only PLT format `rust-lld` links.
- MinGW adds `-mno-incremental-linker-compatible` for reproducible COFF timestamps and, on non-Windows hosts, a cached case-insensitive JSON VFS overlay (`-ivfsoverlay`) over `any-windows-any` headers.

Link-only invocations translate GCC-style link lines into `rust-lld` (`-flavor gnu`, `darwin`, or `wasm`) or external linker arguments through a shared pipeline:

1. The driver selects the linker once. [`Target::default_linker`](crates/cross-sysroot/src/target.rs) supplies the default to ELF stub generation, linker preflight, `doctor`, and final links before user overrides.
2. [`Linker::plan`](crates/cargo-portable/src/link/plan.rs) keeps startup options such as `rust-lld`'s `-flavor` and MinGW's `-m` on the command line while [platform-specific link builders](crates/cargo-portable/src/link) supply the link body. Putting startup options outside the body keeps GNU `ld`'s `-nostdlib` from suppressing the driver's runtime inputs.
3. All link builders share [`link/args.rs`](crates/cargo-portable/src/link/args.rs), which unpacks `-Wl,` and `-Xlinker` and keeps driver target options, include flags, and search prefixes (`-Bdir` or `-B dir`) out of linker inputs.
4. For ELF, BSD, OpenHarmony, and Solaris or illumos targets, [`link/elf.rs`](crates/cargo-portable/src/link/elf.rs) translates driver arguments once, applies the target libc's rules, and emits startup objects, user inputs, and trailing default libraries in order.

Linker selection follows these override rules:

- On Linux targets, the last `-fuse-ld=mold` or `-fuse-ld=wild` (overriding `rustc`'s `-fuse-ld=lld`), or the last `--ld-path=` (which overrides any `-fuse-ld=`, matching Clang), runs that linker with the same GNU `ld` arguments. `wild` receives `-m <emulation>` because it otherwise assumes the host architecture, and is enabled only on `x86_64`, `aarch64`, `riscv64gc`, and `loongarch64` (it rejects other emulations and its `powerpc64le` output crashes).
- On `aarch64` and `x86_64` macOS, `-fuse-ld=mold` selects `ld64.mold` from mold 3.1.0 or newer. On `x86_64-pc-windows-msvc`, `-fuse-ld=mold` selects `mold-link` from mold 3.1.0 or newer. [`link/mold.rs`](crates/cargo-portable/src/link/mold.rs) probes the driver at link time and preserves its `argv[0]` name because mold dispatches by executable name.
- Any other `-fuse-ld=` value or target falls back to `Target::default_linker`: `mold` for ELFv1 PowerPC64 glibc (`powerpc64-unknown-linux-gnu`) and SPARC64 targets (`sparc64-unknown-linux-gnu`, `sparc64-unknown-netbsd`, `sparc64-unknown-openbsd`, and `sparcv9-sun-solaris`), GNU `ld` (`-m elf32_sparc -nostdlib`) for 32-bit SPARC Linux glibc, and `rust-lld` everywhere else. Builds verify that `mold` or GNU `ld` is present even with cached stubs unless the caller overrides the linker. `doctor` warns about SPARC64 unaligned relocations on mold versions older than 2.41.

Default link behavior stays deterministic and overridable:

- Like `gcc`, `cc` adds startup objects and default libraries (`-lc`, plus `-lc++` for `c++`) unless `-nostartfiles`, `-nodefaultlibs`, or `-nostdlib` is present (`rustc` passes `-nodefaultlibs`, and `-nolibc` on `gnullvm`). ELF partial links (`-r`) omit startup objects, default libraries, PIE flags, and the dynamic linker.
- GNU, BSD and musl links select PIE defaults after translating driver and forwarded arguments. The last explicit PIE or no-PIE flag wins, so musl static PIE selects `rcrt1.o` even when `-pie` arrives via `-Wl` or `-Xlinker`.
- On ELF targets, `-lstdc++` resolves to bundled `libc++` by default so build scripts written for GCC work without changes. GNU Linux builds can opt into GCC's C++ headers and static archive via `CARGO_PORTABLE_GXX` or `-stdlib=libstdc++` ([`libstdcxx.rs`](crates/cargo-portable/src/libstdcxx.rs)). Setup records an explicit G++ path in `config`, while flag-only opt-in caches discovered paths by target and G++ file identity. Only the archive path reaches the linker so GCC's search directories never leak into the sysroot.
- Linux ELF links add `--build-id=sha1` unless `--build-id*` or `-r` is present. ELF executables and shared libraries add `--eh-frame-hdr` so C++ exceptions unwind instead of terminating. `riscv64gc` and `riscv64a23` add `--plugin-opt=-target-abi=lp64d` for LTO. glibc and BSD links drop their default `--dynamic-linker` when the caller supplies one. MinGW adds `--no-insert-timestamp`. macOS adds `-headerpad_max_install_names` and `-no_warn_duplicate_libraries`.
- ThinLTO passes through to `rust-lld` for pure-Rust `-Clto=thin` builds and for cross-language LTO when Clang's bitcode version matches `rustc`'s LLVM version.
- When rendered link arguments reach 4096 bytes or more, the driver moves the body after startup options into a temporary response file using the target linker's quoting rules. ELF and WebAssembly `rust-lld` links request POSIX quoting even on Windows hosts.

Because only the linker can distinguish a library from another option's operand (as in `-Wl,--wrap,-lm`), the driver never deletes or renames caller `-l` arguments. Instead, [`link/stubs.rs`](crates/cargo-portable/src/link/stubs.rs) (`Config::stub_lib_dirs`) adds search directories holding empty archives or content-keyed copies of the real target archive whenever a target folds a library into `libc` or provides it under another name. Thin archives and linker scripts remain in place behind an `INPUT(...)` script so relative paths keep working. `prepare` warms these directories, including the separate `-lstdc++` alias when `--cxx` is set. On glibc and musl, `-lgcc` falls back to an empty archive because Rust supplies the compiler builtins. For C++ runtime and musl dynamic-link checks, `requested_libraries` skips known option operands (including symbol names after `-Wl` or `-Xlinker`), while MinGW runs a separate best-effort scan for missing DLL imports. Neither scan rewrites the command line.

One-step invocations (`cc x.c -o x`, used by Autoconf and CMake probes) strip `-fuse-ld=` and `--ld-path=` from the compile step, split compile flags from link flags (handling two-token flags such as `-I <dir>`, `-D <def>`, `-L <dir>`, `-l <lib>`, and `-framework <Name>`), compile each source into a temporary `.o`, and link with the selected linker. Both one-step and object-only links discard joined and separate `-iprefix`, `-iwithprefix` and `-iwithprefixbefore` driver options.

### Archive and symbol tools (`ar`, `ranlib`, `lib`, `dlltool`, `nm`)

- [`archive.rs`](crates/cargo-portable/src/archive.rs) implements `ar` and `ranlib` in pure Rust using `ar_archive_writer` and `object`. Standalone and wrapper version probes identify GNU command compatibility for Meson, but help omits unsupported thin archive options. It expands `@rsp` files, rejects non-basename extraction paths on `ar x`, and accepts `cc-rs`'s `lib.exe`-style `-out:<lib> <objects>` syntax for MSVC targets.
- Standalone archive commands bypass wrapper configuration and toolchain discovery. [`archive/format.rs`](crates/cargo-portable/src/archive/format.rs) preserves a recognized index format and checks the member objects before writing. ELF and COFF default to GNU and Mach-O selects Darwin. New empty archives require `--format`. `lib` selects MSVC COFF and `dlltool` uses the same `.def` importer as the MinGW wrapper. Generated wrappers still select the writer by target.
- [`nm.rs`](crates/cargo-portable/src/nm.rs) reads ELF, Mach-O, and COFF symbol tables (including archive members) directly with `object` so Autoconf can inspect foreign objects even when the host `nm` cannot read their format.
- [`objcopy.rs`](crates/cargo-portable/src/objcopy.rs) runs the host Rust toolchain's `rust-objcopy` without preparing a target. Standalone `strip` and `objcopy` use the same lazy Cargo compiler selection as `ld`. Unix sets `argv[0]` to `llvm-strip` or `llvm-objcopy` and prepends the Rust library path for LLVM. Linux `install_name_tool` shares the launcher with its configured toolchain. Windows uses a temporary hard link or copy for `llvm-strip.exe` and adds the Rust DLL directories to the child `PATH`.

## Sysroot generation and runtime components

Most sysroots build without any external cross compiler by combining `rustc --emit=obj`, `core::arch::global_asm!`, and `rust-lld`. Source-built musl, Vega, DragonFly BSD, and OpenHarmony also invoke Clang. ELFv1 PowerPC64 glibc and SPARC64 targets (Linux glibc, NetBSD, OpenBSD, and Solaris) link stubs with `mold`, and 32-bit SPARC Linux glibc links stubs with GNU `ld` (`-m elf32_sparc`).

Within `cross-sysroot`, [`cabi.rs`](crates/cross-sysroot/src/cabi.rs) reads GNU, BSD, Haiku, and illumos snapshots and [`cabi/asm.rs`](crates/cross-sysroot/src/cabi/asm.rs) emits ELF definitions and version scripts. In [`elf.rs`](crates/cross-sysroot/src/elf.rs), `Workspace` manages linker preflight, temporary crates, and parallel job execution via [`parallel.rs`](crates/cross-sysroot/src/parallel.rs), while `Stubs::stub_job` writes nonempty version maps and queues GNU, BSD, Haiku, and illumos or Solaris stubs for linking. Each family owns its linker choice, symbol filters, map filenames, SONAMEs, and startup objects.

When `rustup` ships no prebuilt `rust-std`, `Toolchain::build_std` compiles the standard library from `rust-src` using nightly Cargo's release profile at `opt-level = 3`. Debug and release applications share the cached `std`. It compiles with unwinding enabled regardless of the application's panic strategy (only `panic_abort` compiles for abort), retains bitcode for LTO, and splits `compiler_builtins` into small objects so C-only links pull in individual helpers.

Several runtime archives supplement target libraries across families:

- [`compiler_rt.rs`](crates/cross-sysroot/src/compiler_rt.rs) compiles per-target LLVM builtins listed in [`rt/targets.txt`](crates/cross-sysroot/src/rt/targets.txt) into a cached `libcompiler_rt.a`. Only native compilation populates this cache so object-only links can reuse an existing archive without probing Clang.
- [`rt/personality.rs`](crates/cross-sysroot/src/rt/personality.rs) builds `libportable_personality.a`, a lazy fallback archive providing a weak Rust EH personality routine for final C links that pull in `compiler_builtins` helpers such as RISC-V `__divti3`.
- [`unwind.rs`](crates/cross-sysroot/src/unwind.rs) compiles static `libunwind` from `rust-src` with Clang for targets that lack a shared `libgcc_s` (Vega and DragonFly BSD).

### Native runtime inventory

[`inventory/adapters.rs`](crates/cross-sysroot/src/inventory/adapters.rs) measures selected installed WASI, Windows, macOS and Android runtime inputs. WASI reports `self-contained/libunwind.a` separately from `wasi-libc` when installed. FreeBSD shares the generated sysroot reader with Linux. Cache lookups use preparation keys and verify receipts. Installed layouts identify candidates, not upstream revisions. Import libraries and SDK stubs are excluded from implementation coverage. Local paths never enter serialized inventories.

`build --sbom` requires an explicit Linux GNU or musl `--target`. It passes a temporary directory to Cargo's wrappers and consumes the same Cargo image stream as `--audit`. [`build.rs`](crates/cargo-portable/src/build.rs) accepts only images under `<triple>` in the target and build directories that `cargo metadata` reports, or in the isolated directory. [`link_evidence.rs`](crates/cargo-portable/src/link_evidence.rs) captures private ELF rust-lld maps and records nonempty input sections by canonical path and archive member name. It skips `.debug_*` sections because LLD keeps them for discarded functions. Only the temporary records contain local paths. The target triple and output SHA-256 associate each link with its Cargo image.

[`Inventory::linked`](crates/cross-sysroot/src/inventory/linked.rs) checks input hashes and selects archive member ordinals. For duplicate names it compares each mapped section against nonempty ELF sections in all same-named members. Each unique match proves one ordinal, so two members named `free.lo` can both contribute. Shared or missing sections leave a gap without discarding independent matches. An unreadable sibling prevents attribution by section for that name. Collection records which file or member each source gap describes, and linking drops gaps whose inputs did not contribute. Gaps without an input always remain.

[`sbom/artifact.rs`](crates/cargo-portable/src/commands/sbom/artifact.rs) writes a build-phase CycloneDX sidecar atomically. Its last property hashes compact JSON before adding that property. Offline export checks the image and document hashes. Cargo-fresh images also require the same target specification. These checks detect accidental changes, not adversarial substitution.

[`runtime.rs`](crates/cross-sysroot/src/runtime.rs) pairs Rust helper names and embedded sources with their inventory paths. Target generators select the helpers and their order. The archive writer preserves that order, including glibc's preassigned worker slots and FreeBSD ARM's trailing assembly. The inventory keeps LLVM release and license policy separate for Rust ports and vendored C builtins.

[`commands/sbom.rs`](crates/cargo-portable/src/commands/sbom.rs) exports a nonempty inventory with a verified sysroot as pre-build CycloneDX 1.6 JSON. `--strict` rejects reported inventory gaps before writing JSON; collection and the document format stay the same. It nests members under files without inferring dependencies. File references hash a compact JSON array of target triple, glibc floor or null, identity and file digest. Identity contains the provider-relative path and, for archive members, the ordinal and name. Cache paths and timestamps do not affect output.

[`inventory::collect`](crates/cross-sysroot/src/inventory.rs) measures Linux GNU and Rust musl runtime candidates without preparing a sysroot. It shares cache keys with preparation, checks local receipts and fingerprints, and uses the standalone compiler-rt selection without running Clang. Missing entries leave gaps. A receipt checks local consistency, not upstream authenticity. Source-built musl retains `COPYRIGHT` from the pinned tarball alongside its runtime.

[`inventory/sources.rs`](crates/cross-sysroot/src/inventory/sources.rs) distinguishes generated code, declared ports, vendored builtins, pinned sources and roles inferred from Rust's layout. Mixed archives carry ordered per-member hashes and attribution. Notice references address exact text by SHA-256. Neither a glibc compatibility floor nor rustc's LLVM version identifies runtime sources. The inventory does not claim that a linker selected any candidate.

Only online `prepare` calls the network path in [`inventory/distribution.rs`](crates/cross-sysroot/src/inventory/distribution.rs). It trusts the installed rustup channel manifest for the Rust archive SHA-256. It queries GitHub over HTTPS for the LLVM submodule revision and musl recipe path, falling back to Rust's Gitiles mirror on download failure. Each validated lookup has a separate cache receipt keyed by Rust commit and path, shared across targets. It checks the archive commit and files before publishing a receipt-backed `provenance` entry keyed by Rust commit and target. The recipe path does not prove which script ran. No signature verifier, release catalog or CI script parser is involved.

Offline collection rechecks the Rust commit, target, embedded musl version and complete installed runtime file set. Library callers can still provide their own evidence with `inventory::collect_with_rust_std`. For Vega, `unwind.rs` compiles a private snapshot of the rust-src libunwind tree. The sysroot receipt covers `libunwind.a`, the relative file hashes in `libunwind.sources.json` and the available `libunwind.LICENSE`. Collection checks the archived files against that snapshot rather than a later toolchain installation. Missing evidence leaves a gap; mismatches fail export.

The `cpu_model` and `clear_cache` Rust ports record their LLVM 19.1.7 base commit and upstream C source URL separately from the local Rust path. The `atomic` port uses LLVM 20.1.8 for generic dispatch and lock selection. The supplemental archive records commit-specific URLs for [vendored C sources](crates/cross-sysroot/src/rt/README.md) at LLVM 20.1.8, except `clear_cache.c` at 22.1.0. The locally modified `truncxfhf2.c` records its upstream base as a declared port.

The inventory records the project notice for the shared GNU entry, the GNU nonshared wrappers and the separate `dso_fini.o` finalizer. It attributes the ordinary `crtbeginS.o` to `elf.rs` and the rust-lld pair to `glibc/lld_begin.rs` and `glibc/lld_end.rs`.

### Linux glibc

After an LLD failure, `cc/diagnostics.rs` matches undefined references to the selected GCC archive. `glibc::newer_exports` checks default exports in target ABI snapshots, without imposing a floor on unused archive members.

Default glibc C and C++ links search `-lm` under `--as-needed`. This keeps probes for math functions provided by Rust's `compiler_builtins` (such as `ceil`) consistent with uses of other functions (such as `log`). Partial links, `-nostdlib` and `-nodefaultlibs` skip the default libraries.

Standalone `cc` and `c++` can explicitly select glibc 2.12 through 2.16 for `x86_64-unknown-linux-gnu` from `data/linux-gnu.cabi`. The exception applies to that exact triple, not sanitizer or vendor aliases. `glibc::selection` checks the caller's floor before cache lookup so a standalone link cannot prime the cache for a Rust build. The default stays at 2.17. When building libc++ and libc++abi for pins below 2.16, `libcxx.rs` substitutes GNU `memalign` for C11 `aligned_alloc` without exporting it to user code.

[`crates/cross-sysroot/src/glibc.rs`](crates/cross-sysroot/src/glibc.rs) selects an exact target and release from `data/linux-gnu.cabi` and generates the sysroot:

- Versioned stub DSOs (`libc.so.6`, `libm.so.6`, `libpthread.so.0`, `libdl.so.2`, `librt.so.1`, `libutil.so.1`, `libresolv.so.2`, and `ld-linux*.so.*`) exporting only the symbols and versions present in the requested glibc release.
- `Scrt1.o`, `crtbeginS.o` (`__dso_handle`), and `libgcc_s.so.1`. All GNU targets compile [`glibc/linux_entry.rs`](crates/cross-sysroot/src/glibc/linux_entry.rs) as a `no_std` object. Architecture-specific entry code passes the initial stack and loader finalizer to Rust. PowerPC also passes the loader's argument registers and gives libc a startup table. On Linux the initializer uses `dl_iterate_phdr` to locate the executable's current `PT_DYNAMIC` even after post-link edits. It calls `DT_INIT` after iteration and before the init array, leaving preinit and finalization to the interpreter. Hurd uses libc's own initializer. On 32-bit SPARC, quad-precision long double helpers carry `GCC_LDBL_4.0.0`.
- For `rust-lld`, [`glibc/lld_begin.rs`](crates/cross-sysroot/src/glibc/lld_begin.rs) supplies `lld/crtbeginS.o` and [`glibc/lld_end.rs`](crates/cross-sysroot/src/glibc/lld_end.rs) supplies `lld/crtendS.o`. They bracket legacy `.ctors` and `.dtors` contributions such as `rustup`'s s390x profiler runtime. The [ABI contract](crates/cross-sysroot/src/glibc/lld-crt.md) and [runtime probe](scripts/check-lld-crt.sh) cover ordering, alignment gaps and per-image cleanup. Other linkers retain the ordinary `crtbeginS.o`; legacy section handling depends on the linker.
- [`dso_fini.o`](crates/cross-sysroot/src/glibc/dso_fini.rs) precedes `crtbeginS.o` for GNU shared links with startup files. A weak `__cxa_finalize` reference works even when only the linker sees libc through a script or response file. Without a provider the pointer stays null, so `-nodefaultlibs` links do not require libc. Reverse fini traversal finalizes the library's own handle after ordinary and legacy destructors but before lower numeric priorities. This also handles C++ registrations that bypass the C wrappers.
- `libc_nonshared.a` contains hidden, individually selectable GNU wrappers from [`glibc/nonshared.rs`](crates/cross-sysroot/src/glibc/nonshared.rs). Before glibc 2.33, the `stat` and `mknod` families use the target's ABI selectors. The archive also supplies `__stack_chk_fail_local`, `atexit`, `at_quick_exit` and `pthread_atfork` when their libc imports exist. Like ELF stub jobs and source runtime builds, its compiler workers run through [`parallel.rs`](crates/cross-sysroot/src/parallel.rs), bounded to available parallelism (four if unknown) while preserving deterministic archive member order.
- The same archive carries compiler-rt helpers that Clang-compiled C calls and `compiler_builtins` lacks: `__atomic_*` from [`rt/atomic.rs`](crates/cross-sysroot/src/rt/atomic.rs), `__cpu_model` on x86, `__clear_cache` on ARM, `__aeabi_read_tp` on 32-bit ARM (using the `0xffff0fe0` kernel helper on `armv4t` and `armv5te`), and `__sync_*` on 32-bit ARM from [`rt/arm_sync.rs`](crates/cross-sysroot/src/rt/arm_sync.rs) (using the `0xffff0fc0` and `0xffff0fa0` kernel helpers for cores older than ARMv6).

Link-time glibc quirks handled by `elf::Link`:

- Caller `-L` directories precede the sysroot.
- On 32-bit ARM with glibc < 2.23, `rust-lld` places `.ARM.exidx` between `.rel.dyn` and `.rel.plt`, breaking `BIND_NOW` in older `ld.so` (glibc bug 14341), so the driver appends `-z lazy`.
- `-latomic` (passed unconditionally on 32-bit targets by crates such as `openssl-sys`) resolves to a trailing empty archive because `libc.so` groups `libc_nonshared.a`, which defines `__atomic_*`. Placing the empty archive last lets a caller-supplied `libatomic` win.

#### Architecture and vendor variants

- **OpenEmbedded and Vega**: Both keep their vendor triples for `rustc` and `build-std`. `gnu_arch::VENDOR_TARGETS` maps them to standard GNU targets for glibc symbols, Clang, and supplemental `compiler-rt` sources. Vega starts at glibc 2.35 and has no shared `libgcc_s`, so [`unwind.rs`](crates/cross-sysroot/src/unwind.rs) builds static `libunwind.a` from `rust-src` with Clang for Rust and native links.
- **Big-endian PowerPC64 ELFv2 and `armeb`**: Big-endian PowerPC64 ELFv2 shares startup code, symbol versions, and `/lib64/ld64.so.2` with little-endian PowerPC64, while Clang adds `-mabi=elfv2` to the big-endian triple. On `armeb`, the linker converts instructions to BE8 in shared libraries and executables, leaving relocatable objects unchanged.
- **Big-endian PowerPC32 hard-float**: Uses glibc's `powerpc32/fpu` ABI lists so soft-float-only functions and objects are excluded.
- **ELFv1 PowerPC64 and SPARC**: `rust-lld` rejects ELFv1 objects, SPARC64 TLS relocations, and SPARC64 `R_SPARC_64` relocations in PIC and PIE objects, so `Target::default_linker` selects `mold` for `powerpc64-unknown-linux-gnu` and `sparc64-unknown-linux-gnu`. ELFv1 enters through a `.opd` descriptor supplying the TOC. Neither `rust-lld` nor `mold` supports 32-bit SPARC, so `sparc-unknown-linux-gnu` uses GNU `ld` with `-m elf32_sparc -nostdlib`. Clang compiles 32-bit SPARC C and C++ with `-mcpu=v9` to match Rust's V8+ ABI, and [`clang/vfs.rs`](crates/cross-sysroot/src/clang/vfs.rs) aliases `gnu/stubs-32.h` and `gnu/lib-names-32.h` to Zig's 64-bit SPARC generated headers. SPARC64 uses the V9 stack bias and receives the loader's finalizer in `%g1`. 32-bit SPARC has no stack bias. Because SPARC `global_asm!` still requires `asm_experimental_arch`, the generator scopes `RUSTC_BOOTSTRAP` to each generated crate's `rustc` subprocess.
- **x86-64 sanitizers (`gnuasan`, `gnumsan`, `gnutsan`)**: These targets keep their Rust triples so `rustc` instruments Rust code and links the matching sanitizer runtime, while sharing the ordinary `x86_64-unknown-linux-gnu` sysroot at the requested glibc version. Building the sysroot uses `x86_64-unknown-linux-gnu`'s `core` so ASan does not insert redzones into the startup constructor table. Clang uses the ordinary GNU triple, adding `-fsanitize=memory` for `gnumsan` so native writes update MSan shadow memory, and searches `rt/sanitizer` headers extracted into the cache after its own headers so `libc++` and user code can include MSan headers even when Clang ships without compiler-rt. Standalone `gnumsan` executables link `rustc`'s MSan archive, Rust links supply their own copy, and shared objects rely on the loading executable's runtime. The default glibc version is 2.34 because prebuilt sanitizer runtimes call `sysconf(_SC_SIGSTKSZ)`. Older explicit pins trigger warnings in Cargo commands, `doctor`, and target-aware audits because ELF symbol versions cannot express a minimum `sysconf` argument.

### GNU/Hurd

The `i686` and `x86_64` GNU/Hurd ports share the glibc ABI reader, x86 startup assembly, and `libgcc_s` generator with Linux via [`crates/cross-sysroot/src/glibc/hurd.rs`](crates/cross-sysroot/src/glibc/hurd.rs). Both target glibc 2.41 with a GNU ABI note setting OS 1. Dynamic linkers are `/lib/ld.so` on i686 and `/lib/ld-x86-64.so.1` on x86-64. HTL `libpthread.so.0.3` and `librt` remain separate libraries, and the `libc.so` linker script groups `libc.so.0.3` with `libmachuser.so.1` and `libhurduser.so.0.3` under `AS_NEEDED` for Mach and Hurd RPCs.

Because upstream leaves the two RPC lists empty, [`scripts/build-hurd-pack.py`](scripts/build-hurd-pack.py) runs MiG against each target's Mach headers and glibc's `Machrules`, recording public and internal RPC calls, server dispatchers, and routine table sizes for [`scripts/cabi/gnu.py`](scripts/cabi/gnu.py). The `hurd` header pack part holds installed headers and notices, never target binaries.

To verify the RPC tables and build only the `hurd` part on x86-64 Linux (requires `gcc-multilib`, `flex`, `bison`, and `gawk`), run:

```sh
python3 -I scripts/build-hurd-pack.py YYYYMMDD OUT_DIR
```

Use a dedicated output directory. Pass `--update-abi` after changing source pins to refresh the four checked-in MiG inventories in `scripts/cabi/`, then regenerate `data/hurd-gnu.cabi` with `update-cabi.py gnu`. Build `tests/fixtures/hurd` with nightly and `rust-src` and run `hurd-probe` in a matching Debian GNU/Hurd VM to verify Mach port rights, Hurd `io_stat` parity across C and Rust in a thread, and panic unwinding.

### Linux musl

Standalone `cc` accepts `hexagon-linux-musl` as `hexagon-unknown-linux-musl` without adding it to the Rust target list. Compilation uses the pack's 32-bit headers. The driver rejects shared, dynamic and PIE link modes and opaque linker response files before preparing the static runtime.

[`musl/hexagon.rs`](crates/cross-sysroot/src/musl/hexagon.rs) overlays only regular files from Qualcomm's Hexagon port on musl 1.2.5, adds the Linux `fchmodat2` syscall number and builds the Hexagon assembly, complex arithmetic and integer-exponent power helpers from LLVM compiler-rt 20.1.8. The source cache verifies SHA-256 pins. The `musl-runtime` key includes the selected compiler path and version. Both builds use that compiler without ambient include paths. Object-only links can reuse the last selection for the same `CLANG` setting if discovery fails. `elf::Link` uses `crt1.o`, `libc.a` and `libcompiler_rt.a` instead of Rust startup files, builtins and unwinding libraries.

[`crates/cross-sysroot/src/musl.rs`](crates/cross-sysroot/src/musl.rs) supports two musl providers depending on whether `rustup` ships `rust-std` for the target.

[`musl::inventory`](crates/cross-sysroot/src/musl/inventory.rs) measures the selected target's installed `self-contained` files on request, without preparing a sysroot. It hashes each file and reads the base version from a unique `__libc_version` ELF data symbol in `libc.a`. Rust and compiler LLVM versions come from the selected `rustc -vV` probe. These observations do not identify patches, authenticate a distribution, or show which files an executable linked.

**Targets with prebuilt `rust-std`** use `rustup`'s `self-contained` musl files (`crt1.o`, `rcrt1.o`, `crti.o`, `crtn.o`, `crtbegin*.o`, `crtend*.o`, `libc.a`, `libunwind.a`):

- As on an installed musl system, `-lm`, `-lpthread`, `-ldl`, `-lrt`, `-lutil`, `-lcrypt`, `-lresolv`, and `-lxnet` resolve to empty archives placed after caller `-L` directories because `libc.a` contains them. The real `-lgcc_s` unwinder alias still precedes them.
- On 32-bit x86 and 32-bit ARM, `musl.rs` builds `libc_nonshared.a` with `__atomic_*` helpers (plus `__sync_*` and a weak EH personality routine on 32-bit ARM, and `__stack_chk_fail_local` on i386). The link driver appends it even under `-nodefaultlibs` or `-shared`.
- Links with `-shared`, and non-static links requesting `-lgcc_s` (`rustc`'s default on `riscv64gc`, `loongarch64`, and `powerpc64`, or explicit `-C target-feature=-crt-static`), link dynamically because a shared library must not embed `libc.a` and static musl has no `libgcc_s`. Every other link stays static.
- For dynamic links, `musl.rs` generates a stub `libc.so` from default-visibility symbols in `rustup`'s `libc.a`, using Alpine's SONAME convention `libc.musl-<arch>.so.1`. On big-endian `powerpc64` (which Alpine does not ship), the loader recognizes `libc.musl-ppc64.so.1` as itself like any `libc.*` SONAME. The link driver searches the stub directory ahead of `self-contained`, links executables with `Scrt1.o` and `--dynamic-linker=/lib/ld-musl-<arch>.so.1`, and resolves `-lgcc_s` to `self-contained/libunwind.a`. Output binaries depend only on `libc`, avoiding missing `libgcc_s` on minimal musl systems and preventing wheel repair tools on glibc hosts from bundling glibc's `libgcc_s`.
- On musl and OpenBSD, `cc` links that explicitly name `-lc++` or `-lstdc++` receive the same default unwinder as `c++` links.

**Targets without prebuilt `rust-std`** compile musl 1.2.5 and its startup objects from source at `-Os` via [`crates/cross-sysroot/src/musl/source.rs`](crates/cross-sysroot/src/musl/source.rs), link dynamically, and use the system `libgcc_s.so.1` (including for dynamic C++ unwinding):

- `musl/source.rs` implements the archive and startup object rules of the pinned musl `Makefile` using the active Clang driver and `ar.rs`. Review these rules and generated headers whenever bumping musl.
- Thumbv7 NEON uses ARMv7 hard-float with `-mthumb -mfpu=neon` and ARM EHABI unwind symbols. PowerPC SPE adds `-mspe` to the PowerPC triple and uses `/lib/ld-musl-powerpc-sf.so.1` instead of `/lib/ld-musl-powerpc.so.1`.
- On a source cache miss, `CARGO_PORTABLE_MUSL_SOURCE` can supply the SHA-256-pinned tarball locally. On cold offline builds or when a local archive is set, setup validates the musl source before compiling `rust-std` unless a cached runtime or sysroot already satisfies the build.

### OpenHarmony

[`scripts/ohos-pack.py`](scripts/ohos-pack.py) assembles the `ohos` header pack part from OpenHarmony's public musl headers and libc export map, its musl fork's architecture headers and startup sources, Linux UAPI headers, and LLVM `libunwind` sources. Separate ARM and LP64 symbol lists account for ARM EABI helpers and `time64` redirects.

[`crates/cross-sysroot/src/ohos.rs`](crates/cross-sysroot/src/ohos.rs) builds a link-only `libc.so` with sized data symbols, startup objects, nonshared helpers, and static `libunwind.a`. ARM EHABI requires unwind tables in `libunwind.a` itself so Rust can catch panics. On x86-64, Clang uses binary128 `long double`, so `compiler_rt.rs` supplies quad complex helpers without duplicating the atomic runtime.

`elf::Link::ohos` links dynamic PIE executables and shared libraries. Executables use `/lib/ld-musl-<arch>.so.1` (`arm` for ARMv7). Clang emits native ELF TLS rather than emulated TLS. C++ uses the musl configuration of the bundled static libc++ and libc++abi, followed by the platform's static unwinder. Empty archives for libraries folded into `libc` follow caller `-L` directories. Only runtime execution needs the OpenHarmony loader, and ELF auditing cannot verify OpenHarmony API-level availability.

### Android

[`crates/cross-sysroot/src/android.rs`](crates/cross-sysroot/src/android.rs) supports two backends selected by `CARGO_PORTABLE_ANDROID_BACKEND` (`ndk` by default, or `portable`). The NDK backend runs its Clang in `--driver-mode=g++` for C++ compilation and linking, including object-only links, so the NDK selects its own libc++.

**NDK backend (default for non-RISC-V targets)**:

- Requires `ANDROID_NDK_HOME` pointing at NDK r28 or newer, validated against `source.properties` and `meta/platforms.json` before Clang can silently clamp an out-of-range API level.
- Maps `arm`, `armv7`, and `thumbv7neon` to the NDK's `armv7a-linux-androideabi` toolchain and library directory.
- Dispatches `ar` and `ranlib` directly to the NDK's `llvm-ar` and `llvm-ranlib`, and queries the NDK driver with `--print-libgcc-file-name` for compiler-rt builtins.

**Portable backend (`CARGO_PORTABLE_ANDROID_BACKEND=portable`, mandatory for `riscv64-linux-android`)**:

- Rust standard library selection uses the bare `riscv64-linux-android` triple. The user-facing target still requires an explicit API level for sysroot selection and linking.
- [`scripts/build-android-sysroot.sh`](scripts/build-android-sysroot.sh) builds one link-only pack (`cross-sysroot-android-<date>.tar.xz`) from pinned AOSP and LLVM sources. For each ABI it builds static `libunwind.a` at the minimum API, then generates versioned stubs and Bionic startup objects for each API level (`21..=37`, or `35..=37` for RISC-V). [`scripts/android-api.py`](scripts/android-api.py) derives the audit table from those stubs.
- `CARGO_PORTABLE_ANDROID_SYSROOT` overrides the cached pack with a local build directory.
- Portable C++ uses the wrapper's Bionic root for both user code and the static libc++/libc++abi build. The runtime cache distinguishes the API level and sysroot path. `CXXSTDLIB` selects `c++` instead of cc-rs's NDK-only `c++_shared`.
- Portable `cc -r` passes only translated inputs and options to the linker. Final links search an empty `libgcc.a` after caller libraries to satisfy legacy `-lgcc` requests while Rust's `compiler_builtins`, `compiler-rt`, and `libunwind.a` supply runtime symbols.
- Final C links search the weak Rust personality archive (`libportable_personality.a`) after `compiler_builtins` for helpers such as RISC-V `__divti3`. The archive is cached per target outside the pack because the pack can be shared or read-only. Exported wrappers pin `runtime_root` for both this archive and `compiler-rt` so changing the caller's cache root does not alter link inputs. Older wrappers fall back to the embedded bundle's cache or the current cache.
- `riscv64-linux-android` starts at API 35, compiles with `-march=rv64gcv_zba_zbb_zbs -mabi=lp64d` and Bionic's `asm-riscv` headers, and links with `/system/bin/linker64` and 4 KiB pages, matching [AOSP's RISC-V configuration](https://android.googlesource.com/platform/build/soong/+/refs/heads/main/cc/config/riscv64_device.go). Rust's tier-three target uses the nightly `rust-src` `build-std` cache, and `prepare_for_targets` resolves the portable sysroot before building `std` using the same cache and local overrides as linking. Run `RUSTUP_TOOLCHAIN=nightly bash scripts/ci-android.sh riscv64` (optionally setting `CARGO_PORTABLE_ANDROID_SYSROOT`) to check C and Rust links, JNI exports, and API boundaries without a device.

### FreeBSD, NetBSD, and OpenBSD

[`crates/cross-sysroot/src/bsd.rs`](crates/cross-sysroot/src/bsd.rs) selects the newest CABI snapshot for the requested port that does not exceed the requested OS release. It generates versioned (`FBSD_1.x`) or unversioned stub DSOs, `libc_nonshared.a` (with `__atomic_*` grouped into `libc.so`), `Scrt1.o`, `crtbeginS.o`, and (on NetBSD) `crtendS.o` for `.eh_frame` registration.

Shared BSD rules:

- C compiles receive `-fPIE` because Clang defaults to non-PIC on BSD while executables link as PIE.
- Caller `-L` directories precede the sysroot.
- Native links search `libm` under `--as-needed` for compiler-rt complex division helpers. On x86 OpenBSD and DragonFly, `compiler-rt` also supplies x87 complex multiplication and integer powers.
- [`bsd/start.rs`](crates/cross-sysroot/src/bsd/start.rs) implements entry shims across FreeBSD (ARM, PowerPC), NetBSD (ARM, MIPS, PowerPC, SPARC64), and OpenBSD (PowerPC, SPARC64), while [`bsd/crt.rs`](crates/cross-sysroot/src/bsd/crt.rs) emits BSD ELF ABI notes and CRT objects. MIPS exports both `__start` and `_start` for `rust-lld`'s default entry point.

Family-specific behavior:

- **FreeBSD** ([`bsd/freebsd.rs`](crates/cross-sysroot/src/bsd/freebsd.rs)): FreeBSD 14+ calls `__libc_start1` (`FBSD_1.7`). Standalone `cc` and `c++` also accept x86-64 FreeBSD 13, with libc++ cached per target version. Its dynamic `_start` initializes `environ` if unset, derives `__progname`, registers the loader's cleanup with `atexit` and calls `exit(main(argc, argv, env))`. The loader runs constructors. Rust preparation checks the 14 minimum before cache lookup so a warmed 13 sysroot cannot bypass the restriction. `doctor` retains the same minimum.
  - FreeBSD 15 adds `libsys` and bumps `libutil` from `.so.9` to `.so.10`. `-latomic` and the `-lgcc` that `rustc` emits on `powerpc64le` resolve to empty archives because `compiler_builtins` supplies those helpers. ARMv6, ARMv7, RISC-V, and PowerPC ports build `std` from source. PowerPC enters Rust's C `_start` directly, while ARM passes stack arguments and loader registers through a shim. On RISC-V FreeBSD, instruction cache sync registers and invokes `MEMBARRIER_CMD_PRIVATE_EXPEDITED_SYNC_CORE` (running `fence.i` on active process CPUs), falling back to a local fence if rejected. FreeBSD 14's `sysarch` returns `ENOTSUP` and its RISC-V context switch executes `sfence.vma` rather than `fence.i`, so even a successful membarrier does not cover migration to a previously inactive CPU. JITs require CPU affinity and execution-side fences.
- **NetBSD**: Every port other than `x86_64` builds `std` from source. On SPARC64, the `libgcc_s` stub exports `__register_frame_info` and `__deregister_frame_info` at `GCC_3.0` so `mold` preserves `crtbeginS.o`'s weak imports for `ld.elf_so`. RISC-V snapshots start at NetBSD 11.0 (the default for `riscv64gc`), and RISC-V executables link with lazy binding because NetBSD's RISC-V `ld.elf_so` fails when eagerly binding a PLT slot to an undefined weak function.
- **OpenBSD**: All ports build `std` from source. On i686, `_start` reads `argc`, `argv`, and `envp` from the initial stack and passes `ld.so`'s cleanup pointer from `%edx` as the fourth argument to `___start` on a 16-byte aligned stack. The standard library imports `getexecpath` from the OpenBSD 8.0 snapshot. Rust's unwinder links a stub `libc++abi.so` exporting LLVM `libunwind`'s `_Unwind_*` routines, and `compiler_builtins` links `libcompiler_rt.a` containing `__atomic_*` and `__emutls_get_address` from [`rt/emutls.rs`](crates/cross-sysroot/src/rt/emutls.rs). `crtbeginS.o` defines `__guard_local`, which `ld.so` randomizes via `PT_OPENBSD_RANDOMIZE` (emitted by both `rust-lld` and `mold`). `rust-lld` links receive `-z nobtcfi` because `rustc` emits no IBT or BTI landing pads (omitted for SPARC64 `mold` links) and strip the host `/usr/lib` path added by `compiler_builtins`. Clang older than 21 crashes on OpenBSD's AArch64 stack guard, so AArch64 compiles pass `-fno-stack-protector`. RISC-V OpenBSD synchronizes the instruction cache via `sysarch`.

### DragonFly BSD

[`scripts/dragonfly-pack.py`](scripts/dragonfly-pack.py) builds the `dragonfly` header pack part from a pinned DragonFly 6.4.2 source checkout. It packages public headers, x86-64 `lib/csu` sources, upstream notices, and stub assembly and version scripts derived from `libc` and `libm` symbol maps plus other libraries' declarations. Because the symbol maps omit ELF types, the script records object sizes and marks `errno` and `_ThreadRuneLocale` as TLS. The unversioned `libpthread.so.0` stub prefers `libthread_xu` aliases over `libc`'s fallback thread routines. Even Rust-only links require this pack, so preparation resolves it before building `std`. The target suffix `.6.4` denotes the ABI rather than the patch release.

[`crates/cross-sysroot/src/bsd/dragonfly.rs`](crates/cross-sysroot/src/bsd/dragonfly.rs) builds the stub DSOs and compiles `lib/csu` startup files with Clang. `Scrt1.o` emits both DragonFly notes, initializes TLS, and asks `/usr/libexec/ld-elf.so.2` to run constructors. The `libc` stub references `environ` and `__progname` so executables export them. Rust links `libgcc_pic.a` for unwinding, built from `rust-src` by [`unwind.rs`](crates/cross-sysroot/src/unwind.rs). The sysroot cache key includes both the Rust version and pack version.

To reproduce the pack locally and test it in QEMU on Linux (requires `xorriso` and QEMU):

1. Build only the DragonFly pack into a dedicated directory using the date from `data.rs`. This command also writes `SHA256SUMS`. Pass `--dragonfly-source PATH` for a local checkout:

	```sh
	python3 -I scripts/build-header-pack.py --dragonfly-only YYYYMMDD DIR
	```

2. Set `CARGO_PORTABLE_DATA=DIR` and build `tests/fixtures/{dragonfly,hello,ctest}` with nightly for `x86_64-unknown-dragonfly` sharing one `--target-dir`.
3. Run the guest test against the release ISO. Only this test reads the ISO, and builds never inspect guest libraries or headers:

	```sh
	scripts/ci/test-dragonfly.sh dfly-x86_64-6.4.2_REL.iso TARGET_DIR/x86_64-unknown-dragonfly/debug
	```

### Haiku

Both x86 Haiku targets build `std` from source. [`crates/cross-sysroot/src/haiku.rs`](crates/cross-sysroot/src/haiku.rs) generates link-only DSOs from `data/haiku.cabi` (regenerated together with `data/haiku.LICENSE` via `python3 -I scripts/update-cabi.py haiku`) and the shared unwinder symbol list. C builds use the `haiku` header pack part derived from R1/beta6 sources. Neither path requires a Haiku installation. C++ and static executables are unsupported.

Haiku's `runtime_loader` calls `_start(argc, argv, env)` inside an `ET_DYN` image without `PT_INTERP`. `start_dyn.o` initializes `libroot`'s argument and thread state before calling `main`. Both executables and shared libraries export version and ABI markers from `init_term_dyn.o`, preserved even through `rustc`'s `cdylib` export filter. On hybrid x86 this selects modern `/boot/system/lib/x86` libraries over GCC 2. Haiku and NetBSD share `elf::frame_crt` to register `.eh_frame` with `libgcc_s`. Links against `libroot` also search `libc_nonshared.a` for wide atomics on both targets.

### illumos and Solaris

Zig carries no illumos or Solaris libc metadata, and Solaris 11.4 headers and libraries are closed source.

- **x86-64 and SPARC**: Use the illumos sysroot archive `20210501-e0b4275f34-v0` (the same archive Rust CI builds illumos `std` against). [`scripts/cabi/illumos.py`](scripts/cabi/illumos.py) (`python3 -I scripts/update-cabi.py illumos`) extracts functions, objects, weak bindings, and co-located data aliases from its amd64 dynamic symbol tables (`libc`, `libm`, `libsocket`, `libnsl`, and related libraries) into `data/illumos.cabi`, retaining `SUNWprivate` symbols referenced by headers (such as `__assert_c99` from `assert`). It reads the matching `libc/port/mapfile-vers` to separate amd64 and SPARC V9 exports, including `_Qp_*` quad-precision helpers and object versus function definitions of `__flt_rounds`. The `illumos` header pack part holds `usr/include`. For SPARC, Clang and bindgen search `include/sparcv9-illumos` first, populated from `uts/sparc` `install_h` lists at the sysroot's revision so register sets and stack layouts match V9.
- **ARM64 illumos**: Targets OmniOS Braich 151059, corresponding to [arm64-gate revision `1ba5fbc24a`](https://github.com/richlowe/illumos-gate/tree/1ba5fbc24a02c87b2b4d3e8d635d5af58338826e). [`scripts/illumos-arm64.py`](scripts/illumos-arm64.py) selects public headers from `head` and `uts/common` via package manifests and installs `uts/aarch64` headers into the separate `illumos-arm64` pack part (`--pack`). `scripts/cabi/illumos.py` evaluates the LP64 ARM mapfile branches into the `aarch64` target in `data/illumos.cabi`, using `libm.so.0` instead of `libm.so.2`. `-lposix4` resolves to `librt.so.1`, and `libc` supplies `-lssp` symbols. Neither generation nor compilation inspects a guest SDK or guest libraries.

[`crates/cross-sysroot/src/solarish.rs`](crates/cross-sysroot/src/solarish.rs) builds unversioned stub DSOs from `data/illumos.cabi`, `libgcc_s.so.1`, and `libc_nonshared.a` with `__atomic_*` helpers:

- `crt1.o` follows illumos's `usr/src/lib/crt`: `_start` passes `argc`, `argv`, and `ld.so.1`'s exit handler to `_start_crt`, which sets `_environ` and `___Argv`, calls `__fpstart` on x86 and ARM64, and calls `main`, while `ld.so.1` runs init and fini arrays. On SPARC, `argc` sits after the register window at `%sp + 2047 + 128` and `%g1` holds the exit handler. On ARM64, initial `SP` points to `argc`, `argv` starts eight bytes later, and `x2` holds the exit handler.
- `crt1.o` defines `_lib_version`, `__xpg4`, and `__xpg6` (matching GCC and Clang's `values-Xa.o` and `values-xpg6.o`), and the `libc` stub references them so executables export them dynamically for `libc` and `libm`. `crtbegin.o` defines `__dso_handle`.
- On ARM64, Braich's `libgcc_s` requires explicit unwind registration: `rust-lld` defines `__eh_start` at `ADDR(.eh_frame)` when linking `crt1.o`, which calls `__register_frame` before `main` so caught Rust panics do not abort. The [illumos guest fixture](tests/fixtures/illumos/README.md) exercises unwinding, `argv`, and C TLS across Rust threads.
- Solaris 11.4 runs binaries linked against these stubs using its backward-compatibility ABI. Solaris stubs add `__sysconf_xpg7` and `__xnet7_socket` for Rust's `libc` crate. A C function added to illumos after the Solaris fork still links for Solaris and fails at run time if Solaris lacks it.

Link and compile driver behavior:

- Translates `rustc`'s `-z ignore` and `-z record` to `--as-needed` and `--no-as-needed`.
- Uses `/usr/lib/amd64/ld.so.1` (x86-64), `/usr/lib/ld.so.1` (ARM64), or `/usr/lib/sparcv9/ld.so.1` (SPARC64), passes `--hash-style=sysv` (`ld.so.1` ignores `DT_GNU_HASH`), and links non-PIE executables to match `rustc`.
- Compiles C with `x86_64-pc-solaris2.11`, `aarch64-unknown-solaris2.11`, or `sparcv9-sun-solaris2.11`, adding `-D__illumos__` on illumos as illumos GCC does.
- `compiler-rt` supplies x87 `long double` complex multiplication, division, and integer powers. The driver adds `-lm` under `--as-needed` because `__divxc3` calls `fmaxl`, `logbl`, and `scalbnl`.
- Rejects C++ because `libc++` supports neither OS. `doctor` reports Clang for C only on both targets.

### macOS

Automatic Clang discovery resolves the `/usr/bin/clang` xcselect shim through `xcrun --find clang` without `SDKROOT` to avoid injected host includes and SDKs. Explicit `CLANG` overrides are left alone. Standalone iOS, like other targets, disables default Clang configuration files when supported.

[`crates/cross-sysroot/src/darwin.rs`](crates/cross-sysroot/src/darwin.rs) assembles a minimal SDK from Zig's `libSystem.tbd` (aliased as `libc`, `libm`, `libpthread`, `libdl`, `libinfo`, and `librpcsvc`), `SDKSettings.json`, and vendored `.tbd` framework and library stubs:

- Explicit macOS suffixes must meet the architecture floor. `MACOSX_DEPLOYMENT_TARGET` accepts a bare major and older versions for compatibility. A suffix takes precedence.
- Strips `arm64e.x1-*` entries from `targets:` lists so `rust-lld` in Rust 1.99 and older parses Xcode 27 `.tbd` files.
- On Apple Silicon, `compiler-rt` supplies `__divdc3` and `__divsc3` because the arm64 `libSystem` stub omits those complex division exports.
- [`scripts/update-macos-stubs.py`](scripts/update-macos-stubs.py) imports framework and `usr/lib` stubs from a checksum-pinned [osxcross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk) release (0BSD, built strictly from Apple's open source and public documentation). For seven frameworks it reads symbol introduction versions from the checksum-pinned source archive for the generator commit recorded in `OpenSDK.json`. It skips the Open SDK's `libSystem`, `libc++`, and `libc++abi` (C++ uses `cargo-portable`'s built `libc++`), maps `libresolv` to `libresolv.9` (because `resolv.h` renames symbols to `res_9_*`), adds Objective-C classes and a small set of private or renamed functions that crates import, and moves exports newer than default deployment targets (such as `kIOMainPortDefault`) into `data/macos-additions.json` so `darwin.rs` re-adds them only when the deployment target is high enough.
- SDK assembly and Mach-O audits share `darwin::framework_floor` for `UserNotifications` (10.14), `UniformTypeIdentifiers` (11.0), and `ScreenCaptureKit` (12.3).
- Frameworks land under `System/Library/Frameworks/<Name>.framework` and libraries under `usr/lib/<name>.tbd` (plus Open SDK aliases such as `libcurses.tbd`). Each stub is also written at its install name with a `.tbd` suffix so `rust-lld` resolves re-exported libraries such as AppKit and CoreFoundation. The cache key hashes the stub contents.

Host, linker, and SDK integration:

- An explicit `SDKROOT` replaces the generated SDK entirely. On macOS hosts, `SDKROOT` stays unset in the Cargo environment so host build scripts compile against Xcode's SDK. Any user `SDKROOT` is saved in wrapper `config`, and `rustc`'s `xcrun`-derived `-isysroot` is ignored during linking.
- On macOS hosts, `toolchain::lld_command` prepends the Rust toolchain's `lib/` directory to `DYLD_FALLBACK_LIBRARY_PATH` so direct `rust-lld` invocations in Rust 1.98.0 through 1.99.0 locate `libLLVM.dylib` (`rust-lang/rust#163947`).
- For linker-plugin LTO, [`link/darwin.rs`](crates/cargo-portable/src/link/darwin.rs) passes `-object_path_lto <output>.lto` unless the caller supplies a path or strips debug info, preserving native objects for `rustc`'s post-link `dsymutil` step. Because linker arguments cannot distinguish packed debug info from builds without debug info, both can leave `.lto` objects in the target directory.
- For `aarch64` and `x86_64`, `-fuse-ld=mold` selects `ld64.mold` (3.1.0+) through [`link/mold.rs`](crates/cargo-portable/src/link/mold.rs), sharing Darwin arguments, response files, and generated-SDK checks with `rust-lld` while omitting `-flavor darwin`. `rust-lld` remains the default and handles linker-plugin LTO.
- `universal2-apple-darwin` expands into `aarch64-apple-darwin` and `x86_64-apple-darwin`, reads Cargo's JSON `compiler-artifact` stream on `build`, and merges executables, `.dylib`, and `.a` outputs via `fat-macho` ([`universal2.rs`](crates/cargo-portable/src/universal2.rs)).
- [`crates/cross-sysroot/src/macos_sdk.rs`](crates/cross-sysroot/src/macos_sdk.rs) and [`macos_sdk/`](crates/cross-sysroot/src/macos_sdk) implement `cargo portable fetch-macos-sdk` in pure Rust: they fetch Apple's `.sucatalog` plist from `swscan.apple.com`, locate `CLTools_macOS*_SDK.pkg`, download the selected package from `swcdn.apple.com`, extract `MacOSX*.sdk` directly through `xar`, `pbzx`, and `cpio`, and store it under `cross_sysroot::cache`.

### Apple static libraries

[`crates/cargo-portable/src/commands/apple.rs`](crates/cargo-portable/src/commands/apple.rs) builds Rust `staticlib` crates for iOS, Mac Catalyst, tvOS, watchOS, and visionOS without macOS wrappers or an Apple SDK. It rejects unambiguous binary or dynamic library requests before setup while leaving workspace target selection to Cargo, filters out libraries produced for host build scripts before validating outputs, sets the platform deployment target environment variable, and isolates Cargo build directories by triple and deployment version.

### Windows GNU (`windows-gnu` and `windows-gnullvm`)

Standalone `<arch>-windows-gnu` selects UCRT like Zig. Full Rust triples retain their CRT, as do `w64-mingw32` and `w64-windows-gnu` prefixes (MSVCRT on x86 and x86-64, UCRT on ARM64).

Because `rustup` does not distribute `rust-mingw` on non-Windows hosts, [`crates/cross-sysroot/src/mingw/dist.rs`](crates/cross-sysroot/src/mingw/dist.rs) fetches the matching `rust-mingw` tarball from `static.rust-lang.org` and checks its `.sha256` file. Offline, `doctor` checks the same cached sysroot or local archives that the build requires (including separate i686 GNU startup objects), and preparation validates archive contents.

[`crates/cross-sysroot/src/mingw.rs`](crates/cross-sysroot/src/mingw.rs) handles the two ABI variants:

- **`windows-gnu`**: Compiles C with `-D__MSVCRT_VERSION__=0x600`, adds `__sys_nerr` and `__sys_errlist` compatibility shims, and synthesizes `__imp_*` pointer objects into `libmsvcrt.a` and `libmingwex.a` for symbols newer mingw-w64 headers mark `dllimport`. For `i686-pc-windows-gnu`, both `rust-mingw` and `crt2.o` and `dllcrt2.o` come from Rust 1.99 (the last release with working 32-bit `rust-mingw` and `crt2.o`), and `rustup`'s `rsbegin.o` and `rsend.o` are patched so DWARF panic unwinding works under `rust-lld`. The sysroot copies `libpthread.a` to MSYS2's `libwinpthread.a` because `rust-lld`'s MinGW driver does not process linker scripts.
- **`windows-gnullvm`**: Links UCRT and `libunwind` like `llvm-mingw`. Because Rust ships no `rust-mingw` for `i686-pc-windows-gnullvm`, that target takes only the i686 archives and `crt2.o` and `dllcrt2.o` from a SHA-256-pinned LLVM-MinGW UCRT release so startup objects match `libmingw32.a`'s private symbols. Those archives retain their original import pointers (a synthetic `__imp___fpreset` would make the startup wrapper jump to itself), while host tools, DLL runtimes, and LLVM-MinGW's `libc++` are skipped. Whenever a link names a Windows DLL import library missing from `rust-mingw`, `cross_sysroot::mingw_import_lib` builds `lib<name>.a` on demand with `rust-lld -flavor link /lib /def:` from preprocessed mingw-w64 `.def` files in the `windows` header pack part. An empty `libuuid.a` satisfies CMake's default `-luuid`.

On both MinGW variants, `-ldxguid` needs GUID data rather than DLL imports. When absent, Clang compiles `libdxguid.a` on demand by defining `INITGUID` before including the DirectX headers (`cross_sysroot::mingw_dxguid`).

### Windows MSVC (`windows-msvc`)

[`crates/cross-sysroot/src/msvc_sdk.rs`](crates/cross-sysroot/src/msvc_sdk.rs) and [`msvc_sdk/`](crates/cross-sysroot/src/msvc_sdk) implement `cargo portable fetch-msvc-sdk` in pure Rust, following `xwin`'s workflow:

- Reads Visual Studio's release channel (`aka.ms/vs/18/stable/channel`) and package manifest, then fetches per-architecture Visual C++ runtime VSIX zip packages (`Desktop` and `Store`) plus Windows SDK and Universal CRT MSI installers.
- Reads each MSI's `Directory`, `Component`, `File`, and `Media` tables with `msi` so only cabinets containing needed files are downloaded. Each MSZIP cabinet folder is inflated once front to back with `miniz_oxide` (avoiding `cab`'s per-file folder restarts across 1,600+ SDK headers).
- Verifies every payload against the manifest's SHA-256, skips debug CRT libraries and C++/WinRT headers, writes library files in lowercase with hard links for `Kernel32.lib` and `KERNEL32.lib`, and populates `cache/msvc-sdk/<crt>_<sdk>-<arch>` in `xwin splat` layout. After preparing all requested architectures, it atomically replaces `cache/msvc-sdk/current`. `CARGO_PORTABLE_MSVC_SDK` overrides `current`.
- When the downloaded catalog hash differs from the channel's SHA-256, [`msvc_sdk/signature.rs`](crates/cross-sysroot/src/msvc_sdk/signature.rs) verifies both signed documents and requires matching Visual Studio 18 release identities. The signed digest covers the original bytes through the comma before the trailing `signature` field, and the RSA signature covers the formatted `signInfo` and `keyInfo` contents. Verification pins Microsoft Root CA 2011 and requires a currently valid Microsoft Corporation code signing certificate, without countersignature lifetime extension or online revocation checks. This fallback never applies to VSIX, MSI, or cabinet payloads.
- `prepare` checks MSVC targets before warming any sysroot. Only online `prepare` with explicit `CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true` and no SDK override fetches a missing SDK, downloading all requested MSVC architectures together because `current` selects one version pair.

Compiler, linker, and architecture details:

- GNU-style MSVC links translate `-u symbol` into `/include:symbol` and skip unsupported grouped driver options together with their operands. Explicit `-Wl,` and `-Xlinker` options remain native linker arguments.
- **Compilers and headers**: `CC_<t>` and `CXX_<t>` both point to the `clang-cl` wrapper (invoking Clang with `--driver-mode=cl` so `cc-rs`, CMake, and build scripts agree on the frontend), while explicit `cargo portable cc` and `cargo portable c++` keep a GNU-style CLI. Compiles pass `--target=<arch>-pc-windows-msvc`, the five SDK include directories via `-internal-isystem`, a cached case-insensitive VFS overlay on non-Windows hosts, and `/MD` by default (or `/MT` with `+crt-static`). C++ uses Microsoft's STL, so `libc++` is not built and `CXXSTDLIB_<t>` stays unset.
- **Linkers**: `CARGO_TARGET_<T>_LINKER` points to the `lld-link` wrapper, which runs `rust-lld -flavor link` with `/Brepro`, `/ignore:4099`, the SDK `/libpath:` directories, and a separate case-insensitive library VFS overlay on non-Windows hosts. CMake invokes the same wrapper. GNU-style link lines such as `cc x.c -o x.exe` go through `cc` and translate into `lld-link` flags with `msvcrt` (or `libcmt`) and `oldnames` as default libraries and Windows response-file quoting.
- **Opt-in `mold-link`**: Both `lld-link` and `cc` accept `-fuse-ld=mold` on `x86_64-pc-windows-msvc`. [`cc/msvc/response.rs`](crates/cargo-portable/src/cc/msvc/response.rs) extracts linker selectors from `rustc`'s UTF-16 response files without applying GNU escaping to Windows paths. [`link/mold.rs`](crates/cargo-portable/src/link/mold.rs) probes `mold-link --version`. Because `mold-link` searches libraries case-insensitively, only `rust-lld` receives the library VFS overlay and `-flavor link` (compiles still use the header overlay). When `/manifestinput` is present, the driver exposes a versioned `llvm-mt` under its unversioned name on the `mold-link` child `PATH`.
- **ARM64EC**: `arm64ec-pc-windows-msvc` shares the `aarch64` SDK cache and requires hybrid libraries. [`discovery/msvc.rs`](crates/cargo-portable/src/discovery/msvc.rs) warns if `ucrt.lib` contains native ARM64 imports with no EC or x64 imports, and reports a missing manifest tool as optional. Clang targets ARM64EC and `/machine:arm64ec` separates EC links from ARM64X. The COFF archive index omits weak anti-dependencies in standard and BigObj members so fallback thunks do not shadow CRT imports, and archive rewrites discard any previous EC index.
- **CMake**: Build commands always export `CMAKE_TOOLCHAIN_FILE_<t>` and `CMAKE_GENERATOR_<t>=Ninja` for MSVC targets so `cmake-rs` does not search for Visual Studio and CMake gets `CMAKE_RC_COMPILER` and `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreadedDLL`.

### WASI and freestanding WebAssembly

- **Standalone freestanding C/C++**: [`cc/wasm.rs`](crates/cargo-portable/src/cc/wasm.rs) handles `wasm32-unknown-unknown` and the `cc`/`c++` alias `wasm32-freestanding` without preparing a sysroot or target `rust-std`. Clang uses `-ffreestanding -nostdlibinc -nostdinc++` and its builtin headers, ignores host configuration files and clears host C/C++ include environment variables. The `c++` driver selects `--driver-mode=g++`; `cc` also accepts C++ extensions and `-x` languages. Runtime-free defaults disable exceptions, RTTI and thread-safe static guards before explicit user flags. Source and object links forward explicit inputs and exports to `rust-lld -flavor wasm`, defaulting to `--no-entry` for final modules. There are no C++ library headers, default libraries or startup objects.
- **Freestanding WebAssembly**: [`commands/wasm.rs`](crates/cargo-portable/src/commands/wasm.rs) intercepts `wasm32-unknown-unknown` and `wasm32v1-none` before native target expansion, prepares `rustup` packages, and invokes Cargo with `rustc`'s default linker and target features. `wasm32v1-none` provides `core` and `alloc` without `std`. Neither target has a `Libc` entry, C wrappers, WASI imports, or an Emscripten SDK, and both must be built separately from wrapper-backed targets.
- **WASI**: `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip3`, and `wasm32-wasip1-threads` receive `cc`, `c++`, `ar`, `ranlib`, and `wasm-ld` wrappers using `wasi-libc` headers from the `wasi` pack part. `CARGO_TARGET_WASM32_WASIP*_LINKER` points to the `wasm-ld` wrapper in [`crates/cargo-portable/src/cc/wasi.rs`](crates/cargo-portable/src/cc/wasi.rs):
  - Pure-Rust and C-only links pass straight to `rust-lld -flavor wasm` (or sibling `wasm-component-ld` on WASIp2 and WASIp3) without invoking Clang.
  - When a link references `-lc++` or `-lc++abi`, the wrapper builds `libc++` and `libc++abi` once with `-fno-exceptions` (single-threaded on WASIp1, WASIp2, and WASIp3, and with POSIX threads enabled on `wasm32-wasip1-threads`) and prepends `-L <libcxx_dir>`.
  - Standalone `cc` and `c++` links use `wasm-component-ld` for WASIp2 and WASIp3 commands and `rust-lld -flavor wasm` otherwise, linking `rustup`'s `self-contained/crt1-command.o` and `libc.a` (plus `--import-memory`, `--export-memory`, `--shared-memory`, and `--max-memory=1073741824` on `wasm32-wasip1-threads`).
  - WASIp3 requires objects built for cooperative threading (Clang 23 works). `rustc` passes `--cooperative-threading` itself. Standalone links add it only for final commands so relocatable objects remain core Wasm.

### Fortanix SGX

`cargo portable build --target x86_64-fortanix-unknown-sgx` prepares the compiler's standard library and leaves linking to `rustc`'s `rust-lld`. This CLI-only route bypasses `Setup` because the Rust target provides its own enclave runtime and linker flags with no C sysroot or driver mapping. Output stops at the ELF binary prior to SGXS conversion and signing.

## Profile runtime

`rustc` links `profiler_builtins` under `-C profile-generate` and `-C instrument-coverage`, and `rustup` omits it wherever Rust's dist image builds without `--enable-profiler` (`rust-lang/rust#79556`).

[`crates/cross-sysroot/src/profiler.rs`](crates/cross-sysroot/src/profiler.rs) compiles LLVM's profile runtime from [`crates/cross-sysroot/src/rt/profile`](crates/cross-sysroot/src/rt/profile) using target header flags and the defines from `rust-src`'s `library/profiler_builtins/build.rs`, archives the objects, and compiles that crate's `#![no_core]` `lib.rs` with the active `rustc` (`RUSTC_BOOTSTRAP=1`). Because the crate needs no other Rust library, one build serves both prebuilt and source-built `std`. Cache entries are keyed by target spec (glibc headers vary by version) and `rustc -vV`.

- The shared rustflags resolver appends `-Lall=<dir>` whenever effective target rustflags (or global flags in a multi-target build) request profiling or coverage and the target `rustlib` directory has no `libprofiler_builtins-*`, so a newer `rustup` distribution that ships one wins automatically. Multi-target builds pass per-target profiler paths in Cargo `--config` arrays to preserve spaces and avoid masking build flags. `cargo portable env` exports profiler paths for flags active when `env` runs.
- Supported platforms are Linux, FreeBSD, NetBSD, illumos, and Solaris, which bound profile sections with `__start_` and `__stop_` symbols as `InstrProfilingPlatformLinux.c` expects. Because the raw profile format must match `rustc`'s LLVM counters, a `rustc` whose LLVM major version differs from the vendored sources fails with an error.
- On `powerpc-unknown-linux-gnu`, `rustup`'s profiler runtime contains BSS-PLT calls that crash inside a PIE linked with `rust-lld`'s secure PLT. The replacement is built before Cargo runs so `rustc` does not turn linker output into `linker_messages` warnings. When the linker wrapper sees the installed runtime on a PIE link, it passes `--remap-inputs` with a glob matching the hashed filename (including copies made in LTO temp directories). Check builds and non-PIE executables keep the installed runtime.

## Binary auditing

`cargo portable audit` performs static compatibility checks on built binaries and archives using `goblin` and `object`. The CLI parses each input file once, and [`commands/audit.rs`](crates/cargo-portable/src/commands/audit.rs) renders both single-file and recursive ELF reports. [`audit/resolver.rs`](crates/cargo-portable/src/audit/resolver.rs) resolves recursive `DT_NEEDED` graphs inside staged sysroots and re-exports legacy reporting functions from [`audit/report.rs`](crates/cargo-portable/src/audit/report.rs) for library callers.

### Format-specific checks

`doctor --project --native-prefix` checks the format and architecture of recognized ELF, Mach-O and COFF members in `.a` files, including short COFF imports. It warns if a member conflicts with the target or no native objects can be verified.

- **ELF** ([`audit/elf.rs`](crates/cargo-portable/src/audit/elf.rs), [`audit/elf/policy.rs`](crates/cargo-portable/src/audit/elf/policy.rs), [`audit/elf/android_elf.rs`](crates/cargo-portable/src/audit/elf/android_elf.rs)): Reads symbol version requirements via `goblin` and reuses the parser's `requires_interpreter` flag to distinguish a missing loader from static linking. Target checks reject foreign libc SONAMEs, excess glibc version requirements, and mismatched Android ABI markers. A bare `libc.so` alone does not identify a runtime. Standalone audits preserve explicit NetBSD and OpenBSD release pins so they can warn that unversioned libc symbols cannot prove a minimum OS release. Android ELF audits read symbol versions from `DT_VERSYM` even when section headers are stripped, and ignore imports already available at the ABI's baseline API.
  - `GLIBC_ABI_DT_X86_64_PLT`, `GLIBC_ABI_GNU_TLS` and `GLIBC_ABI_GNU2_TLS` count as mandatory glibc 2.43 requirements even for lazy binding. TLS relocations alone imply no version requirement. Version pins cover original releases without backports. Mandatory version failures take priority over relocation diagnostics.
  - For x86-64 Linux GNU pins below 2.36, unpatched glibc adds nonzero `GLOB_DAT` and eagerly bound `JUMP_SLOT` addends to resolved addresses. Like glibc, the audit treats a `DT_JMPREL` suffix of `DT_RELA` as PLT entries only. Lazy binding ignores the addend, so the audit warns about `LD_BIND_NOW` and `RTLD_NOW` instead of rejecting those slots. Addends alone do not change `min_glibc`.
- **Mach-O** ([`audit/macho.rs`](crates/cargo-portable/src/audit/macho.rs), [`audit/macho/deployment.rs`](crates/cargo-portable/src/audit/macho/deployment.rs)): Checks deployment floors and shares `darwin::framework_floor` with SDK assembly.
- **Apple static archives** ([`audit/apple.rs`](crates/cargo-portable/src/audit/apple.rs), [`apple_targets.rs`](crates/cargo-portable/src/apple_targets.rs), [`audit/ios.rs`](crates/cargo-portable/src/audit/ios.rs)): Inspects every Mach-O archive member. Modern objects identify the platform via `LC_BUILD_VERSION`. Legacy `LC_VERSION_MIN_IPHONEOS` maps ARM64 to device and x86-64 to simulator, while legacy ARM64 `LC_VERSION_MIN_TVOS` and `LC_VERSION_MIN_WATCHOS` identify devices. Each object must carry exactly one deployment load command, all members must resolve to one triple, and the highest deployment minimum must equal the build target (or not exceed the requested standalone audit target). `audit/ios.rs` restricts the public iOS API to iOS device and simulator archives.
- **PE** ([`audit/pe.rs`](crates/cargo-portable/src/audit/pe.rs)): Rejects direct imports of only the opposite MinGW runtime (`windows-gnu` expects MSVCRT, and `windows-gnullvm` expects UCRT). Static, mixed, or delay-load-only runtimes do not establish the ABI. For ARM64EC, audit reads `CHPEMetadataPointer` in AMD64 images using the load configuration's own size field even when the data directory reports a legacy size.

### Audit diffing (`audit --diff`)

`audit --diff` passes two same-format reports directly to [`audit/diff.rs`](crates/cargo-portable/src/audit/diff.rs) without running target policy or recursive resolution:

- Distinguishes executables from shared libraries and compares numeric runtime version floors per provider and version family. Text rendering names the provider and version or Android import, while `--json` preserves structured values.
- On Android, compares mandatory imports and loader features against the previous API floor separately from the declared API level.
- On Mach-O ([`audit/macho/diff.rs`](crates/cargo-portable/src/audit/macho/diff.rs)), compares known imports per architecture before applying deployment warning filters. Symbol diffs require symbol coverage on both sides, while framework loads come directly from load commands. When a previous Mach-O slice has no known macOS minimum, text output flags the incomplete comparison, and a newly known minimum alone does not count as a regression.

## Header pack, libc++, and caching

### Header pack distribution and mirrors

[`scripts/build-header-pack.py`](scripts/build-header-pack.py) builds split `.tar.xz` parts verified against `UPSTREAM_SHA256` (including upstream Zig tarballs and `libcxx.zig`), sharing verified downloads, `data.rs` pins, and archive creation through [`scripts/sources.py`](scripts/sources.py):

- **Zig-derived parts** (built without executing `zig`): `linux`, `darwin`, `windows`, `wasi`, `freebsd`, `netbsd`, `openbsd`, `libcxx`, and `libcxx18`.
- **Dedicated upstream parts**: `illumos`, `illumos-arm64`, `haiku`, `ohos`, `hurd`, and `dragonfly`.

Parts publish to GitHub Releases (`data-YYYYMMDD`) and match the SHA-256 pins in [`crates/cross-sysroot/src/data.rs`](crates/cross-sysroot/src/data.rs). Because `liblzma` output can vary across OS versions, pinned hashes are generated and verified on `ubuntu-24.04` via [`scripts/check-header-pack.sh`](scripts/check-header-pack.sh). [`.github/workflows/zig-update.yml`](.github/workflows/zig-update.yml) runs [`scripts/check-zig-update.py`](scripts/check-zig-update.py) weekly on `ubuntu-24.04` to detect new Zig releases, refresh upstream hashes and vendored data, verify the rebuilt pack, and open a PR.

Release packaging and download rules:

- Pull requests build and verify the pack on Ubuntu 24.04 before running workspace tests and packaging binaries. The Release workflow stages Linux and Darwin tarballs with [`scripts/download-headers.py`](scripts/download-headers.py) and uses local `libc++` sources for the cold C++ smoke test. Tag builds fetch published release assets, so publish new packs before merging updated pins. Both paths verify Linux and Darwin digests before compiling with `embedded-headers`. Neither archive is checked into the source crates. On first use, each embedded part unpacks into the same cache directory as a verified download, while explicit local data and mirror settings take precedence and non-embedded parts still download on demand.
- For local `CARGO_PORTABLE_DATA` tarballs, the cache records the extraction directory name by file identity so warm compiles skip reading compressed bytes. Extraction still keys by content digest, letting a matching local tarball warm the download cache for offline builds.
- The shared HTTP agent enforces 30-second DNS and connection timeouts and 60-second read and write timeouts, including macOS SDK range requests and self-update, with no overall transfer cap.
- Self-update checks the install receipt and downloads the archive with `fetch_checked` before verifying its GitHub build attestation. `--skip-attestation` replaces only that verification with a warning. Both paths extract the checksum-checked bytes and check the executable version before replacement.
- `CARGO_PORTABLE_DATA_URL` accepts comma-separated mirror base URLs. `download::fetch_any_verified` tries mirrors in order, rejecting any checksum mismatch and falling back to the next URL unless `CARGO_PORTABLE_DATA_UNVERIFIED=1` is set for custom packs.

### `libc++` and `libc++abi`

[`crates/cross-sysroot/src/libcxx.rs`](crates/cross-sysroot/src/libcxx.rs) compiles `libc++` and `libc++abi` in parallel with the active Clang. Clang 16 through 19 and Apple Clang 15 through 16 use `libcxx18` from Zig 0.13.0, compiled as C++20. Newer compilers use `libcxx`, compiled as C++23. Both user code and the runtime share the same pack headers and configuration. The cache keys archives by part name, target, pack version, and Clang version.

### Cache layout, invalidation, and pruning

Every cache entry in [`crates/cross-sysroot/src/cache.rs`](crates/cross-sysroot/src/cache.rs) builds inside a temporary directory under a file lock and renames atomically into place.

- [`crates/cross-sysroot/build.rs`](crates/cross-sysroot/build.rs) hashes `crates/cross-sysroot/src` into `CROSS_SYSROOT_SRC_HASH` using `/`-normalized relative paths across hosts. All unit tests live in `tests/` directories or `tests.rs` modules, which `build.rs` skips so test edits do not invalidate cached sysroots.
- Managed namespaces include `rust-std`, `musl-runtime`, and `sources` entries with ownership receipts. MinGW and musl cache keys include the Rust commit date when available, and musl separates `rustup` and source-built standard libraries.
- Neither removal path recreates missing publication locks. Prune skips those entries. Clean waits for existing locks. Both commands report individual entry errors and finish processing other entries before exiting nonzero.
- [`crates/cross-sysroot/src/cache/prune.rs`](crates/cross-sysroot/src/cache/prune.rs) identifies obsolete single `VERSION` pairs in generator-keyed namespaces and older dated `data` parts while keeping newer releases and opaque keys. `Entry::try_prune` acquires the sibling publication lock without blocking and rechecks the receipt before measuring or deleting a tree. Because cache hits take no lock, run pruning between builds, especially when sharing one cache root across versions.

## CABI v2 snapshot format and generators

[`scripts/update-cabi.py`](scripts/update-cabi.py) dispatches to a source module under `scripts/cabi/` and writes one database per family (`linux-gnu`, `hurd-gnu`, `freebsd`, `netbsd`, `openbsd`, `illumos`, `haiku`) using the shared encoder in [`scripts/cabi/codec.py`](scripts/cabi/codec.py). Repeat `--mirror` to try alternate download roots in order. Pass `--check` to regenerate in memory and compare unpacked header and inflated body bytes across zlib implementations without modifying checked-in files.

See [`docs/reference/cabi.md`](docs/reference/cabi.md) for the complete byte-level specification. In `cross-sysroot`:

- The uncompressed header (at most 64 KiB) stores `CABI`, version `2`, header byte length, family, sorted targets, sorted numeric release triples, and a target-major support bitmap (each target row is `ceil(releases / 8)` bytes, release 0 in bit 0, unused bits zero). Callers reject unsupported target and release pairs without inflating the zlib body.
- `cabi/body.rs` transposes coverage rows back to contiguous masks, decodes each variant chain once, validates assignments against library presence, and verifies storage groups (each shared storage ID requires at least two members of the same kind and positive size per covered cell before family filtering). `cabi/asm.rs` allocates backing storage for the first surviving member of each storage ID.
- The sysroot cache key hashes the selected `.cabi` database. The codec performs exact lookups only, while each family owns target aliases, release selection, and stub filtering.
- Stub builders name temporary Rust crates `stub_<library>` so parallel jobs never collide with startup or unwinder files, restricting library keys to ASCII identifiers without `.` or `$`. FreeBSD strips private symbols before validating assembler tokens.

Run `python3 -I scripts/tests/test_cabi.py` to test the encoder against shared fixtures (comparing inflated bytes across zlib versions). Regenerate fixtures only for deliberate format changes with `--write-fixture`, then run `cargo test --locked -p cross-sysroot cabi` to check Rust selection and malformed input rejection.

### GNU libc and Hurd

`uv run scripts/update-cabi.py gnu` builds `data/linux-gnu.cabi` and `data/hurd-gnu.cabi` from the release tarballs pinned in [`scripts/cabi/glibc.sha256`](scripts/cabi/glibc.sha256) and the packages below. Install `rpm2cpio`, `cpio` and `dpkg-deb` first. Pass `--mirror file:///path/to/glibc` for a local mirror containing the tarballs and packages, or repeat `--mirror` for separate directories. Append `--check` to verify the snapshots.

- For 2.12 through 2.16, `legacy_snapshot` in [`scripts/cabi/gnu.py`](scripts/cabi/gnu.py) reads numeric GLIBC definitions, defaults, bindings and alias storage from eight x86-64 DSOs per release. The SHA-256-pinned packages come from CentOS 6.0, Ubuntu 11.04, openSUSE 12.1 (2.14.1 for the 2.14 ABI), Fedora 17 and Fedora 18, respectively. The generator never installs, executes or ships package code. Early source lists are incomplete, and filtering the 2.17 snapshot by version would miss changes such as the older default for `__secure_getenv`.
- The Linux matrix covers all 21 ABI keys in `gnu_arch.rs` from glibc 2.17 through 2.44, subject to Rust floors (more restrictive aliases still enforce their own floors). Reading every release's own `.abilist` files (including pre-2.23 grouped files and the older `ports/` tree) preserves library moves such as `pthread_sigmask` moving from `libpthread` to `libc` in 2.32. PowerPC64 ELFv2 lists first appeared in 2.19, so 2.17 and 2.18 cells are derived by filtering those lists to the requested version.
- Because `.abilist` files omit weak bindings and default markers, the generator defaults to marking the newest numeric version per library and symbol as default, then applies two rule modules:
  - [`scripts/cabi/compat.py`](scripts/cabi/compat.py) clears default bits on compatibility-only aliases using the pinned SunRPC version map, string inline definitions, and scoped per-library, release, and ABI overrides. Scope each rule by the first release where glibc made the definition compatibility-only, not the original version label or a distro backport. For example, `cfree@GLIBC_2.2.5` on x86-64 drops its default in 2.26, and optional obsolete SunRPC exports remain available before 2.32.
  - [`scripts/cabi/bindings.py`](scripts/cabi/bindings.py) restores known weak Linux definitions after default selection, leaving unknown bindings strong. Verify every rule against the pinned glibc source, architecture overrides, included headers, hidden aliases, and version macros:
    - From 2.26, `libc_hidden_def` makes `read` strong while `write` stays weak.
    - Keep rules scoped to the defining library. `dlvsym` is weak in `libdl` and strong in `libc` after the 2.34 merge.
    - Check long double symbols against `LONG_DOUBLE_COMPAT_VERSION` and port-specific implementations. On s390x, `acoshl` has a versioned strong default, `canonicalizel` is weak, and `expl@GLIBC_2.2` is weak while `expl@@GLIBC_2.4` is strong. On `powerpc64le`, `acoshl` starts at 2.17 so the alias macro picks a weak definition, while IBM `asinhl` calls `long_double_symbol` directly and stays strong.
    - Check included headers as well. `libc-lockP.h` weakens public `pthread_setcancelstate` through 2.22 and the internal name from 2.23. On x86-64 in 2.43 and 2.44, `stackinfo.h` includes `link.h` while `pthread_atfork_compat.c` renames `__pthread_atfork` to `__dyn_pthread_atfork`, reaching the compatibility symbol without making it default.
- Port overrides require building `.os` objects with the port's glibc Makefiles to inspect versioned aliases at release boundaries:
  - SPARC32 keeps default `__sqrtl_finite` in `e_sqrtl.c`.
  - PowerPC32 retains `libgcc-compat.S` helpers and `_mcount` as compatibility-only, versions `makecontext` and `chown` directly, and stops weakening `lchown` in 2.21.
  - Both PowerPC32 and SPARC32 have weak `isinfl@GLIBC_2.0`, but at `GLIBC_2.4` PowerPC32 weakens `__isinfl` while SPARC32 weakens `isinfl`. On both ports, old `expl` and `vasprintf` versions become weak in 2.29 and old `strtold_l` becomes strong in 2.43.
  - MIPS N64 uses separate `stat64` implementations for `globfree64` from 2.27 and for `ftw64` and `fts64_*` through 2.43 (switching to weak aliases in 2.44), versions `posix_fadvise64` directly, and weakens floating-point environment aliases in 2.21 despite their `GLIBC_2.2` label.
- Additional GNU symbol policy rules:
  - `pthread_atfork` remains compatibility-only on Linux and Hurd so new links bind the DSO-aware nonshared wrapper.
  - On Linux, 32-bit file I/O names such as `open64` retain their `GLIBC_2.1` defaults when `libpthread`'s `GLIBC_2.2` aliases merge into `libc`.
  - On s390x, glibc 2.20 reverted the 2.19 jump buffer change, restoring `GLIBC_2.2` defaults for affected jump and context functions and `GLIBC_2.11` for `__longjmp_chk`.
  - From 2.22, `libpthread`'s `longjmp` and `siglongjmp` are compatibility-only except on PowerPC where `pt-longjmp.c` still defines VMX-aware defaults.
  - Absolute markers, GCC unwinder symbols, and legacy Hurd CThreads entries are skipped. From 2.34, Linux snapshots omit `libpthread`, `libdl`, `librt`, and `libutil`, which the stub builder supplies as empty archives.
- Co-located data aliases and alignment: GNU and BSD stubs assign aliases such as `environ` and `__environ`, `sys_errlist` and `_sys_errlist`, `sys_nerr` and `_sys_nerr`, and NetBSD's `tzname` and `_tzname` and `_C_ctype_` and `_C_compat_bsdctype` the same storage address so linkers emit copy relocations for both names in non-PIC executables. BSD extraction groups ordinary section definitions by section, address, kind, and positive size. GNU ABI lists lack addresses, so `gnu.py` matches explicit pairs by version (`sys_nerr` and `_sys_nerr`) or a unique same-kind, same-size candidate (`signgam` and `__signgam`), failing on ambiguity. Stub DSOs emit version scripts containing only the labels they define, and align 8-byte objects to 8 bytes (even on 32-bit targets) and objects of 16 bytes or more to 16 bytes because linkers infer copy alignment from stubs (for example, x86-64 `tzset` can write both `__tzname` pointers with one aligned instruction).
- Hurd snapshots use the glibc pin and architectures from `build-hurd-pack.py`, keep HTL `libpthread` and `librt`, and load the four checked-in MiG inventories in `scripts/cabi/`. `Machrules` emits each public RPC as a weak alias of `__call`, and routine tables are unversioned objects with target-specific sizes.

#### Verifying Linux stubs against real glibc runtimes

Run `uv run scripts/check-glibc-abi.py STUB_DIR RUNTIME_LIB_DIR` (pointing both paths at directories containing files named by SONAME) to compare generated Linux DSOs against real glibc builds. The check covers numeric `GLIBC_*` exports, treats IFUNCs as functions, verifies co-located alias storage (`alias`), and exits 1 on any difference. `--verbose` prints affected symbols (`compat-only` flags a stub default missing from the runtime's default set, and `default` flags a default version mismatch) and annotates known differences with `[known: ...]`, which still exit 1.

- [`scripts/cabi/glibc_comparison.py`](scripts/cabi/glibc_comparison.py) records 90 known binding differences: 87 CentOS 7 backports (17 `libc` exports across five ports plus `pthread_once` in both x86 `libpthread` builds) and 3 Debian ARMv7 assembly choices (`stpcpy` in 2.31 and 2.41, `ffs` in 2.31). Every entry requires an exact runtime GNU build ID and a strong stub matching an otherwise identical weak runtime export.
- The `glibc-abi` CI job runs `uv run scripts/check-glibc-abi.py --pinned target/debug/cargo-portable` after `cargo build --locked` on Linux with the job's nightly toolchain, targets, `rust-src`, and SPARC linker. [`scripts/cabi/glibc-runtimes.sha256`](scripts/cabi/glibc-runtimes.sha256) pins immutable Debian Snapshot and RPM URLs plus SHA-256 digests verified before unpacking. Packages are never installed or executed.
- Pinned mode checks the full DSO set per release and requires the exact 143 entries in [`scripts/cabi/glibc_references.py`](scripts/cabi/glibc_references.py): the 90 bindings above, 50 CentOS 7 `libresolv` compatibility defaults, and 3 CentOS 7 symbol-presence differences. New, changed, or disappearing differences all fail CI. Always review `--verbose` against upstream and distro sources before updating expectations, and never regenerate expectations from the stubs under test.

### FreeBSD release sets

`uv run scripts/update-cabi.py freebsd` builds `data/freebsd.cabi` from `https://archive.freebsd.org/old-releases` (or `--mirror` with the same layout). [`scripts/cabi/freebsd.sha256`](scripts/cabi/freebsd.sha256) pins `base.txz`, `lib32.txz`, and ARM `GENERICSD.img.xz`. The script reads UFS images via `pytsk3` without mounting or executing them. Allow 5 GiB of temporary disk space for one expanded image.

- The 13.0 snapshot uses only `amd64/amd64/13.0-RELEASE/base.txz`, pinned from the release `MANIFEST`. Its highest public version is `FBSD_1.6`.
- 14.0 and 15.0 snapshots use the armv7 hard-float image for the shared ARM key rather than a separately verified ARMv6 image. In 15.0, i386 and 32-bit PowerPC libraries come from amd64 and powerpc64 `lib32.txz` with `ld-elf32.so.1` from the parent base set.
- The shared BSD reader in [`scripts/cabi/bsd.py`](scripts/cabi/bsd.py) preserves `DT_SONAME`, ELF version labels (including private ones), compatibility aliases, default bits, weak bindings, `STV_PROTECTED`, co-located data aliases, and TLS sizes, turning IFUNCs into link-only functions.
- From FreeBSD's private namespace, only `libc`'s `__sys_writev` and `__sys_fsync` are exposed (for `snmalloc`). Snapshots also include `libgeom`, `libkvm`, `libmemstat`, `libprocstat`, `libdevstat`, and (from 15.0) `libsys`.

### OpenBSD release sets

`uv run scripts/update-cabi.py openbsd` builds `data/openbsd.cabi` without Zig or an OpenBSD build. [`scripts/cabi/openbsd.sha256`](scripts/cabi/openbsd.sha256) pins `baseNN.tgz` for all seven ports at 7.8, 7.9, and 8.0 (roughly 6 GiB total, with `--mirror file:///path/to/OpenBSD` for local verified copies). To add a release, copy each port's `baseNN.tgz` digest from its official `SHA256` file along with its path relative to `https://cdn.openbsd.org/pub/OpenBSD/`.

The generator reads dynamic exports from `libc`, `libm`, `libpthread`, `libutil`, `libexecinfo`, and `ld.so` with `pyelftools`, skipping linker boundary markers and treating SPARC64 `libc`'s untyped `_mcount` as a function (any other untyped export requires manual review). Run `cargo test -p cross-sysroot openbsd_cabi` to test 7.8 through 8.0 `libc` and `libutil` deltas offline.

### NetBSD release sets

`uv run scripts/update-cabi.py netbsd` builds `data/netbsd.cabi` from 10.1 (NetBSD archive) and 11.0 and 11.1 (NetBSD CDN), sharing [`scripts/cabi/bsd.py`](scripts/cabi/bsd.py). Verify new sets against upstream `binary/sets/SHA512` before adding SHA-256 digests and `NetBSD-X.Y/` paths to [`scripts/cabi/netbsd.sha256`](scripts/cabi/netbsd.sha256).

- ARMv6 and ARMv7 stay separate because only ARMv6 exports `__cpu_simple_lock`. Both 32-bit x86 Rust targets use the `i386` set. RISC-V starts at 11.0.
- `mipsel` uses the O32 soft-float libraries and loader from `evbmips-mips64el` (`base.tgz` in 10.1, `base32.tgz` in 11.x) because native `evbmips-mipsel` is hard-float and includes 15 extra atomic helpers absent from soft-float `libc`.
- Run `cargo test -p cross-sysroot netbsd_cabi` to verify the snapshot matrix offline.

## Maintaining data and upstream risks

- **Darwin metadata**: Run `scripts/update-data.py <zig version>` to verify the Zig tarball against `UPSTREAM_SHA256` and refresh `libSystem.tbd` and `SDKSettings.json`. CABI snapshots update independently via `scripts/update-cabi.py`.
- **Upstream Rust issues to monitor**:
  - `rust-lang/rust#163942`: moving MinGW CRT objects into `rust-mingw`.
  - `rust-lang/compiler-team#993`: switching `windows-gnu` from MSVCRT to UCRT.
  - `rust-lang/libc#5507`: 64-bit `time_t` default on 32-bit Linux targets below glibc 2.34.
  - `rust-lang/rust#149175`: `self-contained` directory layout reorganization.

## Testing

[`scripts/check-standalone.py`](scripts/check-standalone.py) is an [opt-in Linux corpus](scripts/README.md#standalone-corpus-opt-in-linux) outside Cargo and CI. It verifies SHA-256 pins before extraction and uses standalone target-prefixed tools to build zlib, libpng against that zlib, curl without TLS, fmt with CMake and Ninja, and SQLite with its own math library detection. Each executable must pass `audit --target aarch64-unknown-linux-gnu.2.17` before QEMU checks its output.

[`scripts/ci-test.sh`](scripts/ci-test.sh) builds and runs the end-to-end fixtures in `tests/fixtures/` and `tests/corpus/`. Every executed binary must exit 0 and match the expected output in [`scripts/ci/run-fixture.sh`](scripts/ci/run-fixture.sh), shared by [`scripts/ci/bsd-run.sh`](scripts/ci/bsd-run.sh).

### End-to-end fixtures and integration suites

- `hello`: Pure Rust built with no C toolchain on `PATH`.
- `rustlib`: `linkme` and `inventory` registries, a `cdylib` loaded via Python `ctypes`, a `cargo test` binary, and a freshness check verifying host artifacts do not rebuild across target switches.
- `ctest`: `ring` and bundled SQLite compiled via `cc-rs`.
- `cpptest`: C++ with `libc++`, exceptions, threads and TLS, and a host-C build dependency (`hostc`).
- `cdriver`: One-step `c++` compilation (including `#include <Windows.h>` on MinGW to test the case-insensitive VFS overlay) and CMake via `env --cmake` (including a `find_path(stdio.h)` check against host header leaks).
- `bindgen`: Automatic glibc flags and explicit `env --bindgen` on other targets, verifying C and Rust agree on a libc-dependent type size, pointer width, and `<Windows.h>` parsing under `libclang` on Windows.
- `sysdeps`: `libz-ng-sys` (CMake) and `tikv-jemalloc-sys` (Autoconf).
- `wasic`: C via `cc-rs`, one-step `cc`, and one-step `c++` (`wasicpp`) for `wasm32-wasip1` and `wasm32-wasip2`, run under Wasmtime in Linux CI.
- [`crates/cargo-portable/tests/binary_format/`](crates/cargo-portable/tests/binary_format): Host-independent integration tests inspecting built ELF (`PT_INTERP`, `DT_VERNEED`, SHA-1 `NT_GNU_BUILD_ID`), PE (`TimeDateStamp == 0`, `<Windows.h>` VFS overlay), and Mach-O (`LC_BUILD_VERSION` or `LC_VERSION_MIN_MACOSX`) headers directly with `object`.
- [`tests/corpus`](tests/corpus): Nightly real-world `-sys` crate suite (`aws-lc-rs`, vendored `openssl-sys`, `zstd-sys`, `bzip2-sys`, `libgit2-sys`, and glibc ABI probes) run by [`.github/workflows/nightly.yml`](.github/workflows/nightly.yml) across glibc, musl (including `i686-unknown-linux-musl`), macOS, FreeBSD, and the extended Linux C/C++ architecture matrix (`powerpc`, `powerpc64le`, `s390x`, `riscv64gc`, `loongarch64`, `armv5te`). The glibc probes build for 2.17, 2.33, and 2.34, and `ci-test.sh run` verifies expected bindings: `__xstat` before 2.33, `stat@GLIBC_2.33` from 2.33, `pthread_create`/`dlsym`/`timer_create@GLIBC_2.34` with no `libpthread`/`libdl`/`librt` from 2.34, and `_TIME_BITS=64` (`__stat64_time64`, `__clock_gettime64`, `__fcntl_time64`) on 32-bit targets from 2.34.
  - Nightly sets `CI_LINUX_3_10` to the host-built [seccomp launcher](scripts/ci/linux-3.10.c). After the native x86-64 glibc 2.17 corpus passes, it reruns the same CentOS 7 copy with post-3.10 syscall numbers returning `ENOSYS` and `MADV_FREE` returning `EINVAL`. Failures warn only. This probes metadata and entropy fallbacks, not kernel compatibility. It never filters QEMU.
- `ci-test.sh pgo`: Builds `hello` with `-C profile-generate` on targets whose `rustup` `std` omits `profiler_builtins`. Linux runs the binary under `qemu-user`, merges profiles with `llvm-profdata merge`, and verifies that the `-C profile-use` rebuild produces no warnings under `-pgo-warn-missing-function`. `scripts/ci/bsd-run.sh` verifies that BSD, illumos, and Solaris binaries emit a profile.
- **MinGW startup object check**: `ci-test.sh build` inspects the `crt2.o` and `dllcrt2.o` used by every `windows-gnu` and `windows-gnullvm` link (either the prepared sysroot copy on i686 or `rust-std`'s `self-contained` copy) to confirm they are COFF objects matching the target machine.
- **Nightly Rust canary**: A non-blocking nightly job builds and runs a subset of fixtures with nightly Rust to catch link-line and `rust-std` layout changes early.

### PR CI matrix

[`.github/workflows/ci.yml`](.github/workflows/ci.yml) cross-builds on Linux, macOS, Windows, `linux-zig`, and `windows-zig`, then executes every host's artifacts on Linux (`qemu-user` with CentOS 7's `ld-2.17.so` for glibc 2.17), macOS (native and Rosetta), Windows (native plus 32-bit Python for i686 `cdylib`), and FreeBSD, NetBSD, OmniOS, and Solaris 11.4 QEMU VMs (`scripts/ci/bsd-run.sh`).

Before executing any glibc binary, the Linux run job validates it with `cargo portable audit --target <target>` so wrong-architecture outputs or binaries needing a newer glibc fail before execution. The run job reuses the `cargo-portable` binary built by the Linux build job, building one locally if that job failed.
