---
icon: lucide/clipboard-check
---

# Audit output and rules

Per-format validation rules, JSON output schemas, and regression comparison behavior for `cargo portable audit` and `cargo portable build --audit`. For task workflows and CI recipes, see [Audit binaries for portability](../guides/auditing.md). For conceptual background on what static auditing can and cannot detect, see [Portability baselines and audit limits](../explanation/portability-and-abi.md).

## ELF rules

### glibc version and optional imports

The ELF auditor checks glibc version requirements and optional imports with these rules:

- Without a version suffix, `--target` checks the oldest glibc Rust supports on that architecture.
- Executables and PIE binaries marked `DF_1_PIE` with `DT_NEEDED` dependencies must declare the standard `PT_INTERP` loader path for the target. Static binaries (including static PIE) and shared libraries may omit `PT_INTERP`.
- Binaries linked with `-z pack-relative-relocs` require `GLIBC_ABI_DT_RELR`, which counts as glibc 2.36.
- GNU ld can record `GLIBC_ABI_DT_X86_64_PLT` when linking with `-z mark-plt`. `audit` counts this marker as a mandatory glibc 2.43 requirement even with lazy binding. A version pin does not guarantee backports.
- GNU ld can record `GLIBC_ABI_GNU_TLS` on i386 and `GLIBC_ABI_GNU2_TLS` on i386 and x86-64. `audit` counts either marker as a mandatory glibc 2.43 requirement. Thread-local storage (TLS) relocations alone do not raise `min_glibc`. A binary without these markers can pass the audit and still encounter TLS bugs on an unpatched glibc.
- The minimum glibc version counts mandatory requirements only. A version need is classified as optional only when it has `VER_FLG_WEAK`, every symbol at that version index is an undefined `STB_WEAK` import, the import list is complete and nonempty, and the version sections match the tables the loader uses. Mixed bindings, copy relocations, and ABI markers such as `GLIBC_ABI_DT_RELR` stay mandatory.
- If `audit` can read a requirement but cannot confirm that it is optional, it treats the requirement as mandatory.
- If the version-need chain is truncated or its entry counts and links disagree, `audit` rejects the file even without `--target`.
- Optional versions above the pin emit a warning without failing the audit.

### x86-64 Linux GNU relocation addends

Unpatched glibc loaders before 2.36 can add a relocation addend to the resolved address. For pins below 2.36, `audit` applies the following rules unless a mandatory version already exceeds the pin.

- A nonzero `R_X86_64_GLOB_DAT` or eagerly bound `R_X86_64_JUMP_SLOT` addend fails the audit.
- A lazily bound `R_X86_64_JUMP_SLOT` with a nonzero addend produces a warning because `LD_BIND_NOW` or `RTLD_NOW` can force eager binding.

Relocation addends alone do not change `min_glibc`.

### Recursive ELF resolution rules

`--recursive` requires `--sysroot <root>` and a Linux GNU `--target`.

- If the input declares `PT_INTERP`, `audit` follows symlinks at that exact path inside `--sysroot` and checks the loader's ELF architecture, bitness, and byte order. A library with the same name elsewhere does not satisfy `PT_INTERP`, and a staged custom loader still fails the standard path check.
- `audit` traverses `DT_NEEDED` breadth-first and validates each library once against the target architecture, glibc pin, and optional `--deny-absolute-rpath` policy. `PT_INTERP` alone does not add a library to this graph. Failures report the dependency chain (for example, `app -> libplugin.so -> libcodec.so: not found in sysroot`).
- For every dependency edge, `audit` checks the consumer's `DT_VERNEED` entries against the resolved library's `DT_VERDEF` entries, even when section headers are stripped. Version names must match exactly (`CODEC_3` does not satisfy `CODEC_2`).
- Provider names match against `DT_NEEDED`, the staged path, and `DT_SONAME`. Once a library is loaded, later requests matching its name or SONAME reuse the loaded object instead of searching further.
- `audit` fails if a mandatory version need has no loaded provider, if `PT_DYNAMIC` points to different bytes than the loader maps, or if its file range ends before `DT_NULL`.
- Like glibc, dependency version matching accepts a provider without a version definition table and skips needs marked `VER_FLG_WEAK`. A weak symbol alone does not make its version need weak.

