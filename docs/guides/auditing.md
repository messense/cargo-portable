# Auditing binaries

`cargo portable audit` inspects ELF, Mach-O, Windows PE files, and Apple static archives without running them or loading host libraries. Because it reads binary headers and symbol tables directly, it works on any host OS for any target architecture.

Pass `--audit` to `cargo portable build` to audit every executable and shared library Cargo produces. See [Auditing during builds](building.md#auditing-during-builds). For full format rules and JSON output schemas, see [Audit output and rules](../reference/audit.md).

## Auditing ELF binaries and shared libraries

Run `cargo portable audit` on an ELF executable or shared library to inspect its architecture, interpreter, `DT_NEEDED` dependencies, `DT_RPATH` and `DT_RUNPATH` entries, and minimum glibc version:

```console
$ cargo portable audit target/aarch64-unknown-linux-gnu/release/hello
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.34 (GLIBC_2.34 from libc.so.6)
```

In CI, pass `--target` with a glibc version suffix to fail when a binary exceeds the target glibc version or has the wrong architecture:

```console
$ cargo portable audit --target aarch64-unknown-linux-gnu.2.28 target/aarch64-unknown-linux-gnu/release/hello
...
  target:       aarch64-unknown-linux-gnu.2.28: needs glibc 2.34, newer than 2.28, for
    gettid@GLIBC_2.30 (libc.so.6)
    __libc_start_main@GLIBC_2.34 (libc.so.6)
    ...
cargo-portable: error: target/aarch64-unknown-linux-gnu/release/hello needs a newer glibc than aarch64-unknown-linux-gnu.2.28
```

`--target` checks the architecture, the standard loader path (`PT_INTERP`) for dynamic executables, and mandatory glibc requirements. Without a version suffix, it checks the oldest glibc Rust supports on that architecture.

- Optional weak glibc imports above the pin emit a warning rather than failing the check. Test fallback code paths on the oldest glibc you support.
- `audit` also prints imported `GLIBCXX_*`, `CXXABI_*`, and `GCC_*` versions, which do not count toward the glibc pin.
- To inspect a binary with a custom loader path without enforcing the standard path, omit `--target`.

### Rejecting absolute RPATH entries

Pass `--deny-absolute-rpath`, with or without `--target`, to fail on any `DT_RPATH` or `DT_RUNPATH` entry starting with `/` (such as `/home/build/lib`). Relative paths and `$ORIGIN/../lib` pass.

### Checking deployed libraries recursively

Audit an application together with all of its transitive shared libraries inside a staged target root:

```sh
cargo portable audit --recursive --sysroot ./rootfs \
  --target aarch64-unknown-linux-gnu.2.17 ./rootfs/bin/app
```

Stage a target filesystem containing the real runtime libraries. The generated `cargo-portable` sysroot contains link stubs and is not a runtime filesystem.

`--recursive` requires both `--sysroot` and a Linux GNU `--target`. It verifies the staged loader at `PT_INTERP`, traverses `DT_NEEDED` breadth-first against the same architecture, glibc pin, and `--deny-absolute-rpath` policy, and verifies that each dependency provides every required symbol version (`DT_VERNEED` against `DT_VERDEF`). See [Recursive ELF resolution rules](../reference/audit.md#recursive-elf-resolution-rules) for path search order and SONAME matching.

## Auditing Android binaries

Pass the same explicit `minSdk` suffix used for the build:

```sh
cargo portable audit --target aarch64-linux-android.24 libapp.so
```

`audit --target` and `build --audit` verify ELF architecture, the Android interpreter path (`/system/bin/linker64` or `/system/bin/linker` for executables), PIE, loader feature API floors, 64-bit text relocations, 16 KiB page alignment warnings, and strong imports from known Android system libraries (`libc.so`, `libdl.so`, `libm.so`, and `liblog.so`) above the requested `minSdk`. See [Android audit rules](../reference/audit.md#android-elf-rules).

## Auditing musl, BSD, Haiku, illumos, and Solaris binaries

Passing a musl, FreeBSD, NetBSD, OpenBSD, DragonFly BSD, Haiku, illumos, or Solaris `--target` checks the architecture and expected loader configuration.

For FreeBSD, `audit` also lists `FBSD_1.x` symbol versions and warns when a version first appeared after the requested release (FreeBSD backports symbols under newer versions, so these are warnings rather than errors). NetBSD and OpenBSD do not version C library symbols, so pinning a release explicitly produces a warning that the pin cannot be verified without changing the exit status. Test on the oldest BSD release you support. See [Platform loader and version rules](../reference/audit.md#other-elf-platforms).

## Auditing Mach-O binaries

`cargo portable audit` parses single-architecture and universal Mach-O binaries, reporting each slice's architecture, minimum macOS deployment version, linked dylibs, and `LC_RPATH` entries:

```sh
cargo portable audit --target universal2-apple-darwin.12.0 target/universal2-apple-darwin/release/hello
```

- A Darwin `--target` verifies that every required slice is present (`x86_64` and `aarch64` for `universal2`).
- With a version suffix, the check fails if a slice lacks a recorded macOS minimum or requires a newer release.
- Strong imports above the deployment target against the [built-in stub rules](macos.md) produce warnings without changing the exit status.
- `--deny-absolute-rpath` checks every slice's `LC_RPATH` entries.

## Auditing iOS static archives

Inspect a Rust static library without Xcode, or check it against the consuming app's deployment target:

```sh
cargo portable audit libprobe.a
cargo portable audit --target aarch64-apple-ios.15.0 libprobe.a
cargo portable audit --target aarch64-apple-ios-sim.15.0 simulator/libprobe.a
cargo portable audit --target x86_64-apple-ios.15.0 intel-simulator/libprobe.a
```

Every Mach-O member must match the target architecture and platform (device or simulator), and the highest member deployment version must not exceed the target pin. Without a version suffix, `--target` uses `IPHONEOS_DEPLOYMENT_TARGET` or the [platform default](../reference/targets.md#ios-static-libraries).

The same checks apply to [Mac Catalyst, tvOS, watchOS, and visionOS](../reference/targets.md#other-apple-static-libraries). For example, `cargo portable audit --target aarch64-apple-tvos-sim.15.0 libprobe.a` rejects an ARM64 tvOS device archive.

## Auditing Windows PE executables and DLLs

`cargo portable audit` inspects PE32 and PE32+ images on any host without loading DLLs:

```sh
cargo portable audit app.exe plugin.dll
cargo portable audit --json --target x86_64-pc-windows-msvc app.exe plugin.dll
```

Passing a Windows target (`gnu`, `gnullvm`, or `msvc`) validates PE format, machine architecture, and bitness. MinGW checks also reject a direct import of the wrong C runtime when the expected runtime is absent (`gnu` expects MSVCRT; `gnullvm` expects UCRT). `--deny-absolute-rpath` has no effect on PE files.

## Machine-readable JSON output

Pass `--json` to write a JSON array of per-file results to stdout in input order, even for a single file:

```sh
cargo portable audit --json --deny-absolute-rpath \
  --target x86_64-unknown-linux-gnu.2.28 app libplugin.so > audit.json
```

`audit` exits `0` if every file passes and `1` if any check fails. In JSON mode, it continues inspecting remaining files after a failure. See [JSON output schemas](../reference/audit.md#json-output-schemas) for every field.

## Detecting portability regressions between releases

Compare a previous release binary with a new one to spot raised OS or runtime baselines. Pass the previous binary first. Both files must have the same format (ELF, Mach-O, or PE):

```console
$ cargo portable audit --diff previous/app current/app
previous/app -> current/app (elf):
  regression: min glibc: 2.17 -> 2.34
  info: needed: added "libcodec.so"
```

`--diff` inspects direct requirements only and exits `0` even when regressions are found. To fail a CI job on regressions or input errors:

```bash
set -o pipefail
cargo portable audit --json --diff previous/app current/app | jq -e '.ok and (.has_regressions == false)'
```

Run a separate `cargo portable audit` invocation for `--target`, `--deny-absolute-rpath`, or `--recursive`. See [Regression diff rules and C++ runtime checks](../reference/audit.md#regression-diff-rules) for the full comparison matrix and a `jq` recipe for tracking `GLIBCXX`, `CXXABI`, and `GCC` minimums.
