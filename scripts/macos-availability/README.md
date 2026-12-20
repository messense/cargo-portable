# macOS system library availability prototype

This experiment compares **stub declarations**, **upstream API history** and
**observed exports** without changing the linker or `cargo portable audit`.
An upstream omission is a candidate for a warning. An upstream declaration
cannot establish that Apple enabled the feature in the shipping library.

## Reproduce the #69 inventory

Run from the repository root with `uv` and Python 3.11+. The input directory
determines the scope. Main before #69 has only three `lib*.tbd` files. For the
23-provider experiment use #69's stubs, including Zig's `libSystem`:

```sh
git fetch origin refs/pull/69/head
dir=.cache/macos-availability
mkdir -p "$dir/stubs"
git archive FETCH_HEAD crates/cross-sysroot/data |
  tar -x -C "$dir/stubs" --strip-components=3
uv run scripts/macos-availability/generate.py "$dir/stubs" "$dir/cache" "$dir/db.json.gz"
python3 scripts/macos-availability/inspect_db.py "$dir/db.json.gz" \
  --lookup 21A559 arm64 /usr/lib/libsqlite3.dylib _sqlite3_error_offset
```

The generator downloads missing inputs, verifies the SHA-256 of every input
in `sources.lock` even on cache hits, and writes gzip-compressed JSON. The
lookup needs only Python's standard library. Use exact Mach-O install names
and symbol spellings. Linker aliases such as `-lcurses` resolve to the same
provider as `-lncurses`. Frameworks and vendored C++ runtimes are out of scope.

## Read each source separately

- `providers` contains the sorted symbol inventory by install name and architecture.
  It expands Objective-C classes and metaclasses, follows Zig's in-file
  re-exports, keeps ABI suffixes, and excludes `$ld$` linker directives.