The recursive resolver searches paths inside `--sysroot` in this order:

1. Target absolute paths, including symlink targets, resolve relative to `--sysroot`.
2. `$ORIGIN` and `${ORIGIN}` resolve to the directory of the object declaring the path. An input outside `--sysroot` has no target origin.
3. `RUNPATH` replaces `RPATH` for that object's direct dependencies. Only `RPATH` propagates to descendants.
4. After `RPATH` and `RUNPATH`, `audit` searches `/lib/<multiarch>` and `/usr/lib/<multiarch>` (for example `aarch64-linux-gnu`), then `/lib64` and `/usr/lib64` on 64-bit targets, then `/lib` and `/usr/lib`.
5. A dependency name containing `/` resolves directly as a target path.
6. An invalid or truncated ELF candidate fails the audit even if a later directory contains a valid library. A different ELF class or machine falls through to later directories.
7. Empty and working-directory-relative search entries are ignored.
8. `audit` never executes files or consults host libraries, environment search paths, loader caches, or `ld.so.conf`.

### Android ELF rules

Both `audit --target` and `build --audit` check [Android loader requirements](https://android.googlesource.com/platform/bionic/+/master/android-changes-for-ndk-developers.md):

- Dynamically linked executables must be PIE and expect `/system/bin/linker64` (64-bit) or `/system/bin/linker` (32-bit). Shared libraries may omit the interpreter.
- GNU-only hashes and Android packed relocations require API 23; Android-specific RELR tags require API 28; standard RELR tags require API 30.
- On 64-bit Android, text relocations fail the audit. On ARM64 and x86-64, load segments incompatible with 16 KiB pages produce a warning. RISC-V uses 4 KiB pages and must declare the LP64D ABI.
- On 32-bit Android, text relocations produce a warning because enforcement depends on `targetSdk`.
- Strong imports binding to a known Android system library above `minSdk` fail the audit (for example, `memfd_create@LIBC_R` requires API 30). A newer Android identification note, a weak import, or an unversioned name with an uncertain provider produces a warning.
- The offline symbol table covers `libc.so`, `libdl.so`, `libm.so`, and `liblog.so` for APIs 21 to 37 (35 to 37 for RISC-V). It does not cover unknown symbols, runtime lookups, or transitive dependencies.

### Other ELF platforms

Expected `PT_INTERP` paths for dynamic executables (static binaries and shared libraries may omit `PT_INTERP`):

| Target family | Expected interpreter | Version check notes |
| --- | --- | --- |
| Linux musl | `/lib/ld-musl-<arch>.so.1` | Unversioned C library symbols. |
| FreeBSD | `/libexec/ld-elf.so.1` | Warns on `FBSD_1.x` versions newer than the requested release (default 14.0). `FBSD_1.x` first appeared in FreeBSD `x + 7.0`, and FreeBSD backports symbols under newer versions. |
| NetBSD | `/usr/libexec/ld.elf_so` | Unversioned C library symbols. Explicit release pins (for example `x86_64-unknown-netbsd.10.1`) emit a warning without changing the exit status. |
| OpenBSD | `/usr/libexec/ld.so` | Unversioned C library symbols. Explicit release pins emit a warning without changing the exit status. |
| DragonFly BSD | `/usr/libexec/ld-elf.so.2` | Checks x86-64 architecture and interpreter; does not infer minimum releases from `DF` symbol versions. |
| illumos / Solaris (x86-64) | `/usr/lib/amd64/ld.so.1` | Links against unversioned stubs. |
| illumos (ARM64) | `/usr/lib/ld.so.1` | Links against unversioned stubs. |
| Solaris (SPARC V9) | `/usr/lib/sparcv9/ld.so.1` | Links against unversioned stubs. |
| Haiku (`x86_64`, `i686`) | None (`runtime_loader` is kernel-loaded) | Rejects any ELF interpreter or foreign C runtime; `libroot.so` fails audits against other ELF targets. Does not check Haiku API availability or distinguish GCC 2 from modern x86 ABI. |

## Mach-O and Apple archive rules

Mach-O binaries and Apple static archives follow these validation rules:

- Mach-O import warnings match exact library install names and symbols against the [built-in macOS stub rules](macos-stubs.md#deployment-floor-checks), including strong loads of `UniformTypeIdentifiers` before macOS 11.0. Warnings do not change the exit status.
- Coverage is partial. Flat-namespace imports, stripped symbol tables, dynamic lookups, and unlisted APIs are not detected.
- Apple static archives must contain uniform Mach-O members matching the requested architecture and platform (device, simulator, or Mac Catalyst). The highest member minimum version determines the archive minimum.

## Windows PE limits

Static PE inspection has these limits:

- The declared subsystem version is a header value, not a verified minimum Windows release.
- Runtime names identify direct DLL imports, not which compiler produced the image.
- Static, mixed, and delay-only imports do not conclusively identify MSVCRT versus UCRT for MinGW target checks.
- Delay-loaded DLLs may only be required when specific code paths execute.
- Static libraries, transitive DLL dependencies, and libraries loaded with `LoadLibrary` are not listed.

## JSON output schemas

With `--json`, `audit` writes a JSON array of per-file objects in input order. Invalid CLI arguments print diagnostics to stderr rather than JSON.

Every entry includes:

- `file` (string)
- `ok` (boolean)
- `errors` (array of strings, empty on success)

Unreadable or unparseable files include only those three fields. Parsed files add the format-specific fields below.

### ELF fields

| Fields | Meaning |
| --- | --- |
| `format`, `arch`, `bits`, `endian` | `"elf"`, architecture, `32` or `64`, `"little"` or `"big"`. |
| `interpreter`, `min_glibc`, `target` | Interpreter path, minimum glibc version such as `"2.34"`, and checked target; each is a string or `null`. |
| `needed`, `rpath`, `runpath` | Ordered arrays of direct dependencies and search path entries, empty when absent. |
| `requirements` | Array of version needs such as `{"library":"libc.so.6","name":"GLIBC_2.39","symbols":["pidfd_spawnp"],"optional":true}`. glibc entries include `optional`. Symbols are sorted and may be empty. |
| `android` | When detected, includes `declared_api` from the Android note, `min_api` from strong versioned imports above the ABI baseline (35 for RISC-V, 21 otherwise; each field is `null` if unknown), and `imports` with `symbol`, `library`, `version`, `api`, and `weak`. A `null` version means the provider is uncertain. |
| `warnings` | Diagnostic strings for optional glibc versions, sanitizer targets pinned below glibc 2.34, lazy x86-64 PLT addends, Android API or 16 KiB `PT_LOAD` alignment or 32-bit text relocation warnings, FreeBSD symbol versions newer than the release, or unverifiable NetBSD and OpenBSD release pins. Empty without `--target`. |
| `dependencies` | Present with `--recursive`. Each entry has `chain` (input followed by dependency names), target `path` (`null` if unresolved), `ok`, `errors`, and the ELF fields above on first parse. Later edges with missing versions get separate error entries. |

In recursive mode, `min_glibc` on each object describes that individual file, while the input's top-level `ok` and `errors` reflect the full traversal.

### iOS and Apple archive fields

| Format value | Fields |
| --- | --- |
| `"ios-archive"` | `arch` (`"aarch64"` or `"x86_64"`), `platform` (detected device or simulator triple), `min_ios` (archive minimum iOS version), `target` (requested triple with resolved deployment version, or `null`). |
| `"apple-archive"` (Mac Catalyst, tvOS, watchOS, visionOS) | `arch`, `platform` (exact Rust triple including `-macabi` or `-sim`), `min_version`, `target` (requested triple with resolved deployment version, or `null`). |

### Mach-O fields

| Fields | Meaning |
| --- | --- |
| `format`, `target` | `"macho"` and the requested target string (or `null`). |
| `warnings` | Deployment warnings for strong imports in selected slices. |
| `slices` | Array of objects containing `arch`, `min_macos`, `dylibs`, `rpaths`, and `import_audit`. |
| `slices[].import_audit` | `target` is the comparison version or `null` for unselected or non-macOS slices. `examined` counts imports with a library ordinal, or is `null` when unavailable. `findings` includes weak references, with `provider`, `symbol` (`null` for a library load), `since`, and `weak`. |

### PE fields

| Fields | Meaning |
| --- | --- |
| `format`, `kind`, `machine`, `arch`, `bits`, `endian` | `"pe"`, `"exe"` or `"dll"`, numeric COFF machine code, architecture, `32` or `64`, `"little"`. |
| `target` | Requested target string (`string` or `null`). |
| `subsystem`, `subsystem_version` | Subsystem name and declared `major.minor` string (for example `"console"` and `"6.0"`). |
| `imports`, `delay_imports` | DLL names in import table order, empty arrays when absent. |
| `runtimes` | Recognized imports from both tables, such as `{"family":"MSVC","library":"VCRUNTIME140.dll"}`. Families include `UCRT` (including `api-ms-win-crt-*`), `MSVCRT`, `MSVC`, and `MinGW`. |

## Regression diff rules

`cargo portable audit --diff <previous> <current>` compares direct requirements between two binaries of the same format. Raising a build pin without changing recorded requirements produces no diff.

| Format | Regression | Informational change |
| --- | --- | --- |
| ELF | Changed architecture or image kind, new or higher mandatory glibc or runtime requirement, new or changed interpreter, missing required interpreter | Lower or removed minimum, removal of an interpreter no longer needed, `DT_NEEDED`, ordered RPATH or RUNPATH |
| Android ELF | Higher declared API, mandatory imports or loader features raising the API floor, new non-PIE, text relocation, or 16 KiB alignment problems | Weak or unversioned imports, removed requirements, loader improvements |
| Mach-O | Removed slice, higher or lost macOS minimum, new strong system import above the previous slice's known floor | Added slice, lower or newly known minimum, other known imports including weak imports, dylibs, ordered rpaths |
| PE | Changed machine or bitness | Direct and delay-loaded DLLs, compared separately and case-insensitively |

The `--diff` command applies these per-format comparison rules:

- ELF comparisons group runtime versions by provider and family (so `GLIBCXX_3.4.10` is newer than `GLIBCXX_3.4.9`). Executables and shared libraries are distinct image kinds even when both use `ET_DYN`. Android rules activate when either side has Android metadata or an Android interpreter.
- Mach-O matches slices by architecture. A higher declared minimum is a regression even if a previous strong import already required that version. For new strong imports, the previous floor includes both the declared minimum and known strong imports. If symbol inspection coverage changes across versions, `symbol_imports_examined` reports the change as informational.

### `--diff --json` schema

A `--diff --json` run emits one JSON object:

| Field | Type | Meaning |
| --- | --- | --- |
| `previous`, `current` | string | Input file paths. |
| `ok` | boolean | `true` when comparison succeeded; `false` on input errors (with nonzero exit status). |
| `errors` | array of strings | Input or comparison errors. |
| `format` | string | `"elf"`, `"macho"`, or `"pe"` (present when `ok` is `true`). |
| `has_regressions` | boolean | `true` if any entry in `changes` has `regression: true`. |
| `changes` | array of objects | Entries with `field`, `arch` (Mach-O slice or `null`), `from`, `to`, and `regression`. A `null` endpoint means absent or unknown. |

For CI recipes that fail on `--diff` regressions or compare `GLIBCXX`, `CXXABI`, and `GCC` minimums with `jq`, see [Audit binaries for portability](../guides/auditing.md#detect-portability-regressions-between-releases).
