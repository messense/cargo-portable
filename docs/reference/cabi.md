---
icon: lucide/binary
---

# CABI v2 file format

CABI v2 is the internal database format that `cross-sysroot` embeds in its
binary. The `cargo-portable` CLI does not accept CABI files as input.

A CABI file describes the ELF shared libraries available to a linker for one
ABI family. Each combination of a target and a release identifies a **cell**.
A supported cell contains a snapshot of library names, shared object names
(SONAMEs), and exported definitions. The file contains no executable code.

You can determine whether a cell exists from the uncompressed header. The
compressed body describes all cells together. A **coverage mask** selects the
cells in which a record applies. A **chain** lists all variants of one symbol.
Two symbols with identical histories use the same chain.

## Data types and notation

The following declarations specify the file in byte order. They use C notation
with variable-length fields. No structure has padding or alignment gaps.
An array contains exactly the indicated number of elements. The rightmost
index varies fastest. Counts and lengths appear only where declared.

| Type | Representation |
| --- | --- |
| `Byte` | One unsigned octet. Bit 0 is the least significant bit. |
| `UInt` | An unsigned 64-bit integer in its shortest unsigned LEB128 representation. |
| `String` | A `UInt` byte count followed by that many ASCII bytes. |
| `Suffix` | One or more ASCII bytes followed by a zero byte. The zero byte is not part of the string. |
| `Row` | `W` consecutive bytes, where `W` is the release count divided by eight and rounded up. |

Each `UInt` byte contributes seven bits, low group first. Bit 7 indicates
another byte. For example, 127 is `7f` and 128 is `80 01`. A tenth byte can
only be `01`. Readers reject overflow, incomplete values, and redundant bytes.
All IDs start at zero and must index an existing entry.

### String values

Each expression matches the entire value. Comparisons use unsigned ASCII
bytes, distinguish case, and place a proper prefix before a longer string.

| Field | Allowed values |
| --- | --- |
| Family | `[a-z0-9][a-z0-9_-]*` |
| Target | `[A-Za-z0-9][A-Za-z0-9_.-]*` |
| Library, version label, symbol | `[A-Za-z_.$][A-Za-z0-9_.$]*` except names beginning with `__cabi_` |
| SONAME | `[A-Za-z0-9_+-][A-Za-z0-9_.+-]*` |

## File structure

```c
struct CABIFile {
    Byte    magic[4];
    Byte    version;
    UInt    headerLength;
    Header  header;
    Byte    zlibStream[];
};
```

