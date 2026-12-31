---
icon: lucide/terminal
---

# CLI reference

Complete reference for `cargo portable` subcommands, options, exit behavior, and JSON output schemas. Subcommands are grouped to match `cargo portable --help`.

## Cargo build subcommands

```text
cargo portable <build|check|clippy|test|run|rustc|doc|install|bench> [options] [cargo args]
cargo portable <other cargo subcommand> [subcommand words] [--target <target>] [args]
```

Short aliases `b` (`build`), `c` (`check`), `t` (`test`), and `r` (`run`) are supported. A `rustup` toolchain selector precedes `portable` (for example `cargo +nightly portable build`). Without `--target`, Cargo subcommands pass through unchanged without cross-compilation setup. Arguments after `--` pass through unchanged.

For `cargo portable metadata --filter-platform`, supported glibc and BSD version suffixes are stripped before Cargo queries `rustc`.

| Option | Applies to | Description |
| --- | --- | --- |
| `--target <spec>` | All Cargo subcommands | Target triple with optional glibc, BSD, macOS, or Apple platform deployment suffix. Repeatable where Cargo supports multiple targets. [Apple static library targets](targets.md#ios-static-libraries) support `build` with one target only. |
| `--native-prefix <dir>` | Cargo build subcommands | Add a target dependency prefix (`include`, `lib`, `lib64`, `pkgconfig`) for a single target without replacing the sysroot. |
| `--pixi[=<environment>]` | `run`, `test` | Install a locked Pixi environment as the native prefix for one Linux glibc target listed below. Mutually exclusive with `--native-prefix`. |
| `--isolated` | `build`, `b` | Separate artifacts into `target/cargo-portable/isolated/<targets>/` so builds with different version pins do not overwrite one another. |
| `--audit` | `build`, `b` | Audit every executable and shared library reported by Cargo after the build succeeds. Diagnostics go to stderr; returns nonzero if any check fails. |
| `--sbom` | `build`, `b` | Write a [linked runtime SBOM](#cargo-portable-sbom-artifact) beside each Linux GNU or musl executable and shared library linked with rust-lld. |
| `--runner <qemu\|wine\|wasmtime>` | `run`, `test` | Execute a single target through the named emulator on `PATH`. Existing Cargo runners take precedence. |
| `--runtime <root>` | `run`, `test` | Target root directory containing loader and shared libraries for QEMU (`QEMU_LD_PREFIX`). Overrides automatic glibc runtime selection. |

`--pixi` searches upward from the Cargo manifest directory or the working directory for `pixi.toml`. It requires an adjacent `pixi.lock` and Pixi 0.87 or later (`PIXI_EXE` or `pixi` on `PATH`). It matches the target's Pixi platform subdirectory, preferring single-platform environments, then environments named after their platform. Ties require an explicit environment. The target's glibc version selects the QEMU runtime independently of Pixi's virtual packages.

`pixi install --locked` rejects stale locks. Cargo offline mode also sets `PIXI_OFFLINE=true` for Pixi. The environment stays inactive. Its prefix supplies target headers and libraries, without changing the host's `PATH`.

For Linux glibc targets, `--runner qemu` selects the first available runtime in this order. QEMU itself must be on `PATH`.

1. An explicit `--runtime` overrides discovery. An invalid root causes an error.
2. With `--pixi`, the selected environment's `sysroot_<subdir>` package must match the target's exact glibc version and contain the target loader and `libc.so.6`. The sysroot or the environment must provide `libgcc_s.so.1`. A virtual `glibc` constraint alone does not install these files.
3. If the Pixi runtime is absent, incomplete or mismatched, cargo-portable uses the pinned packages below. It verifies their SHA-256 digests and caches the loader, glibc libraries and `libgcc_s`. `--offline` requires a cache hit for this fallback.

| glibc | Pinned runtime targets |
| --- | --- |
| 2.17 | `{aarch64,i686,powerpc64le,s390x,x86_64}-unknown-linux-gnu`, `armv7-unknown-linux-gnueabihf` |
| 2.29 | `riscv64gc-unknown-linux-gnu` |
| 2.36 | `loongarch64-unknown-linux-gnu` |
| 2.41 | All targets above plus `{powerpc,powerpc64,riscv32gc}-unknown-linux-gnu` and `arm-unknown-linux-gnueabi` |

Automatic glibc runtimes set the guest's `LD_LIBRARY_PATH` through `QEMU_SET_ENV`. Explicit glibc runtimes do so when the native prefix contains `lib` or `lib64`. The loader searches a private directory of runtime libraries such as glibc and `libgcc_s` first, then the native prefix's `lib` and `lib64`, then Cargo's library paths. The runner finds runtime libraries in `lib` and `lib64` under the runtime root and its `usr` directory, then in `lib/<multiarch>` and `usr/lib/<multiarch>`.

The runner creates the private directory under `/tmp` for the duration of the Cargo command. Native child processes see an empty directory. An explicit `LD_LIBRARY_PATH` in `QEMU_SET_ENV` or `QEMU_UNSET_ENV` takes precedence, including settings from Cargo's `[env]` table. Native prefix paths cannot contain `,`, `:`, `;` or `$`. Cargo target directories can contain commas.

## `cargo portable targets`

List supported Rust-to-Clang target mappings and whether the active Rust toolchain has each target's standard library installed. Does not install targets, download assets, or write to the cache.

```text
cargo portable targets [--json]
```

| Option | Description |
| --- | --- |
| `--json` | Emit a JSON array of target row objects to stdout. |

### `targets --json` schema

| Field | Type | Meaning |
| --- | --- | --- |
| `target` | string | Supported target spec (Android entries include the architecture's minimum API example). |
| `installed` | boolean or `null` | Whether every mapped Rust standard library is installed in the active toolchain, or `null` if `rustc` could not be queried. |
| `mappings` | array of objects | One entry per Rust target (`universal2-apple-darwin` has two entries). |
| `mappings[].rust` | string | Plain Rust target triple. |
| `mappings[].clang` | string or `null` | Clang target triple, or `null` when no Clang triple applies (`wasm32v1-none` and `x86_64-fortanix-unknown-sgx`). Apple static-library targets report their platform Clang triple. |
| `mappings[].baseline` | string or `null` | Default OS or ABI baseline description, or `null` when none applies. |

## `cargo portable doctor`

Check host tools, Rust target installation, deployment baselines, SDKs, cache directory metadata, and optional project metadata without installing targets, preparing sysroots, downloading assets, or writing to the cache. Exits nonzero on any `blocker` check.

```text
cargo portable doctor --target <target> [--json] [--project [--manifest-path <path>] [--native-prefix <dir>]]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to validate. |
| `--project` | Inspect `cargo metadata --frozen` and native dependencies without running build scripts. Falls back to workspace declarations with a warning if a lockfile or sources are missing. Advisory only. |
| `--manifest-path <path>` | Path to `Cargo.toml` (requires `--project`). |
| `--native-prefix <dir>` | Validate target headers, library architectures (including ELF objects in static archives), and shared library glibc requirements under `<dir>` (requires `--project`). |
| `--json` | Emit one JSON report object to stdout. |

### `doctor --json` schema

| Field | Type | Meaning |
| --- | --- | --- |
| `ok` | boolean | `true` when no check has level `"blocker"`, `false` otherwise. |
| `checks` | array of objects | Ordered check results. |
| `checks[].target` | string or `null` | Target spec for target-specific checks, or `null` for host-level checks. |
| `checks[].level` | string | One of `"info"`, `"ok"`, `"optional"`, `"warning"`, or `"blocker"`. Only `"blocker"` sets `ok` to `false`. |
| `checks[].check` | string | Machine identifier such as `"rustc"`, `"rust-lld"`, `"rust-std"`, `"cache"`, `"sdk"`, `"clang"`, `"mold"`, `"ld"`, or `"host-search-path"`. |
| `checks[].message` | string | Human-readable diagnostic message. |

The `doctor` command applies these additional diagnostic rules:

- `host-search-path` warnings flag global compiler, library, `pkg-config`, and CMake variables (`CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `OBJC_INCLUDE_PATH`, `OBJCPLUS_INCLUDE_PATH`, `LIBRARY_PATH`, `COMPILER_PATH`, `GCC_EXEC_PREFIX`, `PKG_CONFIG_*`, `CMAKE_PREFIX_PATH`, `CMAKE_INCLUDE_PATH`, `CMAKE_LIBRARY_PATH`) that can expose host files to target builds.
- When the active Rust toolchain lacks a compatible shared LLVM library for bundled Clang, `doctor` emits a warning and reports the fallback to system Clang or Zig. Setting `CLANG` bypasses the bundled compiler check.

## `cargo portable env`

Prepare the sysroot and wrappers and print target-scoped environment setup for plain Cargo and external build tools as shell commands or JSON. Installs missing published Rust targets before printing output.

```text
cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell | --json] [--cmake] [--meson] [--bindgen] [--manifest-path <path>] [--offline]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to configure. |
| `--offline` | Use local inputs and export `CARGO_NET_OFFLINE=true`. |
| `--native-prefix <dir>` | Include a target dependency prefix in wrappers, CMake, `pkg-config`, and `bindgen`. |
| `--shell <sh\|fish\|powershell>` | Output syntax (`sh` default; `pwsh` is an alias for `powershell`). Cannot be combined with `--json`. |
| `--json` | Write one JSON object to stdout. Cannot be combined with `--shell`. |
| `--cmake` | Export `CMAKE_TOOLCHAIN_FILE_<target>` for `cmake-rs`. Unsupported for Android targets. |
| `--meson` | Export `MESON_CROSS_FILE_<target>` for `meson setup --cross-file`. |
| `--bindgen` | Export `BINDGEN_EXTRA_CLANG_ARGS_<target>` with target and header pack flags, plus `LIBCLANG_PATH` and `CLANG_PATH` for bundled runtime loading. Unlike automatic setup, this assumes runtime loading without checking Cargo features. |
| `--manifest-path <path>` | Locate the Cargo project target directory when run outside the project root. |

`--meson` supports Linux (glibc or musl), macOS, and MinGW on x86, x86-64, Arm, AArch64, RISC-V 64, LoongArch64, PowerPC, PowerPC64, and s390x where the target is available. The cross file selects the target C, C++, archive, and `pkg-config` wrappers without replacing build-machine tools. It excludes host `pkg-config` directories and sets `needs_exe_wrapper = true`.

The Meson cross file selects the target `ranlib` wrapper. For cross targets other than MSVC and WASI, it also selects `llvm-strip` when setup finds it and you have no `STRIP` override. CMake uses its own strip discovery.

### `env --json` schema

| Field | Type | Meaning |
| --- | --- | --- |
| `env` | object (`string -> string`) | Map of environment variable names to unquoted values, excluding `PATH`. |
| `path_prepend` | array of strings | Directories to place before the caller's `PATH`. |
| `path_append` | array of strings | Directories to place after the caller's `PATH`. |

## `cargo portable sysroot`

Prepare and print the cached sysroot directory path for each target.

```text
cargo portable sysroot --target <target> [--offline]
```

`--offline` requires all inputs to be available locally.

## `cargo portable prepare`

Warm sysroots, `rust-mingw` (where required), C header packs, and published Rust targets for offline or cached builds. Requires no Cargo project.

```text
cargo portable prepare --target <spec> [--target <spec> ...] [--compiler-rt] [--cxx] [--offline]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to prepare. Repeat for multiple targets. |
| `--compiler-rt` | Build supplemental LLVM builtins from bundled sources with Clang or Zig on targets that need them. Omit for Rust-only targets. |
| `--cxx` | Download `libc++` sources and compile `libc++` and `libc++abi` for each target. Omit for Rust-only targets. |
| `--offline` | Prepare using local inputs only without network requests. |

Online `prepare` also caches [Rust distribution provenance](#rust-distribution-provenance) for installed Linux musl targets and Vega libunwind. This can download an additional Rust archive even when the target is already installed.

MSVC targets require an existing SDK unless you accept Microsoft's license with [`CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true`](environment.md#common-cargo-portable-variables). If any requested MSVC architecture lacks a cached SDK, online `prepare` then fetches all requested MSVC architectures together. `--offline` and a nonempty `CARGO_PORTABLE_MSVC_SDK` each disable this fetch.

## `cargo portable sbom --runtime`

Print a [CycloneDX 1.6](https://cyclonedx.org/docs/1.6/json/) JSON document to stdout for one prepared target. The inventory covers available native runtime files. It does not identify which files an application linked or generate license notices.

| Target | Runtime candidates |
| --- | --- |
| Linux GNU, Rust musl, FreeBSD | Startup objects, native archives, helpers and link stubs where applicable |
| WASI | Installed self-contained startup objects and wasi-libc archives |
| Windows GNU and GNU-LLVM | MinGW startup, runtime, helper and import libraries |
| Windows MSVC | Visual C++ runtime, Universal CRT and kernel32 libraries from an existing SDK |
| macOS | libSystem and related link stubs in the generated SDK or `SDKROOT` |
| Android | API-specific startup files and stubs, unwind and runtime candidates from the selected portable pack or NDK |

The inventory measures selected files, not entire SDKs. Layout-based identification leaves source gaps and does not assert licenses. Import-only libraries and SDK stubs have `scope: excluded`. A mixed runtime archive may supply both imports and static code.

```text
cargo portable sbom --runtime --target <spec> [--strict] [--offline]
```

Use the same target spec, Rust toolchain, cache, SDK selection and `CLANG` setting as `prepare`. The command always works offline, even without `--offline`. It does not prepare files or run a native compiler or linker. Without `--runtime` or `--artifact`, `cargo portable` forwards `sbom` to Cargo except for help.

An unsupported target, a missing or empty prepared sysroot, a failed cache check or an unreadable input causes a nonzero exit with no JSON. By default the command still exports JSON for missing optional helpers or unresolved sources, reports the gap count on stderr and exits successfully.

Use `--strict` in CI to fail on **any inventory gap**. The command lists the gaps on stderr, exits nonzero and writes no JSON. Run online `prepare --compiler-rt` to populate optional builtins and Rust distribution evidence. If gaps remain, omit `--strict` to inspect the partial report. A successful strict export has the same JSON as a normal export.

| JSON field | Contents |
| --- | --- |
| `bomFormat`, `specVersion`, `version` | `CycloneDX`, `1.6` and document version `1`. |
| `metadata.lifecycles[].phase` | `pre-build`. The document omits application identity and dependencies. |
| `metadata.properties` | `coverage` is `runtime-candidates`. Other properties include `target`, `target_spec`, `generator`, `rust_release`, and, when known, `glibc_floor`, `rust_commit`, `rustc_llvm_version`, `musl_version`, `rust_std_archive_sha256`, `rust_std_llvm_revision`, `rust_src_archive_sha256`, and `rust_src_llvm_revision`. Each `gap` describes one limitation. |
| `components[]` | Files in provider-relative path order. Each has `type` set to `file`, a `name`, a stable `bom-ref` and a SHA-256 digest in `hashes`. Link stubs have `scope` set to `excluded`. |
| `components[].components[]` | Measured archive members in archive order. The zero-based `ordinal` property distinguishes duplicate names. |
| File and member `properties` | Runtime `role` and any known source `component`, `basis`, `path`, `version`, `upstream_revision`, `upstream_url` and `archive_sha256`. |
| File and member `licenses[].expression` | Declared license when known. Mixed archives carry declarations on individual members. |

Each property has a `name` with the `cargo-portable:` prefix and a string `value`. The glibc floor describes ABI compatibility. It does not identify the installed glibc version.

### Rust distribution provenance

Online `prepare` populates the provenance cache used by offline `sbom --runtime` for the selected Rust compiler and target. See [Prepare offline builds and manage the cache](../guides/offline-and-cache.md) for cache preservation steps.

On a cache miss, `prepare` downloads `rust-std` for prebuilt musl or `rust-src` for Vega from `static.rust-lang.org`. It checks the archive SHA-256 against the installed rustup manifest and the archive commit against `rustc`. It trusts the installed manifest without separately verifying a release signature.

For each Rust commit, `prepare` looks up the LLVM submodule revision and, for musl, the recipe file at `api.github.com`. If the download fails, it tries `rust.googlesource.com` at the same commit. It trusts these services over HTTPS. Targets share the cached lookups, but each target still needs matching distribution evidence. The recipe path does not establish which recipe ran.

Export checks every installed musl `self-contained` file and the version embedded in `libc.a`. For Vega it checks the libunwind sources and license recorded at build time. The `rust_std_archive_sha256` and `rust_std_llvm_revision` properties identify the matched archive and LLVM revision for musl. Vega uses `rust_src_archive_sha256` and `rust_src_llvm_revision`.

If evidence cannot be obtained, online `prepare` warns and continues. `prepare --offline` skips the lookup. Missing evidence leaves gaps, and a mismatch with cached evidence fails export. Running `prepare` online again fills missing entries.

Matching files use `toolchain_manifest` as their basis. License expressions describe the projects' declared licenses. The musl `COPYRIGHT` file includes additional file-specific terms.

## `cargo portable sbom --artifact`

`build --sbom` records native runtime files that contributed sections to a Linux GNU or musl executable or shared library. `sbom --artifact` verifies the output and its adjacent `<file>.cdx.json` offline.

```text
cargo portable build --sbom --target <spec> [cargo args]
cargo portable sbom --artifact <file> [--strict] [--offline]
```

The report uses the [runtime inventory fields](#cargo-portable-sbom-runtime) with these differences:

| JSON field | Contents |
| --- | --- |
| `metadata.lifecycles[].phase` | `build` |
| `metadata.component` | Output filename and SHA-256 |
| `metadata.properties` | `coverage` is `linked-runtime-sections`. All other runtime inventory properties carry over, followed by a trailing `report_sha256` checksum of the compact document computed before adding that property. |
| `components[]` | Contributing runtime files and uniquely identified members. Hashes identify whole inputs, not individual byte ranges in the output. |

A file or member contributes when the linker keeps at least one of its nonempty sections other than debug information. The report omits inputs that contribute only `.debug_*` sections.

The report keeps an inventory gap about a runtime file or member only if the output links it. Gaps about the whole inventory always remain.

The report does not list Rust crates, arbitrary third-party libraries or dynamically loaded implementations.

The build captures and discards a private rust-lld map. Do not pass a separate map option. Cargo must report at least one target image. Omit `--message-format` or use JSON. If Cargo reuses a build without a matching report, rebuild with `--sbom` in a new `--target-dir`.

`sbom --artifact` checks both files offline and prints the report to stdout. Stripping or otherwise changing the binary invalidates the report. The checksums detect accidental edits, not malicious replacement. `--strict` rejects gaps without printing JSON.

When archive members share a name, the report identifies each member by its unique nonempty ELF sections. If a contributing section has no unique match, the report keeps the confirmed members and records a gap. Linker scripts, identical code folding and linker-generated LTO objects can also obscure attribution.

## `cargo portable cache`

Inspect, verify, and clean `cargo-portable`'s managed cache without modifying Cargo outputs or `rustup` toolchains.

```text
cargo portable cache <dir|list|verify|prune|clean>
cargo portable cache prune [--dry-run]
```

| Subcommand | Description |
| --- | --- |
| `dir` | Print the managed cache root directory. |
| `list` | List managed cache entries. |
| `verify` | Verify SHA-256 fingerprints of managed entries against recorded local metadata without network access. Mutable wrapper directories receive an ownership check only. |
| `prune` | Delete obsolete managed entries without prompting. `--dry-run` lists the same candidates and sizes without deleting anything. |
| `clean` | Remove managed cache entries, including fetched macOS and MSVC SDKs. Leaves lock files, unmarked directories, unrelated files, Cargo outputs, and `rustup` toolchains untouched. |

`prune` selects generated entries whose keys identify an older `cross-sysroot` release or the same release with a different generator source hash. It also selects recognized header pack parts with an older pack date. It keeps newer releases, current variants across targets and toolchains, fetched SDKs, wrappers, undated local packs and entries without a recognizable generation. File age and fingerprint mismatches do not trigger pruning.

`prune` reports each key and size, then totals the entry count and regular file bytes, including ownership receipts. It excludes symbolic links and skips locked entries. The total can differ from the disk space you recover because of hard links, sparse files and filesystem allocation.

Neither command recreates a missing publication lock or deletes the affected entry. `prune` skips it. `clean` reports the directory to remove manually after stopping all builds using that cache. Both commands continue after individual entry errors and exit nonzero if any occurred.

Run `prune` and `clean` between builds. Readers do not hold cache locks. Other versions that share this cache may need to regenerate files or download packs after pruning.

## `cargo portable self update`

Update a shell or PowerShell installation to a GitHub release. Requires the `self-update` Cargo feature (enabled in official release binaries; omitted by `cargo install`). By default, installation requires an authenticated GitHub CLI (`gh`) to verify the release attestation.

```text
cargo portable self update [--dry-run] [--version <version>] [--skip-attestation] [--offline]
```

| Option | Description |
| --- | --- |
| `--dry-run` | Check for an available release without verifying or installing it. Does not require `gh`. |
| `--offline` | Block update checks and downloads. Even `--dry-run` fails in offline mode. |
| `--version <version>` | Install a specific release, including a downgrade (default: latest stable). |
| `--skip-attestation` | Skip `gh` verification for this update only. The updater warns before extraction. SHA-256 and version checks still run but cannot prove the release workflow built the binary. |

`cargo portable update` passes through to `cargo update` for project dependencies.

## `cargo portable fetch-macos-sdk`

Download and cache an Apple Command Line Tools macOS SDK from Apple's public Software Update catalog and print its cached path to stdout.

```text
cargo portable fetch-macos-sdk [--version <ver>] [--catalog-url <url>] [--list] [--offline]
```

| Option | Description |
| --- | --- |
| `--version <ver>` | Select a specific SDK version (for example `15.4`, `15`, or `MacOSX15.4.sdk`). |
| `--catalog-url <url>` | Override Apple's Software Update catalog URL. |
| `--list` | Read the catalog without downloading SDK packages. |
| `--offline` | Block network access. Operations that require a remote catalog fail, including `--list`. |

## `cargo portable fetch-msvc-sdk`

Download and cache Microsoft's Visual C++ runtime and Windows SDK for `*-pc-windows-msvc` targets and print each fetched SDK path to stdout.

```text
cargo portable fetch-msvc-sdk [--accept-license] [--arch <arch>] [--crt-version <ver>] [--sdk-version <ver>] [--list] [--offline]
```

| Option | Description |
| --- | --- |
| `--accept-license` | Accept the Visual Studio Build Tools license non-interactively. |
| `--arch <arch>` | `x86_64` (default), `aarch64`, `arm64ec`, or `i686`. Repeat or comma-separate values. `arm64ec` and `aarch64` share one SDK. |
| `--crt-version <ver>` | Pin the Visual C++ runtime version (default `14.51`). |
| `--sdk-version <ver>` | Pin the Windows SDK version (default latest). |
| `--list` | List available CRT and SDK versions without downloading. |
| `--offline` | Block network access. Operations that require a remote catalog fail, including `--list`. |

## `cargo portable cc` and `cargo portable c++`

Compile and link C or C++ files directly with `cargo-portable`'s driver, sysroot, headers, `libc++`, and `rust-lld`.

```text
cargo portable cc [--target <target>] [--native-prefix <dir>] [clang/gcc args]
cargo portable c++ [--target <target>] [--native-prefix <dir>] [clang/gcc args]
```

`-target <target>`, `--target <target>` and `--target=<target>` select one target. Repeating the same target preserves an explicit version over an unversioned spelling. Different targets, conflicting versions and `universal2-apple-darwin` are unsupported. The driver expands nested `@file` arguments before target selection. After `--`, arguments name inputs.

Omitting the target or passing `-target native` normally uses the triple of the `cargo-portable` executable. Static Linux musl releases select the matching glibc target when only the glibc loader is detected. If both loaders are installed or detection is inconclusive, the target stays musl. Pass an explicit triple such as `--target=x86_64-unknown-linux-musl` to bypass detection.

Only the standalone drivers accept these short names alongside [Rust triples](targets.md):

| Example | Rust target |
| --- | --- |
| `aarch64-linux-gnu.2.17` | `aarch64-unknown-linux-gnu.2.17` |
| `x86_64-linux-musl` | `x86_64-unknown-linux-musl` |
| `aarch64-macos.13.0`, `arm64-apple-macos13.0` | `aarch64-apple-darwin.13.0` |
| `aarch64-macos-none` | `aarch64-apple-darwin` |
| `aarch64-ios`, `arm64-apple-ios17.0` | `aarch64-apple-ios`, `aarch64-apple-ios.17.0` |
| `arm64-apple-ios17.0-simulator` | `aarch64-apple-ios-sim.17.0` |
| `x86_64-freebsd.13`, `x86_64-netbsd`, `x86_64-openbsd` | `x86_64-unknown-freebsd.13`, `x86_64-unknown-netbsd`, `x86_64-unknown-openbsd` |
| `aarch64-linux-ohos` | `aarch64-unknown-linux-ohos` |
| `aarch64-linux-android24` | `aarch64-linux-android.24` |
| `x86_64-windows-gnu`, `x86-windows-gnu` | `x86_64-pc-windows-gnullvm`, `i686-pc-windows-gnullvm` (UCRT) |
| `x86_64-w64-mingw32`, `x86_64-w64-windows-gnu` | `x86_64-pc-windows-gnu` (MSVCRT, as on i686) |
| `aarch64-windows-gnu` | `aarch64-pc-windows-gnullvm` (UCRT) |
| `x86_64-windows-msvc` | `x86_64-pc-windows-msvc` |
| `wasm32-wasi`, `wasm32-wasi-musl` | `wasm32-wasip1` |
| `wasm32-freestanding` | `wasm32-unknown-unknown` |

For `cc-rs` builds targeting `x86_64-pc-windows-gnullvm`, use the wrappers from `cargo portable env` rather than a standalone `x86_64-windows-gnu-clang` link. `cc-rs` can append `--target=x86_64-pc-windows-gnu`, which conflicts with the standalone link's UCRT selection.

`-mcpu=baseline` leaves the compiler's target defaults in effect. On x86-64, `-mcpu=x86_64` and `-mcpu=x86_64_v2` through `-mcpu=x86_64_v4` select the corresponding Clang `-march` values. The driver does not translate Zig feature lists.

`-print-prog-name=ld` reports the selected linker. Replace `ld` with `ar`, `ranlib` or `nm` to get an executable tool path. WebAssembly objects require the corresponding `llvm-ar`, `llvm-ranlib` or `llvm-nm` on `PATH`. These probes skip target library setup. Android NDK Clang handles its own queries.

`-print-sysroot` reports the target link directory or SDK, which may not contain headers. `-print-libgcc-file-name` reports the target builtins archive or `libgcc.a` if none is linked. These probes, `-print-search-dirs` and `-print-file-name=<name>` can prepare target libraries. Missing files return the original name. On ELF targets, `-print-file-name=libstdc++.a` follows the same C++ runtime selection as `-lstdc++`.

Compile-only invocations (`-c`, `-S`, `-E`) require target headers only and skip the linker sysroot. Multiple source files in one command compile in parallel up to the available CPU count and link in argument order.

Standalone links require a host Rust toolchain. They skip target `rust-std` setup for freestanding WebAssembly, static Hexagon C, macOS, iOS, Windows MSVC, and Android with the NDK. On [iOS](targets.md#ios-static-libraries), C++, Apple headers and links require an external SDK selected by `-isysroot` or `SDKROOT`.

Relocatable links (`-r`) of sources and objects also skip setup on ELF, WASI, and portable Android. WASI links skip setup with `-nostdlib` or both `-nostartfiles` and `-nodefaultlibs`. In these cases, named libraries, linker scripts, and unrecognized inputs trigger normal target preparation. Preparation does not add library search paths to portable Android partial links. Other links prepare the Rust target for startup objects, compiler helpers, or runtime libraries.

## `cargo portable ld`

Run the host Rust toolchain's `rust-lld` directly. The default target is the host.

```text
cargo portable ld [-target <target> | --target <target>] [raw linker args]
```

`-target` and `--target` accept the same short names and Rust triples as `cc`, with a space or `=` before the value. A link to `cargo-portable` named `portable-ld` accepts the same arguments. A name such as `aarch64-linux-gnu-ld` supplies the target.

Pass linker arguments, not compiler options such as `-Wl,`. Put the target on the command line. LLD reads `@response` files itself. ELF and MinGW use GNU syntax. macOS and iOS use Darwin syntax. MSVC uses `lld-link` syntax. WebAssembly targets, including WASI, use `wasm-ld` syntax to produce core modules.

Unlike `cc`, `ld` does not prepare a sysroot, install target `rust-std`, or add startup objects, libraries or search paths. Supply any required inputs and entry point yourself. Targets that need a different linker, such as 32-bit SPARC, are not supported.

## `cargo portable clang`

Run [bundled Clang](compilers.md#bundled-clang-and-embedded-headers) directly without compiler discovery, sysroot setup, or linker configuration. Requires the `embedded-clang` feature, enabled in `x86_64` and `aarch64` releases for GNU/Linux, macOS, and Windows.

```text
cargo portable clang [clang args]
```

## `cargo portable ar` and `cargo portable ranlib`

Create, inspect and index static archives without a compiler, target sysroot or wrapper configuration. Both commands accept `@file` response files.

```text
cargo portable ar [--format=<format>] <operation> <archive> [files...]
cargo portable ranlib [--format=<format>] <archive>...
```

`ar` supports replace (`r`), append (`q`), delete (`d`), list (`t`), extract (`x`) and rebuild the index (`s`). Writes include a symbol index when the objects define symbols. `rcs` creates or updates a library. Extraction writes plain member names to the current directory and refuses to overwrite files. `ranlib` rebuilds each archive's index independently.

The tools preserve an existing archive's recognized format. Without a recognized index, ELF and COFF objects default to `gnu` and Mach-O objects select `darwin`. For MSVC, use `ar --format=coff` or `lib`. New empty archives require `--format`.

The tools reject conflicting formats, thin archives and non-UTF-8 member names. GNU and COFF writers require ASCII for member names shorter than 16 bytes. Use `llvm-ar` and `llvm-ranlib` to index LLVM bitcode or WebAssembly objects.

## `cargo portable lib` and `cargo portable dlltool`

```text
cargo portable lib /out:<archive> <inputs>...
cargo portable dlltool -m <machine> -d <file.def> -l <archive> [-D <dll>]
```

`lib` combines COFF objects and archive members into an MSVC static library. It accepts `/nologo` and either `/out:` or `-out:`. `dlltool` builds a Windows import library from a module definition file. `-D` supplies the DLL name if the definition omits it. Supported machines are `i386`, `i386:x86-64`, `arm`, `arm64` and `aarch64`. Neither command needs a Windows SDK.

## `cargo portable nm`

List symbols in ELF, Mach-O, and COFF object files or static archives. Detects file format automatically without `--target`, an SDK, or external `nm`. Exits with an error on LLVM bitcode (including bitcode archive members); use `llvm-nm` for bitcode.

```text
cargo portable nm [options] <file>...
```

Default output sorts symbols by name and prints hexadecimal value, type letter, and original symbol name (undefined symbols omit the value; on Mach-O, `-u` alone prints names only).

| Option | Effect |
| --- | --- |
| `-a` | Include debug and section symbols. |
| `-g` | Show only external symbols. |
| `-u`, `--undefined-only` | Show only undefined symbols. |
| `--defined-only` | Show only defined symbols. |
| `-n` | Sort by address. |
| `-p` | Preserve symbol table order. |
| `-A` | Prefix each line with the file name and, for archives, member name. |
| `-P` | Print `name type value size` with hexadecimal numbers. |

## `cargo portable strip` and `cargo portable objcopy`

```text
cargo portable strip [llvm-strip options] <file>...
cargo portable objcopy [llvm-objcopy options] <input> [output]
```

`strip` removes symbols in place by default. `objcopy` copies or transforms object files. Both forward arguments to the host Rust toolchain's `rust-objcopy`. The installed LLVM version determines supported formats and options. Each command accepts `--help` and `--version`.

Neither command requires a target sysroot or target `rust-std`. `portable-strip`, `portable-objcopy` and target-prefixed links such as `aarch64-linux-gnu-strip` select the same commands. The prefix does not override the input format.

## `cargo portable audit`

Inspect ELF, Mach-O, Apple static archives, and PE binaries on disk without executing them. Exits `0` if every check passes and `1` if any check fails (`--diff` exits `0` even when regressions are found).

```text
cargo portable audit [--json] [--deny-absolute-rpath] [--recursive --sysroot <root>] [--target <target>] <file>...
cargo portable audit [--json] --diff <previous-binary> <current-binary>
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Validate architecture, interpreter, and glibc/API baseline (ELF), slices and deployment minimum (Mach-O and Apple archives), or format and architecture (PE). |
| `--deny-absolute-rpath` | Fail if any ELF `DT_RPATH`/`DT_RUNPATH` or Mach-O `LC_RPATH` entry starts with `/`. No effect on PE. |
| `--recursive` | Check the ELF interpreter and traverse `DT_NEEDED` libraries breadth-first inside `--sysroot`. Requires `--sysroot` and a Linux GNU `--target`. |
| `--sysroot <root>` | Staged target root filesystem containing real runtime libraries for `--recursive`. |
| `--diff` | Compare two binaries of the same format and report regressions without failing. Only `--json` can accompany `--diff`. |
| `--json` | Write a JSON array of per-file audit reports in input order, or one comparison object with `--diff`. |

See [Audit output and rules](audit.md) for per-format rules and JSON schemas, and [Audit binaries for portability](../guides/auditing.md) for usage examples.

## `cargo portable --licenses`

Print third-party license notices bundled in the `cargo-portable` binary. Every build includes notices for vendored ABI data and LLVM `compiler-rt` ports; official release binaries built with `embedded-notices` also include Rust dependency licenses and source links.

This command does not inspect your artifact or identify linked runtime code. See [Linux runtime provenance](../explanation/trust-and-sdks.md#linux-runtime-provenance).

```text
cargo portable --licenses
```
