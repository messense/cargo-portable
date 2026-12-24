# Auditing binaries

`cargo portable audit` inspects ELF, Mach-O, Windows PE files, and Apple static archives without executing them or loading host libraries. Because it only parses the binary headers and symbol tables, it works on any host OS for any target architecture.

You can also pass `--audit` to `cargo portable build` to audit every executable and shared library Cargo produces. See [Auditing during builds](building.md#auditing-during-builds).

## Auditing ELF binaries and shared libraries

Run `cargo portable audit` on an ELF executable or shared library to inspect its architecture, interpreter, direct `DT_NEEDED` dependencies, `DT_RPATH` and `DT_RUNPATH` entries, and minimum glibc version:

```console
$ cargo portable audit target/aarch64-unknown-linux-gnu/release/hello
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.34 (GLIBC_2.34 from libc.so.6)
```

In CI, pass `--target` with a glibc version suffix to fail when a binary exceeds the target glibc version or has the wrong architecture. The output lists each imported symbol above the pin:

```console
$ cargo portable audit --target aarch64-unknown-linux-gnu.2.28 target/aarch64-unknown-linux-gnu/release/hello
...
  target:       aarch64-unknown-linux-gnu.2.28: needs glibc 2.34, newer than 2.28, for
    gettid@GLIBC_2.30 (libc.so.6)
    __libc_start_main@GLIBC_2.34 (libc.so.6)
    ...
cargo-portable: error: target/aarch64-unknown-linux-gnu/release/hello needs a newer glibc than aarch64-unknown-linux-gnu.2.28
```

`--target` also checks `PT_INTERP` against the standard loader path for the target, such as `/lib64/ld-linux-x86-64.so.2` on x86-64. Executables and position-independent executables marked `DF_1_PIE` with `DT_NEEDED` dependencies must name a loader. Static binaries (including static PIE) and shared libraries can omit it. To inspect a custom loader path without enforcing the standard path, omit `--target`. A matching path alone does not prove the loader is installed or the program runs.

Without a version suffix, `--target` checks against the oldest glibc Rust supports on that architecture, matching builds. Binaries linked with `-z pack-relative-relocs` require `GLIBC_ABI_DT_RELR`, which glibc 2.36 introduced, and `audit` counts that requirement as glibc 2.36.

The minimum glibc version counts only mandatory requirements. `audit` lists a version as optional only when its version need has `VER_FLG_WEAK` and every symbol at that version index is an undefined `STB_WEAK` import. The import list must be complete and nonempty, and the version sections must match the tables the loader uses. Mixed bindings, copy relocations and ABI markers such as `GLIBC_ABI_DT_RELR` remain mandatory.

If `audit` can read a requirement but cannot confirm that it is optional, it counts the requirement as mandatory. If the version-need chain is truncated or its entry counts and links disagree, `audit` rejects the file even without `--target` because it cannot determine the full set of requirements.

`audit` and `build --audit` warn when an optional version exceeds the pin. That warning alone does not fail the check. For example, a binary can use `pidfd_spawnp@GLIBC_2.39` on newer systems and fall back to another way of spawning processes on glibc 2.38. Missing weak symbols can resolve to NULL. Static inspection cannot tell whether the program checks for NULL or has a safe fallback. Test those code paths on the oldest glibc you support.

`audit` also lists imported `GLIBCXX_*`, `CXXABI_*`, and `GCC_*` symbol versions and the libraries that provide them. Those versions do not count toward the glibc pin.

### Auditing Android binaries

Both `audit --target` and `build --audit` check [Android loader requirements](https://android.googlesource.com/platform/bionic/+/master/android-changes-for-ndk-developers.md). Dynamically linked executables must be PIE. GNU-only hashes and Android packed relocations need API 23, Android-specific RELR tags need API 28, and standard RELR tags need API 30.

On 64-bit Android, text relocations fail the audit. On ARM64 and x86-64, load segments incompatible with 16 KiB pages produce a warning because the device's page size is unknown. RISC-V uses 4 KiB pages and must declare the LP64D double-float ABI. On 32-bit Android, text relocations produce a warning because enforcement depends on the app's `targetSdk`, which the `minSdk` suffix does not specify.

Use the same explicit minSdk suffix as the build, for example `cargo portable audit --target aarch64-linux-android.24 libapp.so`. The check verifies the ELF architecture and expects `/system/bin/linker64` for 64-bit executables or `/system/bin/linker` for 32-bit executables. Shared libraries can omit the interpreter. The check does not establish whether every imported API exists at the requested minSdk.

`audit` and `build --audit` reject strong imports that bind to a known Android system library above the requested minSdk. For example, `memfd_create@LIBC_R` from `libc.so` requires API 30. A newer Android identification note, a weak import, or an unversioned name with an uncertain provider produces a warning instead. Check that your code handles missing symbols.

The offline table covers `libc.so`, `libdl.so`, `libm.so` and `liblog.so` in the portable Android stubs for APIs 21–37 (35–37 for RISC-V). It does not cover unknown symbols, runtime lookups or transitive dependencies. When updating the pack, regenerate it with `python3 scripts/android-api.py <unpacked-sysroot> > crates/cargo-portable/src/audit/elf/android_symbols.rs`.

### Auditing Haiku binaries

Haiku's kernel starts `runtime_loader` itself. `audit --target x86_64-unknown-haiku` and `--target i686-unknown-haiku` check architecture and reject an ELF interpreter or evidence of a foreign C runtime. A `libroot.so` dependency also fails an audit against other ELF targets. The audit does not verify Haiku API availability or distinguish GCC 2 from the modern x86 ABI.

### Auditing musl, BSD, illumos, and Solaris binaries

A musl, FreeBSD, NetBSD, OpenBSD, illumos, or Solaris `--target` checks the architecture and the target's standard loader path: `/lib/ld-musl-<arch>.so.1` for musl (for example `/lib/ld-musl-x86_64.so.1`), `/libexec/ld-elf.so.1` for FreeBSD, `/usr/libexec/ld.elf_so` for NetBSD, `/usr/libexec/ld.so` for OpenBSD, `/usr/lib/amd64/ld.so.1` for x86-64 illumos and Solaris, `/usr/lib/ld.so.1` for ARM64 illumos, and `/usr/lib/sparcv9/ld.so.1` for SPARC Solaris. Static binaries and shared libraries can omit the loader.

For FreeBSD, `audit` also lists imported `FBSD_1.x` symbol versions. Each `FBSD_1.x` first appeared in FreeBSD x+7.0, but FreeBSD backports symbols into older releases under the newer version. For example, FreeBSD 14.1 exports `execvpe` at `FBSD_1.8`. The vendored FreeBSD symbol lists do not record which point release added a symbol, so a version newer than the target release produces a warning, not a failure. Without a release suffix, the check uses the release that builds default to (14.0):

```console
$ cargo portable audit --target x86_64-unknown-freebsd.14.1 target/x86_64-unknown-freebsd/release/app
...
  warning:      FBSD_1.8 from libc.so.7 (execvpe) first appeared in FreeBSD 15.0; 14.1 has it only if backported
  target:       x86_64-unknown-freebsd.14.1: ok
```

Check that the oldest release you support exports the listed symbols, or test on it.

For DragonFly BSD, `audit` checks the x86-64 architecture and `/usr/libexec/ld-elf.so.2` interpreter. It does not infer minimum releases from `DF` symbol versions.

NetBSD and OpenBSD do not version their C library symbols. If you pin a release explicitly (for example, `audit --target x86_64-unknown-netbsd.10.1 app`), `audit` warns that it cannot verify the pin. The warning does not change the exit status. A passing audit does not establish that the requested release provides every imported symbol. Test on the oldest release you support.

musl also uses unversioned C library symbols. illumos and Solaris binaries link against unversioned stubs, so they carry no C library versions either.

### Rejecting absolute RPATH entries

Use `--deny-absolute-rpath`, with or without `--target`, to fail on any colon-separated `DT_RPATH` or `DT_RUNPATH` entry starting with `/` (such as `/home/build/lib`). Relative paths and `$ORIGIN/../lib` pass. By default, `audit` never expands path tokens or checks whether directories exist on the host.

### Checking deployed libraries recursively

Audit an application together with all of its transitive shared libraries inside a staged target root:

```sh
cargo portable audit --recursive --sysroot ./rootfs \
  --target aarch64-unknown-linux-gnu.2.17 ./rootfs/bin/app
```

Stage a target filesystem containing the real runtime libraries. The generated `cargo-portable` sysroot holds link stubs and is not a runtime filesystem.

`--recursive` requires both `--sysroot` and a Linux GNU `--target`. If the input names an interpreter, the audit follows symlinks at that exact path inside the root and checks the loader's ELF architecture, bitness, and byte order. A library with the same name elsewhere cannot substitute for it. A staged custom loader still fails the standard path check.

The audit traverses `DT_NEEDED` breadth-first, validates each library once against the same architecture, glibc pin, and optional `--deny-absolute-rpath` policy, and reports failures with their dependency chain (for example, `app -> libplugin.so -> libcodec.so: not found in sysroot`). `PT_INTERP` alone does not add a library to this graph.

For each dependency edge, the audit compares the consumer's version needs (`DT_VERNEED`) with the resolved library's definitions (`DT_VERDEF`), even when the files lack section headers. A later consumer can require a different version of an already loaded library. For example, `app -> libplugin.so -> libcodec.so: /lib/libcodec.so: version CODEC_2 not found` means the plugin needs a version the staged library does not define. `CODEC_3` alone cannot satisfy `CODEC_2`.

The audit matches the provider name against `DT_NEEDED`, the staged path, and the loaded library's `DT_SONAME`. If a dependency names an already loaded library, the audit reuses that library instead of checking a later filesystem candidate and its children. For example, if `/vendor/codec.so` loads first and declares `libcodec.so.1` as its SONAME, a plugin requesting `libcodec.so.1` must work with `/vendor/codec.so`.

The audit fails if a mandatory version need names no loaded provider, if `PT_DYNAMIC` points to different bytes than the loader maps, or if its file range ends before `DT_NULL`.

Like glibc, this check accepts a provider without a version definition table and skips needs marked `VER_FLG_WEAK`. A weak symbol alone does not make its version need weak. The glibc pin still uses the stricter optional-import rules above. A matching version does not guarantee that a particular symbol will resolve. Test the program in the deployment image.

Path resolution inside `--sysroot` follows these rules:

- Target absolute paths, including symlink targets, resolve relative to `--sysroot`.
- `$ORIGIN` and `${ORIGIN}` resolve to the directory of the object declaring the path. An input outside `--sysroot` has no target origin.
- `RUNPATH` replaces `RPATH` for that object's direct dependencies. Only `RPATH` propagates to descendants.
- After `RPATH` and `RUNPATH`, the search checks `/lib/<multiarch>` and `/usr/lib/<multiarch>` (for example `aarch64-linux-gnu`), then `/lib64` and `/usr/lib64` on 64-bit targets, then `/lib` and `/usr/lib`.
- A dependency name containing `/` resolves directly as a target path.
- An invalid or truncated ELF candidate fails the audit even if a later directory contains a valid library. A different ELF class or machine can still fall through to a compatible library.
- Empty and working-directory-relative search entries are ignored.
- `audit` never executes files or consults host libraries, environment search paths, loader caches, or `ld.so.conf`.

## Auditing iOS static archives

Inspect a Rust static library without Xcode, or check it against the deployment target of the app that will link it:

```sh
cargo portable audit libprobe.a
cargo portable audit --target aarch64-apple-ios.15.0 libprobe.a
cargo portable audit --target aarch64-apple-ios-sim.15.0 simulator/libprobe.a
cargo portable audit --target x86_64-apple-ios.15.0 intel-simulator/libprobe.a
```

Every Mach-O member must match the same architecture and platform: ARM64 device, ARM64 simulator, or x86-64 simulator. The highest minimum iOS version among the objects determines the archive's minimum. For example, an archive requiring iOS 14 passes a check for iOS 15, but one requiring iOS 15.1 fails. Without a version suffix, `--target` uses `IPHONEOS_DEPLOYMENT_TARGET` or the [default for the platform](../reference/targets.md#ios-static-libraries).

The same checks apply to [Mac Catalyst, tvOS, watchOS and visionOS](../reference/targets.md#other-apple-static-libraries). For example, `cargo portable audit --target aarch64-apple-tvos-sim.15.0 libprobe.a` rejects an ARM64 tvOS device library even if its deployment minimum is low enough.

## Auditing Mach-O binaries

`cargo portable audit` parses single-architecture and universal Mach-O files, reporting each slice's architecture, minimum macOS deployment version, linked dylibs, and `LC_RPATH` entries:

```sh
cargo portable audit --target universal2-apple-darwin.12.0 target/universal2-apple-darwin/release/hello
```

A Darwin `--target` verifies that the requested architecture slice is present (both `x86_64` and `aarch64` for `universal2`). When the target includes a version suffix, the check fails if a requested slice lacks a recorded macOS minimum or requires a newer version.

`audit` and `build --audit` also warn when a strong import needs a newer release than the explicit pin or, without a pin, the slice's recorded minimum. These warnings do not change the exit status. The check matches the exact library install name and symbol against the [built-in stub rules](macos.md). It also checks strong loads of UniformTypeIdentifiers before macOS 11.0. Coverage is partial: flat-namespace imports, missing symbol tables, dynamic lookups and unlisted APIs can escape detection.

`--deny-absolute-rpath` checks every slice's `LC_RPATH` entries.

## Auditing Windows PE executables and DLLs

`cargo portable audit` reads PE32 and PE32+ images on any host without loading DLLs or searching disk:

```sh
cargo portable audit app.exe plugin.dll
cargo portable audit --json --target x86_64-pc-windows-msvc app.exe plugin.dll
```

Passing a Windows target (`gnu`, `gnullvm`, or `msvc`) validates PE format, machine architecture, and bitness. MinGW checks also reject a direct import of the wrong C runtime when the expected runtime is absent: `gnu` expects MSVCRT and `gnullvm` expects UCRT. Static, mixed, and delay-only imports do not conclusively identify the runtime. `--deny-absolute-rpath` has no effect on PE files.

Keep these PE inspection limits in mind:

- The declared subsystem version is a header value, not a verified minimum Windows release.
- Runtime names identify direct DLL dependencies, not which compiler built the image.
- Delay-loaded DLLs may only be required when specific functions execute.
- Static libraries, transitive DLL dependencies, and libraries loaded dynamically through `LoadLibrary` are not listed.

## Machine-readable JSON output

Pass `--json` to write a JSON array of per-file results to stdout in input order, even when auditing a single file:

```sh
cargo portable audit --json --deny-absolute-rpath \
  --target x86_64-unknown-linux-gnu.2.28 app libplugin.so > audit.json
```

`audit` exits `0` if every file passes and `1` if any check fails. In JSON mode, `audit` continues inspecting remaining files after a file fails. Invalid CLI arguments still print a diagnostic to stderr instead of JSON.

Every entry includes `file`, `ok` (boolean), and `errors` (array of strings, empty on success). Unreadable or unparseable files contain only those three fields. Parsed files add format-specific fields:

### ELF fields

| Fields | Meaning |
| --- | --- |
| `format`, `arch`, `bits`, `endian` | `"elf"`, architecture, `32` or `64`, `"little"` or `"big"` |
| `interpreter`, `min_glibc`, `target` | Interpreter path, minimum glibc version such as `"2.34"`, and checked target; each is a string or `null` |
| `needed`, `rpath`, `runpath` | Ordered arrays of direct dependencies and search path entries, empty when absent |
| `requirements` | Array of version needs such as `{"library":"libc.so.6","name":"GLIBC_2.39","symbols":["pidfd_spawnp"],"optional":true}`; glibc entries include `optional`. Imported symbols are sorted and may be empty. |
| `android` | When detected, `declared_api` from the Android note, `min_api` from strong versioned imports above the ABI baseline (35 for RISC-V, 21 otherwise; each field is `null` if unknown), and `imports` with `symbol`, `library`, `version`, `api` and `weak`. A `null` version means the provider is uncertain. |
| `warnings` | Optional glibc versions, Android API warnings, FreeBSD symbol versions newer than the release, or unverifiable NetBSD and OpenBSD release pins, as diagnostic strings. Empty without `--target`. |
| `dependencies` | Added with `--recursive`; each entry has a `chain` (input followed by dependency names), target `path` (`null` if unresolved), `ok`, `errors`, and the ELF fields above on first parse. Later edges with missing versions get their own error entries. |

In recursive mode, `min_glibc` on each object describes that individual file, while the input's top-level `ok` and `errors` reflect the full traversal. A glibc 2.17 executable fails a 2.17 check if one of its libraries imports a `GLIBC_2.34` symbol.

### iOS archive fields

`format` is `"ios-archive"`, `arch` is `"aarch64"` or `"x86_64"`, and `platform` is the detected device or simulator triple. `min_ios` is the archive's minimum iOS version. `target` is the requested triple with its resolved deployment version, or `null` when omitted.

Mac Catalyst, tvOS, watchOS and visionOS archives use `"apple-archive"` for `format` and `min_version` in place of `min_ios`. `platform` identifies the exact Rust triple, including `-macabi` or `-sim` where applicable.

### Mach-O fields

| Fields | Meaning |
| --- | --- |
| `format`, `target` | `"macho"` and the requested target string (or `null`) |
| `warnings` | Deployment warnings for strong imports in selected slices |
| `slices` | Array of objects, each containing `arch`, `min_macos`, `dylibs`, `rpaths`, and `import_audit` |
| `slices[].import_audit` | `target` is the comparison version or `null` for unselected or non-macOS slices. `examined` counts imports with a library ordinal, or is `null` when unavailable. `findings` includes weak references, with `provider`, `symbol` (`null` for a library load), `since`, and `weak`. |

### PE fields

| Fields | Meaning |
| --- | --- |
| `format`, `kind`, `machine`, `arch`, `bits`, `endian` | `"pe"`, `"exe"` or `"dll"`, numeric COFF machine code, architecture, `32` or `64`, `"little"` |
| `subsystem`, `subsystem_version` | Subsystem name and declared `major.minor` string (for example `"console"` and `"6.0"`) |
| `imports`, `delay_imports` | DLL names in import table order, empty arrays when absent |
| `runtimes` | Recognized imports from both tables, such as `{"family":"MSVC","library":"VCRUNTIME140.dll"}`; families include `UCRT` (including `api-ms-win-crt-*`), `MSVCRT`, `MSVC`, and `MinGW` |

## Detecting portability regressions between releases

Pass the previous binary first. Both files must be ELF, both Mach-O, or both PE. The comparison reads direct requirements only. Raising a build pin without changing the binary's recorded requirements produces no change. Run a separate audit for `--target`, `--deny-absolute-rpath` or recursive checks.

```console
$ cargo portable audit --diff previous/app current/app
previous/app -> current/app (elf):
  regression: min glibc: 2.17 -> 2.34
  info: needed: added "libcodec.so"
```

| Format | Regression | Informational change |
| --- | --- | --- |
| ELF | Changed architecture or image kind, new or higher mandatory glibc or runtime requirement, new or changed interpreter, missing required interpreter | Lower or removed minimum, removal of an interpreter no longer needed, `DT_NEEDED`, ordered RPATH or RUNPATH |
| Android ELF | Higher declared API, mandatory imports or loader features raising the API floor, new non-PIE, text relocation or 16 KiB alignment problems | Weak or unversioned imports, removed requirements and loader improvements |
| Mach-O | Removed slice, higher or lost macOS minimum, new strong system import above the previous slice's known floor | Added slice, lower or newly known minimum, other known imports including weak imports, dylibs and ordered rpaths |
| PE | Changed machine or bitness | Direct and delay-loaded DLLs, compared separately and case-insensitively |

ELF comparisons group runtime versions by provider and family, so `GLIBCXX_3.4.10` is newer than `GLIBCXX_3.4.9`. An executable and a shared library are different image kinds, even when both use `ET_DYN`. Android-specific comparisons need Android metadata or a recognized Android interpreter on at least one side.

Mach-O matches slices by architecture. A higher declared minimum counts as a regression even if a previous strong import already required that version. For new strong imports, the previous floor includes both the declared minimum and known strong imports. Without a previous macOS minimum there is no known baseline to exceed.

The [Mach-O audit](#auditing-mach-o-binaries) must be able to inspect symbols in both slices to compare symbol imports. If coverage changes, `symbol_imports_examined` reports the change as informational (`true` or `false` for each slice). Known framework loads remain comparable without symbol tables when both slices declare macOS minimums.

Review library changes even when no regression is reported: the binary alone cannot tell whether a library ships with the application.

A successful comparison exits zero even with regressions. To fail a CI job on regressions or an unreadable or incompatible input, use:

```bash
set -o pipefail
cargo portable audit --json --diff previous/app current/app | jq -e '.ok and (.has_regressions == false)'
```

The JSON object contains `previous`, `current`, `ok` and `errors`. A completed comparison adds `format`, `has_regressions` and `changes`. Each change includes `field`, `arch` (Mach-O slice or `null`), `from`, `to` and `regression`. A `null` endpoint means absent or unknown. Identical requirements produce an empty `changes` array. Input errors set `ok` to `false` and exit nonzero.

### Checking additional ELF runtime versions

`--diff` compares the mandatory glibc minimum. To also check `GLIBCXX`, `CXXABI` and `GCC` versions, use the ordinary audit reports below.

A glibc pin can miss a change in the C++ runtime. For example, `@parcel/watcher-linux-x64-glibc` 2.4.1 and 2.5.0 both require glibc 2.14 and list the same five shared libraries. But 2.5.0 raised the highest `GLIBCXX` requirement from 3.4.19 to 3.4.22 and `CXXABI` from 1.3.5 to 1.3.9. Debian 8's `libstdc++.so.6` provides all the versions the older addon needs and lacks several the newer one needs.

In CI, compare the same ELF executable or shared library from two releases, **previous release first**. This Bash example requires `jq`. Replace the target and paths with yours:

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

The job fails if either audit fails. The comparison **reports changes for review**: it compares version components numerically, keeps each library's requirements separate, and reports `from: null` for a new requirement. To fail on any new or higher minimum, add `| .raised_minimums == []` after the output object inside the `jq` filter.

Check whether your oldest supported system supplies the new versions. Review `added_libraries` separately: a wheel can bundle a library under a new hashed name without adding a system dependency. Comparing every imported symbol also creates noise when the symbols change but the runtime minimum stays the same.