| Field | Description |
| --- | --- |
| `magic` | The four bytes `43 41 42 49` (`CABI`). |
| `version` | The byte `02`. An incompatible layout or ordering rule requires a new version. |
| `headerLength` | Length in bytes of `header` alone. The file through the end of `header` occupies at most 65,536 bytes. |
| `header` | The target and release axes and their support matrix. |
| `zlibStream` | One complete [RFC 1950](https://www.rfc-editor.org/rfc/rfc1950) stream with no preset dictionary. The inflated body occupies at most 16,777,216 bytes. |

Writers use compression level 9. Equal snapshots produce identical file prefixes
and inflated bodies. Compressed bytes can vary across zlib implementations.
Readers verify the checksum and reject truncation, a second stream, and unused
bytes in the header, body, or file. A header-only lookup need not read the stream.

### Header

```c
struct Header {
    String  family;
    UInt    T;
    String  targets[T];
    UInt    R;
    UInt    releases[R][3];
    Row     support[T];
};
```

The family must match the expected family. Both counts are positive. Targets
increase strictly in ASCII order. Releases increase strictly by numeric major,
minor, and patch components, in that order. The caller resolves target aliases
and release floors before looking up an exact cell.

For target `t` and release `r`, the support bit is bit `r % 8` of byte
`r / 8` in row `t`, using integer division. Unused high bits of the last byte
are zero. Every target and every release occurs in at least one supported
cell. A clear bit means unsupported. A set bit permits an empty snapshot.

### Body

```c
struct Body {
    UInt     L;
    Front    labels[L];
    UInt     C;
    Row      coverage[T][C];
    UInt     B;
    Library  libraries[B];
    UInt     K;
    Chain    chains[K];
    UInt     assignments[sumOfSymbolCounts];
};
```

| Field | Description |
| --- | --- |
| `labels` | The `L` distinct ELF version labels in ASCII order. A label can predate the earliest release. |
| `coverage` | The rows of `C` distinct masks. Each target contributes one row for every mask. |
| `libraries` | The `B` libraries in ASCII order by name. |
| `chains` | The `K` distinct chains in order by complete encoded bytes. |
| `assignments` | One chain ID for each symbol, in library order and then symbol order. No count precedes this array. |

Every label, mask, and chain must have a reference. A body with no libraries
consists of `00 00 00 00`. A body with only empty libraries has SONAME masks
but no labels, chains, or assignments.

## String records

```c
struct Front {
    UInt  prefixLength;
    UInt  suffixLength;
    Byte  suffix[suffixLength];
};
```

The first `prefixLength` bytes of the preceding reconstructed value followed
by `suffix` form the current value. The prefix length is zero for the first
entry. For every later entry it equals the longest common prefix of the two
values. The suffix is nonempty. Each table increases strictly.

Labels and library names have separate predecessors. Each library starts new
SONAME and symbol tables. Symbol names use the same prefix rule with a
different arrangement of bytes, as shown in the [library record](#library-record).

## Coverage masks

A logical mask concatenates its rows in target order. Each row uses the same
bit positions as `support`. At least one bit is set. Every set bit must also
be set in `support`.

The **presence integer** has bit `t` set when target `t` has a nonzero row.
It has no fixed width and occupies no space in the file. Coverage IDs increase
first by this integer, then lexicographically by logical mask bytes. Readers
can compare presence bits from the highest target index down.

The file groups rows by target. Row `(t, c)` begins at byte `(t * C + c) * W`
relative to the start of `coverage`. The block occupies `T * C * W` bytes.
It occupies zero bytes when `C` is zero.

For example, two targets and nine releases give two bytes per row.

| Coverage ID | Presence integer | Target 0 | Target 1 |
| --- | --- | --- | --- |
| 0 | 1 | `01 00` | `00 00` |
| 1 | 2 | `00 00` | `00 01` |
| 2 | 3 | `02 00` | `01 00` |

The twelve bytes in the file are `01 00 00 00 02 00 00 00 00 01 01 00`.

## Library record

```c
struct Library {
    Front   name;
    UInt    N;
    Soname  sonames[N];
    UInt    S;
    UInt    prefixLengths[S];
    Suffix  suffixes[S];
};

struct Soname {
    Front  name;
    UInt   coverageID;
};
```

Each library has at least one SONAME. The `N` SONAMEs increase strictly by
name. Their masks are pairwise disjoint. Their union defines library presence.
Exactly one SONAME applies in each cell where the library exists, even if the
library exports no symbols there.

`S` counts distinct symbol names and can be zero. All prefix lengths precede
all zero-terminated suffixes. For example, `aa`, `ab`, and `ac` have prefix
lengths `00 01 01` and suffix bytes `61 61 00 62 00 63 00`.

## Variant chains

A chain contains one or more variant records. Bit 7 of `flags` is clear only
on the last record. The following declaration shows optional fields in their
file order. An absent field occupies no bytes.

```c
struct Variant {
    Byte  flags;
    UInt  coverageID;
    UInt  labelID;       /* bit 6 */
    UInt  size;          /* object or TLS */
    UInt  storageID;     /* bit 5 */
};
```

| Bits | Mask | Meaning |
| --- | --- | --- |
| 0 and 1 | `03` | Kind. 0 denotes a function, 1 an object, and 2 a thread-local storage (TLS) object. Readers reject 3. |
| 2 | `04` | Weak binding when set, global otherwise. |
| 3 | `08` | Default version. Requires bit 6. |
| 4 | `10` | Protected visibility when set, default visibility otherwise. |
| 5 | `20` | Shared storage. Requires an object or TLS object of positive byte size. |
| 6 | `40` | Versioned definition. `labelID` indexes `labels`. |
| 7 | `80` | Another variant follows in this chain. |

### Record order and dictionary order

For each symbol, the writer merges cells with the same optional label ID,
flags excluding bit 7, size, and optional storage ID. The resulting variants
increase strictly by that numeric tuple. Absent values precede present values.
Functions compare with size zero. The coverage ID does not break ties.

The writer sets continuation bits after sorting and encodes the final IDs.
The dictionary contains each complete byte sequence once, in strictly
increasing unsigned lexical order. For otherwise identical function records,
coverage ID 256 (`00 80 02`) precedes 255 (`00 ff 01`). Neither first use
nor reference count affects the order.

### Assignment constraints

Each variant mask must be a subset of the referencing library's presence.
For a given symbol, variants with the same optional label have disjoint masks.
Unversioned and default definitions together also have disjoint masks. Several
compatibility versions can coexist without a default.

## Storage groups

A storage ID identifies shared link-time storage within one library and one
cell. A **definition key** consists of a symbol name and an optional version
label, in that order. A missing label sorts first. A library cannot repeat a
key within a cell.

Each group contains at least two distinct keys of the same kind and positive
byte size. Binding, visibility, and versions can differ. For example,
`sys_nerr@GLIBC_2.2.5` and `_sys_nerr@GLIBC_2.2.5` share one group. Their
`GLIBC_2.12` counterparts share another.

### Group construction

For ELF input, the writer partitions eligible exported definitions by section
index, symbol value, kind, and byte size. Only defined objects and TLS objects
in ordinary sections with positive sizes qualify. Undefined, absolute, common,
and reserved section indices do not qualify. Different sizes at one address
form separate partitions. Singletons have no ID.

Sources without addresses require explicit ABI relationships. A name, size,
or default version alone does not establish sharing. The writer rejects an
ambiguous mapping.

The minimum key identifies each group. For each library, the writer collects
the distinct minima across all cells and numbers them consecutively from zero
in increasing order. Every member carries the ID, including the minimum.
The writer computes these IDs before merging variants. A change of minimum
changes the ID. The same ID can describe different kinds or sizes in disjoint
cells.

### Group validation

Readers validate assignments across the entire matrix before selecting a
snapshot. Within each library the IDs have no gaps and their minimum keys
increase strictly. For each ID the following conditions apply.

- The union of masks for the minimum key equals the union for all members.
- Every bit of that union occurs for at least two distinct keys.
- Masks for different kinds or sizes never overlap.

After family filtering, the stub allocates one region per surviving group
with the group's size and strictest alignment. A lone survivor retains its
storage. An independent zero-size definition retains ELF size zero and
reserves at least one backing byte. Stub addresses do not guarantee distinct
runtime addresses or determine how a linker handles copy relocations.

## Reader and emitter limits

Readers check counts, products, offsets, and integer conversions before use.
They bound inflation, reconstructed strings, and expanded assignments. Failure
returns an error without a partial snapshot.

The following limits belong to `cross-sysroot`, independently of the file
format. The reader allows 16 MiB of reconstructed body strings. Its work budget
is 67,108,864 units. In the table, `M` is `T * W`.

| Record | Units per occurrence |
| --- | ---: |
| Label | 32 |
| Library or dictionary variant | 128 |
| SONAME | `64 + M` |
| Symbol name | 64 |
| Variant in an assigned chain | `256 + 2 * M` |

The generator and stub builders require library keys to match
`[A-Za-z_][A-Za-z0-9_]*` because `rustc` uses `stub_` followed by the key as
a crate name. This restriction does not apply to symbols such as `.div` and
`.mcount`. The generator and builders reject `.` and names beginning with
`.L` or `$` as assembler tokens. FreeBSD filters private definitions before
the builder checks the remaining tokens.

The emitter allows 16 MiB of selected symbol and version text, counting each
occurrence. It checks output names case-insensitively and reserves paths for
linker scripts, archives, and startup objects.

## Example file

This file describes family `test`, target `x`, release `1.0.0`, and library
`c` with SONAME `libc.so`. Two four-byte objects, `aa` and `ab`, share storage
ID 0. The function `ac` has no version.

The uncompressed prefix contains a 13-byte header.

```text
43 41 42 49 02 0d 04 74 65 73 74 01 01 78 01 01 00 00 01
```

The zlib stream immediately follows the prefix. Its inflated bytes are shown
below in field order.

```text
00 01 01 01 00 01 63 01 00 07 6c 69 62 63 2e 73 6f 00
03 00 01 01 61 61 00 62 00 63 00 02 00 00 21 00 04 00 01 01 00
```

Chain 0 is `00 00`. Chain 1 is `21 00 04 00`. The last three bytes assign
chain 1 to both objects and chain 0 to the function.
