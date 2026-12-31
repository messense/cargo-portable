---
icon: lucide/scan-search
---

# Audit binaries for portability

Use `cargo portable audit` to inspect ELF, Mach-O, Windows PE files, and Apple static archives on any host without executing them. To audit binaries automatically after every build, pass `--audit` to `cargo portable build` (see [Audit outputs during builds](building.md#audit-outputs-during-builds)).

For complete per-format validation rules and JSON output schemas, see [Audit output and rules](../reference/audit.md). For what static auditing can and cannot detect, see [Portability baselines and audit limits](../explanation/portability-and-abi.md).

## Audit ELF binaries and enforce a glibc baseline

Inspect an ELF executable or shared library without enforcing a target policy:

```console
$ cargo portable audit target/aarch64-unknown-linux-gnu/release/hello
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.34 (GLIBC_2.34 from libc.so.6)
```

In CI, pass `--target` with a glibc version suffix to fail when a binary has the wrong architecture, non-standard loader path, or mandatory symbols newer than your baseline:

```console
$ cargo portable audit --target aarch64-unknown-linux-gnu.2.28 target/aarch64-unknown-linux-gnu/release/hello
...
  target:       aarch64-unknown-linux-gnu.2.28: needs glibc 2.34, newer than 2.28, for
    gettid@GLIBC_2.30 (libc.so.6)
    __libc_start_main@GLIBC_2.34 (libc.so.6)
    ...
cargo-portable: error: target/aarch64-unknown-linux-gnu/release/hello needs a newer glibc than aarch64-unknown-linux-gnu.2.28
```

Keep these glibc audit behaviors in mind:

- Omit `--target` when inspecting a binary with a custom loader path that you do not want rejected.
- Optional weak glibc imports above the pin emit warnings rather than failing. Test fallback code paths on your oldest supported glibc.

## Check prebuilt Linux libraries without a sysroot

`build --audit` checks the outputs Cargo reports. A prebuilt `.so` you link directly can require a newer glibc than the executable. To check both against the same baseline without staging a runtime filesystem, pass the executable and the library files you ship:

```sh
cargo portable audit --target x86_64-unknown-linux-gnu.2.17 \
  ./app ./vendor/libvendor.so.1
```

This checks each file independently. To verify that the loader and all transitive dependencies are present and compatible, [audit the staged filesystem recursively](#audit-deployed-linux-libraries-recursively).

## Reject absolute RPATH entries

Pass `--deny-absolute-rpath` (with or without `--target`) to fail if any ELF `DT_RPATH`/`DT_RUNPATH` or Mach-O `LC_RPATH` entry starts with `/`:

```sh
cargo portable audit --deny-absolute-rpath --target aarch64-unknown-linux-gnu.2.17 app
```

Relative paths and `$ORIGIN/../lib` pass.

## Audit deployed Linux libraries recursively

!!! warning
    Pass a staged target root containing real runtime libraries. Do not pass `cargo-portable`'s generated link-stub sysroot.

To verify an application together with all transitive shared libraries in a staged target filesystem, pass `--recursive --sysroot <root>` with a Linux GNU `--target`:

```sh
cargo portable audit --recursive --sysroot ./rootfs \
  --target aarch64-unknown-linux-gnu.2.17 ./rootfs/bin/app
```

See [Recursive ELF resolution rules](../reference/audit.md#recursive-elf-resolution-rules) for path search order and SONAME matching.

## Audit Android, musl, BSD, Haiku, illumos, and Solaris binaries

Pass the matching `--target` (including the explicit `minSdk` suffix for Android):

```sh
cargo portable audit --target aarch64-linux-android.24 libapp.so
cargo portable audit --target x86_64-unknown-freebsd.14 app
cargo portable audit --target x86_64-unknown-linux-musl app
```

For Android loader checks and per-OS interpreter and symbol rules, see [Android ELF rules](../reference/audit.md#android-elf-rules) and [Other ELF platforms](../reference/audit.md#other-elf-platforms).

## Audit Mach-O binaries

Check single-architecture or `universal2` macOS binaries against a deployment target:

```sh
cargo portable audit --target universal2-apple-darwin.12.0 \
  target/universal2-apple-darwin/release/hello
```

`--target` verifies required slices, minimum macOS versions, and known strong imports against [macOS deployment floor rules](../reference/macos-stubs.md#deployment-floor-checks). Combine with `--deny-absolute-rpath` to check every slice's `LC_RPATH` entries.

## Audit iOS and Apple static archives

Inspect a Rust static library without Xcode or check it against your app's minimum OS version:

```sh
cargo portable audit libprobe.a
cargo portable audit --target aarch64-apple-ios.15.0 libprobe.a
cargo portable audit --target aarch64-apple-ios-sim.15.0 simulator/libprobe.a
cargo portable audit --target aarch64-apple-tvos-sim.15.0 tvos-sim/libprobe.a
```

Without a version suffix, `--target` falls back to the platform's deployment environment variable or [default floor](../reference/targets.md#other-apple-static-libraries).

## Audit Windows PE executables and DLLs

Inspect PE32 and PE32+ images on any host without loading DLLs:

```sh
cargo portable audit app.exe plugin.dll
cargo portable audit --json --target x86_64-pc-windows-msvc app.exe plugin.dll
```

Passing a Windows `--target` (`gnu`, `gnullvm`, or `msvc`) validates format, machine architecture, bitness, and unambiguous MinGW CRT mismatches (`gnu` expects MSVCRT; `gnullvm` expects UCRT).

## Output machine-readable JSON for CI

Pass `--json` to write a JSON array of per-file reports in input order, even for a single file:

```sh
cargo portable audit --json --deny-absolute-rpath \
  --target x86_64-unknown-linux-gnu.2.28 app libplugin.so > audit.json
```

`audit` exits `0` when every file passes and `1` when any file fails. In JSON mode, it continues inspecting remaining files after a failure. See [JSON output schemas](../reference/audit.md#json-output-schemas).

## Detect portability regressions between releases

Compare a previous release binary (first argument) with a new build of the same format (ELF, Mach-O, or PE) to catch raised OS or runtime baselines:

```console
$ cargo portable audit --diff previous/app current/app
previous/app -> current/app (elf):
  regression: min glibc: 2.17 -> 2.34
  info: needed: added "libcodec.so"
```

Because `--diff` exits `0` even when it finds regressions, fail a CI job by checking `--json` with `jq`:

```bash
set -o pipefail
cargo portable audit --json --diff previous/app current/app \
  | jq -e '.ok and (.has_regressions == false)'
```

Run a separate `cargo portable audit` command when you also need `--target`, `--deny-absolute-rpath`, or `--recursive`. See [Regression diff rules](../reference/audit.md#regression-diff-rules) for what counts as a regression.

### Combine `--target` checks with `GLIBCXX`, `CXXABI`, and `GCC` comparisons

`audit --diff` already flags raised `GLIBCXX`, `CXXABI`, and `GCC` minimums as regressions. Use this `jq` recipe when you want to combine `--target` checks, `added_libraries`, and runtime-family comparisons across two ELF releases in one step. Pass the previous binary first:

```bash
set -eo pipefail
cargo portable audit --json --target x86_64-unknown-linux-gnu.2.28 \
  previous/app current/app | jq -e '
  def version: (. // "0") | split(".") | map(tonumber);
  def minimums:
    reduce (.requirements[] | .library as $lib |
      .name | capture("^(?<family>GLIBCXX|CXXABI|GCC)_(?<v>[0-9.]+)$") |
      {key: ($lib + ":" + .family), v}) as $r
      ({glibc: .min_glibc};
       .[$r.key] = ([.[$r.key], $r.v] | max_by(version)));

  if any(.[]; .ok == false) then error(map(.errors[]) | join("; ")) else . end |
  map(minimums) as [$old, $new] |
  {added_libraries: (.[1].needed - .[0].needed),
   raised_minimums: [$new | to_entries[] |
     select((.value | version) > ($old[.key] | version)) |
     {runtime: .key, from: $old[.key], to: .value}]}
'
```

Append `| .raised_minimums == []` inside the `jq` filter to fail the CI job on any new or higher runtime minimum.
