# CLI reference

Complete reference for `cargo portable` subcommands and flags.

## Cargo build subcommands

```text
cargo portable <build|check|clippy|test|run|rustc|doc|install|bench> [options] [cargo args]
cargo portable <other cargo subcommand> [subcommand words] [--target <target>] [args]
```

Short aliases `b` (`build`), `c` (`check`), `t` (`test`), and `r` (`run`) are supported. Place a rustup toolchain selector before `portable` (for example `cargo +nightly portable build`). Without `--target`, Cargo subcommands pass through without cross-compilation setup.

| Option | Applies to | Description |
| --- | --- | --- |
| `--target <spec>` | All Cargo subcommands | Target triple with optional glibc, BSD, macOS, or iOS deployment suffix. Repeatable where Cargo supports multiple targets. [iOS](targets.md#ios-static-libraries) supports `build` with one target only. |
| `--native-prefix <dir>` | Cargo build subcommands | Add a target dependency prefix (`include`, `lib`, `lib64`, `pkgconfig`) for a single target without replacing the sysroot. |
| `--isolated` | Cargo build subcommands | Separate artifacts into `target/cargo-portable/isolated/<targets>/` so builds with different version pins do not overwrite one another. |
| `--audit` | Cargo build subcommands | Audit every executable and shared library reported by Cargo after the build succeeds. |
| `--runner <qemu\|wine\|wasmtime>` | `run`, `test` | Run a single target through the named emulator on `PATH`. Existing Cargo runners take precedence. |
| `--runtime <root>` | `run`, `test` | Target root directory containing loader and shared libraries for QEMU (`QEMU_LD_PREFIX`). |

## `cargo portable self update`

Update a [shell or PowerShell installation](../getting-started/installation.md#updating-cargo-portable) to the latest stable GitHub release. Installation requires an authenticated GitHub CLI (`gh`) and a verified build attestation. Use `--dry-run` to check availability without verifying or installing the archive, or `--version` to select a specific release, including an older version.

```sh
cargo portable self update [--dry-run] [--version <version>]
```

## `cargo portable clang`

Run [bundled Clang](../guides/c-and-cpp.md#bundled-clang) directly, without compiler discovery, sysroot setup, or linker configuration. Requires the `embedded-clang` feature, enabled in `x86_64` and `aarch64` releases for GNU/Linux, macOS, and Windows.

```sh
cargo portable clang [clang args]
```

## `cargo portable nm`

List symbols in ELF, Mach-O and COFF objects or static archives. The command detects the format from the file, so it needs no `--target`, SDK or external `nm`.

Use `llvm-nm` for LLVM bitcode. `cargo portable nm` exits with an error if it encounters bitcode, including inside an archive.

```sh
cargo portable nm -g --defined-only libexample.a
cargo portable nm -u example.o
```

By default, symbols are sorted by name. Each line shows the hexadecimal value, type letter and original symbol name, including any platform prefix. Undefined symbols have no value. For Mach-O, `-u` alone prints names only.

| Option | Effect |
| --- | --- |
| `-a` | Include debug and section symbols. |
| `-g` | Show only external symbols. |
| `-u`, `--undefined-only` | Show only undefined symbols. |
| `--defined-only` | Show only definitions. |
| `-n`, `-p` | Sort by address or preserve symbol table order, respectively. |
| `-A` | Prefix each line with the file and, for archives, member name. |
| `-P` | Print `name type value size` with hexadecimal numbers. |

## `cargo portable targets`

List supported Rust-to-clang target mappings and whether the active Rust toolchain has each target's standard library installed.

```text
cargo portable targets [--json]
```

| Option | Description |
| --- | --- |
| `--json` | Emit a JSON array of objects containing `target`, `installed` (`bool` or `null`), and `mappings` (`rust`, `clang`, `baseline`). |

## `cargo portable doctor`

Check host tools, Rust target installation, deployment baselines, SDKs, cache directory metadata, and optional project metadata without preparing a sysroot or downloading assets. Exits nonzero on blockers.

`host-search-path` warnings flag global compiler, library, pkg-config, and CMake search paths that may expose host dependencies to target builds. For example, Clang can find host headers via `CPATH` even with `--native-prefix`. Unset it for the build. For pkg-config and `CMAKE_PREFIX_PATH`, prefer target-specific variables such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu`. These warnings do not change the environment or imply that a tool actually used a host file.

If the selected Rust toolchain lacks a compatible shared LLVM library, `doctor` explains why it falls back to system Clang or Zig. This warning does not block builds. Setting `CLANG` explicitly bypasses the bundled compiler check.

```text
cargo portable doctor --target <target> [--json] [--project [--manifest-path <path>] [--native-prefix <dir>]]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to validate. |
| `--project` | Inspect Cargo metadata and native dependencies without running build scripts. |
| `--manifest-path <path>` | Path to `Cargo.toml` (used with `--project`). |
| `--native-prefix <dir>` | Validate target headers, library architectures, and glibc requirements under `<dir>` (used with `--project`). |
| `--json` | Emit a single JSON object with `ok` and `checks` (`check`, `message`, `target`, `level`). |

## `cargo portable env`

Prepare the sysroot and wrappers and print the environment for plain Cargo and build tools as shell commands or JSON.

```text
cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell | --json] [--cmake] [--bindgen] [--manifest-path <path>]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to configure. |
| `--native-prefix <dir>` | Include a target dependency prefix in wrappers, CMake, `pkg-config`, and `bindgen`. |
| `--shell <sh\|fish\|powershell>` | Output syntax (`sh` default; `pwsh` is accepted as an alias for `powershell`). |
| `--json` | Write one JSON object to stdout. Cannot be combined with `--shell`. |
| `--cmake` | Export `CMAKE_TOOLCHAIN_FILE_<target>` for `cmake-rs`. |
| `--bindgen` | Export `BINDGEN_EXTRA_CLANG_ARGS_<target>` for `bindgen`. |
| `--manifest-path <path>` | Locate the Cargo project target directory when run outside the project root. |

With `--json`, merge `env` (a map of names to unquoted string values) into the child process environment. `env` excludes `PATH`. Build the child's `PATH` from `path_prepend`, the caller's existing `PATH`, then `path_append`, in that order. Both arrays contain directory strings in search order and can be empty.

## `cargo portable sysroot`

Prepare and print the cached sysroot directory path for each target.

```text
cargo portable sysroot --target <target>
```

## `cargo portable prepare`

Warm sysroots, `rust-mingw` (where needed), and C header packs for offline or cached builds.

```text
cargo portable prepare --target <spec> [--target <spec> ...] [--compiler-rt] [--cxx] [--offline]
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Target spec to prepare. Repeat for multiple targets. |
| `--compiler-rt` | Build supplemental LLVM builtins from bundled sources with Clang or Zig on targets that need them. |
| `--cxx` | Also download `libc++` sources and build `libc++` and `libc++abi` for each target. |
| `--offline` | Prepare using [local inputs](../guides/offline-and-cache.md#offline-and-frozen-builds) only (`CARGO_PORTABLE_DATA`, `CARGO_PORTABLE_RUST_MINGW`, `CARGO_PORTABLE_I686_RUST_STD`) without network requests. |

The first native object compilation normally builds these helpers automatically.
Final links only look in the cache, so pure Rust builds don't need Clang.
Use `--compiler-rt` if you link prebuilt C or C++ objects without compiling
any sources, or if you cleared the cache while Cargo kept the native objects.
Use the same target spec and compiler selection as the build.

## `cargo portable cache`

Inspect, verify, and clean `cargo-portable`'s managed cache without touching Cargo or `rustup`.

```text
cargo portable cache <dir|list|verify|clean>
```

| Subcommand | Description |
| --- | --- |
| `dir` | Print the cache root directory. |
| `list` | List managed cache entries. |
| `verify` | Verify SHA-256 fingerprints of managed entries against recorded metadata without network access. |
| `clean` | Remove managed cache entries, including fetched SDKs. Run between builds. |

## `cargo portable audit`

Inspect ELF, Mach-O, and PE binaries without executing them.

```text
cargo portable audit [--json] [--deny-absolute-rpath] [--recursive --sysroot <root>] [--target <target>] <file>...
cargo portable audit [--json] --diff <previous-binary> <current-binary>
```

| Option | Description |
| --- | --- |
| `--target <spec>` | Validate architecture, interpreter and glibc version (ELF), architecture slices and deployment minimum (Mach-O), or format and architecture (PE). Takes Linux GNU, musl, BSD, Haiku, illumos, Solaris, macOS, and Windows targets. |
| `--deny-absolute-rpath` | Fail if any ELF `DT_RPATH`/`DT_RUNPATH` or Mach-O `LC_RPATH` entry starts with `/`. No effect on PE. |
| `--recursive` | Check the ELF interpreter and traverse `DT_NEEDED` libraries breadth-first inside `--sysroot`. Requires `--sysroot` and a Linux GNU `--target`. |
| `--sysroot <root>` | Staged target root filesystem containing real runtime libraries for `--recursive`. |
| `--diff` | Compare two binaries of the same format. Report regressions without failing. Only `--json` can accompany this option. |
| `--json` | Write a JSON array of per-file audit reports in input order, or one comparison object with `--diff`. |

See [Auditing binaries](../guides/auditing.md) for JSON schemas.

## `cargo portable cc` and `cargo portable c++`

Compile and link C or C++ files directly with `cargo-portable`'s driver, sysroot, headers, `libc++`, and `rust-lld`.

```text
cargo portable cc --target <target> [--native-prefix <dir>] [clang/gcc args]
cargo portable c++ --target <target> [--native-prefix <dir>] [clang/gcc args]
```

Pass a single target (`universal2-apple-darwin` is not supported). All other arguments pass through to the driver.

## `cargo portable fetch-macos-sdk`

Download and cache an Apple Command Line Tools macOS SDK from Apple's public Software Update catalog and print its path to stdout.

```text
cargo portable fetch-macos-sdk [--version <ver>] [--catalog-url <url>] [--list]
```

| Option | Description |
| --- | --- |
| `--version <ver>` | Select a specific SDK version (for example `15.4`, `15`, or `MacOSX15.4.sdk`). |
| `--catalog-url <url>` | Override Apple's Software Update catalog URL. |
| `--list` | List available SDK releases without downloading. |

## `cargo portable fetch-msvc-sdk`

Download and cache Microsoft's Visual C++ runtime and Windows SDK for `*-pc-windows-msvc` targets and print each fetched SDK path to stdout.

```text
cargo portable fetch-msvc-sdk [--accept-license] [--arch <arch>] [--crt-version <ver>] [--sdk-version <ver>] [--list]
```

| Option | Description |
| --- | --- |
| `--accept-license` | Accept the Visual Studio Build Tools license non-interactively. |
| `--arch <arch>` | `x86_64` (default), `aarch64`, `arm64ec`, or `i686`. Repeat or comma-separate values. `arm64ec` and `aarch64` share one SDK. |
| `--crt-version <ver>` | Pin the Visual C++ runtime version (default `14.51`). |
| `--sdk-version <ver>` | Pin the Windows SDK version (default latest). |
| `--list` | List available CRT and SDK versions without downloading. |

## `cargo portable --licenses`

Print third-party license notices bundled in the `cargo-portable` binary. Every build includes notices for vendored ABI data and the LLVM `compiler-rt` ports. Official release binaries built with the `embedded-notices` feature also include the licenses and source links for their Rust dependencies, generated at release time for each target.

```sh
cargo portable --licenses
```