- `architectures.*.sdk` compares that inventory with nine [Open SDKs](https://github.com/tpoechtrager/osxcross-open-sdk/releases/tag/232a9d8).
  Each `listed` bit corresponds to the same position in `versions`: 1 means
  listed, 0 means omitted. A missing key means no match. These are **SDK**
  versions, not macOS runtime boundaries. For example, all nine SDKs list
  `sqlite3_error_offset`, including those predating SQLite 3.38.
- `builds` selects stable `dyldCache` component versions from
  [starhaven-io/macOSdb](https://github.com/starhaven-io/macOSdb/tree/1ece8752b1a955dcafeb6b6a0007d4483c08f35b/data)
  ([CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)). Use the build ID,
  because one OS version can have multiple builds. No nearest-release fallback.
- `added_in` comes from curl manual pages. `upstream` uses the same bit order
  as `sdk`, keyed by component version. It samples SQLite, Expat, bzip2,
  libpcap and ncurses declarations plus libxml2's symbol map. It does not
  evaluate conditional compilation. `upstream_estimate` is null for Intel,
  unmatched symbols, untracked libraries and missing versions, including
  Apple's SQLite 3.39.5. Keep `sources` and `credits` with the data.

## Validate locally without shipping runtime indexes

Runtime validation requires `scan-macos-runtime.rs` from
[PR #57](https://github.com/messense/cargo-portable/pull/57). That example
must land separately. Until then, run it from a separate checkout of #57
and set `indexes` to the directory containing its gzip JSON indexes. The
inventory above works without the scanner. Do not commit or distribute the
indexes or the optional private observations file.

```sh
python3 scripts/macos-availability/inspect_db.py "$dir/db.json.gz" \
  --compare "$indexes"/*.gz --private "$dir/local.gz" > "$dir/validation.csv"
python3 scripts/macos-availability/inspect_db.py "$dir/db.json.gz" \
  --private "$dir/local.gz" --lookup 22A380 x86_64 /usr/lib/libsqlite3.dylib _sqlite3_error_offset
```

`--compare` resolves all providers, including the 16 without component
versions. It tests the Apple silicon component estimate against both caches
as an experiment. The CSV counts each symbol once per provider, build and
cache architecture. `unresolved` means the provider or a required re-export
could not be inspected. `unmodeled` means resolution succeeded but no upstream
estimate exists. The remaining four columns compare predictions and observations.

`--private` stores only per-candidate states keyed to the database digest.
`runtime_exports` reports each matching cache separately: true for present,
false for absent, null for unresolved, and an empty object without an exact
sample. Exports do not prove calling conventions or application behavior.

## Review a deployment floor

Use the component and source histories to nominate a boundary. Before adding a
system library rule to `GATED` in `scripts/update-macos-stubs.py`, compare the
same install name and exact symbol in the last preceding minor release and
the first release of the new minor. Check `arm64e` and `x86_64` separately,
and `x86_64h` when present. Require a resolved absence before and a resolved
export after. A missing image, a component version bump or a header declaration
alone does not qualify. Keep ABI suffixes: `_wgetdelay$NCURSES60` and
`_wgetdelay` have different histories.

Use the `OS` image from the Apple UniversalMac restore archive on Big Sur and
Monterey, and `Cryptex1,SystemOS` for Ventura and Sonoma shared caches. Verify
the archive checksum and `BuildManifest.plist` build number before scanning.
For each index, `inspect_db.resolve(index, install_name, symbol)` follows
forwarded symbols and re-exports. Compare the result with the rule on every
sample, including later releases, and investigate any reversals.

The 63 system library rules matched all 35 cache samples across 14 builds.
These are the boundary pairs; the other controls were 11.0.1 (20B29), 12.1
(21C52), and 12.6 (21G115).

| Floor | Absent on | Present on | Rules |
| --- | --- | --- | ---: |
| 11.6 | 11.5.2 (20G95) | 11.6 (20G165) | 2 |
| 12.0 | 11.6 (20G165) | 12.0.1 (21A559) | 16 |
| 12.3 | 12.2.1 (21D62) | 12.3 (21E230) | 8 |
| 13.0 | 12.6.1 (21G217) | 13.0 (22A380) | 21 |
| 13.2 | 13.1 (22C65) | 13.2 (22D49) | 3 |
| 14.0 | 13.6 (22G120) | 14.0 (23A344) | 13 |

The 12.0 rule hides symbols on Big Sur. The first public Monterey restore
image was 12.0.1. The [factory-only 12.0 build](https://api.appledb.dev/ios/macOS;21A344.json)
was not tested, so the minor boundary does not establish patch-level support
on those Macs. Raising the floor to 12.0.1 would also reject ordinary 12.0
deployment targets without evidence that the factory build lacked the symbols.

Xcode 27.3 marks `pcap_init` available in 12.1, but `libpcap.A.dylib` lacks
that export on 12.1, 12.2.1, 12.3, 12.6 and 12.6.1 on all three sampled
architectures. Keep the 13.0 floor. Conversely, an early export does not
override a later documented API introduction: Core Audio process taps retain
their SDK floor of 14.2. The four framework rules are separate from the table.

## Check libSystem through its umbrella install name

```sh
python3 scripts/macos-availability/libsystem.py "$dir/db.json.gz" "$indexes"/*.gz
```

Regenerate the inventory first. The Zig stub uses both whole-library
`reexported-libraries` and individual `reexports`. The latter contribute 22
names per architecture, including `_memcpy`. An importer names
`/usr/lib/libSystem.B.dylib` even when the implementation lives in
`libsystem_kernel.dylib`. Check the umbrella, following aliases, re-exports
and symbol forwards, rather than requiring the same implementation library
in each release.

Supply paired `arm64e` and `x86_64` indexes for one build per release.
The summary also checks `x86_64h` when available. It separates names that
disappear, differ across architectures or cannot be resolved. A first
observation bounds an introduction only between the builds tested. For
example, `_freadlink` is present in 12.3, but the public SDK marks it 13.0.
Keep export availability distinct from documented API support.

The `LIBSYSTEM` rules in `scripts/update-macos-stubs.py` cover 64 names
with matching availability annotations for both architectures in Xcode 27.3.
The runtime comparison used 67 caches across 27 builds from 11.0.1 to 14.4.
Use the later of the documented introduction and observed availability.
The same 12.0 factory-build caveat applies here.

| SDK floor | Last control before the floor | First sample at or above it | Rules |
| --- | --- | --- | ---: |
| 11.3 | 11.2 (20D64) | 11.3 (20E232) | 1 |
| 11.4 | 11.3 (20E232) | 11.4 (20F71) | 1 |
| 12.0 | 11.6 (20G165) | 12.0.1 (21A559) | 5 |
| 12.1 | 12.0.1 (21A559) | 12.1 (21C52) | 1 |
| 13.0 | 12.6.1 (21G217) | 13.0 (22A380) | 24 |
| 14.0 | 13.6 (22G120) | 14.0 (23A344) | 19 |
| 14.4 | 14.3.1 (23D60) | 14.4 (23E214) | 13 |

For an end-to-end probe, call `libc::mkfifoat` from a Rust binary and build
`universal2-apple-darwin.12.6.1` without `SDKROOT`. The linker should reject
the strong import and suggest 13.0. A guarded `weak_import` should still link.
The driver checks the final Mach-O because filtering `libSystem.tbd` would
break weak references and miss copies of the stub such as `libc.tbd`.

## Samples that do not establish a deployment floor

For Intel, inspect the standalone dylibs in Apple's combo updates with
`dyld_info -arch x86_64 -exports` and follow the re-exports listed by
`-dependents`. All providers resolved on 10.12.6 (16G29), 10.13.6 (17G65),
10.14.6 (18G84) and 10.15.7 (19H2). Of 36 SDK candidates, 15 first appeared
in the 10.13.6 sample as expected, 11 in 10.14.6 and seven in 10.15.7.
Three signpost APIs marked 10.14 already appeared in 10.13.6:
`os_signpost_id_make_with_pointer`, `os_signpost_id_generate` and
`os_signpost_enabled`. These updates cannot establish availability in the
initial releases. All 81 strong libSystem imports in the release `hello`
fixture targeting 10.12 resolved in all four samples.

For newer systems, compare the 14.6.1 (23G93) caches with `dlsym` on a
`RTLD_FIRST` handle for `/usr/lib/libSystem.B.dylib`, dropping the leading
Mach-O underscore. Native arm64 and Rosetta x86_64 agreed on all 42 names.
Rosetta is not a separate Intel installation.

| SDK annotation | Candidates | 14.6.1 | 15.8.4 (24H326) | 26.7.3 (25G342) | 27.3 (26C62) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 15.0 | 15 | 0 | 15 | 15 | 15 |
| 15.4 | 1 | 0 | 1 | 1 | 1 |
| 26.0 | 15 | 0 | 0 | 15 | 15 |
| 26.4 | 7 | 0 | 0 | 7 | 7 |
| 27.0 | 4 | 0 | 0 | 0 | 4 |

These counts cannot distinguish 15.0 from 15.4 or 26.0 from 26.4. For
example, check `strchrnul` on 15.3 and 15.4 before enforcing its SDK floor.
