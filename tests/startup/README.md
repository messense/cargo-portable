# Linux GNU executable startup contract

One dynamically linked LP64 PIE per target must work unchanged on glibc 2.28
and newer, including runtimes on the other side of 2.34. This is an acceptance
specification for C and ordinary Rust `std` executables. It describes interfaces
and observations, without prescribing startup code. The sources are public ABI
documents, ELF metadata and black-box runs of the public CLI and Debian binaries.
No startup source or disassembly is needed.

## The executable enters from the interpreter, not a C caller

The [ELF gABI, program loading](https://gabi.xinuos.com/elf/07-pheader.html)
and [dynamic linking, §§8.1 and 8.6](https://gabi.xinuos.com/elf/08-dynamic.html)
distinguish the interpreter from the executable. Require an ELF64 little-endian
`ET_DYN` executable with a valid relocated entry (`e_entry`, conventionally
`_start`) and `PT_INTERP` as below. Entry has no ordinary caller to return to.
Do not assume a fixed load address or rely on unspecified register contents.

| Target | Interpreter | Entry and call constraints |
| --- | --- | --- |
| x86-64 | `/lib64/ld-linux-x86-64.so.2` | [AMD64 psABI §§3.2–3.4](https://gitlab.com/x86-psABIs/x86-64-ABI/-/jobs/artifacts/master/raw/x86-64-ABI/abi.pdf?job=build): initial RSP aligned to 16, RDX carries the loader finalizer. For ordinary integer/pointer calls use RDI, RSI, RDX, RCX, R8, R9 then stack; RSP aligned to 16 before a call, RSP + 8 aligned on callee entry. |
| AArch64 | `/lib/ld-linux-aarch64.so.1` | [AAPCS64 §§6.1, 6.4, 6.8](https://github.com/ARM-software/abi-aa/blob/main/aapcs64/aapcs64.rst): SP aligned to 16 at public interfaces and on stack accesses through SP; integer/pointer arguments in x0–x7. Treat incoming x0 as the GNU loader finalizer convention, **not** as argc or a guarantee of AAPCS64. |

The AMD64 initial stack layout is also the Linux convention assumed here on
AArch64: a machine word for argc, argc pointers to argument strings, a null
pointer, environment pointers, another null, then auxiliary type/value pairs
ending at `AT_NULL`. Preserve the vectors, string bytes, nulls and auxiliary
data. Do not infer locations from string lengths or assume nonempty arguments.
See [execve(2)](https://man7.org/linux/man-pages/man2/execve.2.html) and
[getauxval(3)](https://man7.org/linux/man-pages/man3/getauxval.3.html).

**Separate entry observation:** for the AArch64 Debian control linked without
`-pie` to make `e_entry` fixed, QEMU `-d cpu` register samples at the loader's
first PC and executable entry showed SP divisible by 16 at executable entry.
Subtracting the loader's ELF entry offset from its first PC gave the load base.
Incoming x0 was base + 0xdc48 (2.28) or base + 0x37c0 (2.41), inside the
respective executable `PT_LOAD`; x1 was 4 on 2.28 and was not 4 on 2.41.
These addresses are not requirements. This supports, but does not prove, the
identity of the callback. The DSO destructor is the functional check. The
[Arm SysV ABI](https://github.com/ARM-software/abi-aa/blob/main/sysvabi64/sysvabi64.rst)
describes initialization responsibilities, not a complete Linux entry register map.

## A 2.28 link must retain the old symbol version

[LSB Core 4.1, `__libc_start_main`](https://refspecs.linuxfoundation.org/LSB_4.1.0/LSB-Core-generic/LSB-Core-generic/baselib---libc-start-main-.html)
describes a binary interface: main function, integer argc, argv, initializer,
finalizer, loader finalizer, stack end, in that order. Preserve the original
argument vector, stack boundary and loader cleanup capability. libc must get
the chance to initialize the process, call the program's C-ABI main once and
handle its return as `exit(status)`. The LSB's internal steps are illustrative;
it does not guarantee which callbacks may be null on each glibc release or
specify a byte offset for stack end. Do not assume a modern runtime's handling
of absent callbacks suffices on 2.28. Require the observable lifecycle below.

`readelf -W --dyn-syms` on the four Debian `libc.so.6` files showed these
`__libc_start_main` exports (`@@` default, `@` compatibility):

| Target | 2.28 | 2.41 | Required executable import |
| --- | --- | --- | --- |
| x86-64 | `@@GLIBC_2.2.5` | `@GLIBC_2.2.5`, `@@GLIBC_2.34` | `@GLIBC_2.2.5` |
| AArch64 | `@@GLIBC_2.17` | `@GLIBC_2.17`, `@@GLIBC_2.34` | `@GLIBC_2.17` |

These are measurements, not generic ELF rules. A `GLIBC_2.34` dependency
cannot resolve on these old runtimes. Check **all** executable GLIBC version
needs against 2.28, including Rust's, and reject private or nonnumeric needs.
The version ceiling alone cannot establish symbol availability, so execute
the same file with both matching loader/library sets.

## Each lifecycle event must occur once

The C oracle is exactly `PQDABML21bad` on stdout, for both `return 37` and
`exit(73)`, with the corresponding process status. Each character is a separate
write, so a failure before buffered I/O flushes is visible.

| Bytes | Required behavior |
| --- | --- |
| `PQ` | Executable preinit entries in forward order after relocation, before dependency constructors. Never replay them on executable entry. |
| `D` | Constructor of the needed shared library. |
| `AB` | Executable init array in forward order. `A` also checks argc, argv, envp, `environ` and `getenv`; `!` means mismatch. |
| `ML` | Main checks the same inputs, registers two exit handlers and calls the dependency. Status 90 indicates input or registration failure. |
| `21` | Main's `atexit` registrations in reverse order. |
| `ba` then `d` | Executable fini array in reverse order, then dependency destructor. |

The gABI §8.6 orders dependencies and arrays. Where present, `DT_INIT` precedes
the object's init array and `DT_FINI` follows its fini array. Do not impose a
total order on unrelated dependencies. [POSIX exit](https://pubs.opengroup.org/onlinepubs/9799919799/functions/exit.html)
specifies reverse registration order and normal termination; the parent sees
the low eight status bits through ordinary wait status. The exact trace,
including the executable constructor receiving `(argc, argv, envp)` and envp
matching `environ` before mutation, is a GNU compatibility requirement verified
against Debian, not a portable C constructor signature. The harness supplies
`./probe`, `two words`, an empty string, and `return` or `exit`, with the sole
environment entry `CHECK=a b=c`.

Rust must reach the compiler-provided main boundary without depending on a
private Rust ABI. The Rust probe checks an init-array counter of one, arguments,
environment, allocation, thread creation/join, `rust` plus newline on stdout
and status 53 via [Termination](https://doc.rust-lang.org/std/process/trait.Termination.html).
It does **not** contribute a preinit entry.

## Rerun the opt-in matrix

Use an x86-64 Debian 13 host with Python 3, GNU binutils, Clang and LLD with
both backends, `qemu-user`, `libc6-arm64-cross`, `libgcc-s1-arm64-cross`,
native libc6 and libgcc-s1, curl, dpkg, Rust and Cargo. Modern libraries must
be glibc 2.41 in `/lib/x86_64-linux-gnu` and `/usr/aarch64-linux-gnu/lib`.
Use a trusted disposable environment: this runs old binaries. From the repo
root, extract the archived packages **without installing** them:

```sh
set -eu
export PATH=/usr/lib/llvm-20/bin:$PATH
rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
root="$PWD/target/startup-debs"
mkdir -p "$root"
for arch in amd64 arm64; do
  for pkg in g/glibc/libc6_2.28-10+deb10u1 g/glibc/libc6-dev_2.28-10+deb10u1 g/gcc-8/libgcc1_8.3.0-6; do
    curl -fsSL "https://archive.debian.org/debian/pool/main/${pkg}_${arch}.deb" \
      -o "$root/${pkg##*/}_${arch}.deb"
  done
done
(cd "$root" && sha256sum -c -) < tests/startup/debian.sha256
for arch in amd64 arm64; do
  for file in "$root"/*_"$arch".deb; do dpkg-deb -x "$file" "$root/$arch"; done
done
cargo build --release --locked
python3 tests/startup/check.py target/release/cargo-portable "$root"
```

For the release comparison, substitute the extracted `cargo-portable` from
[v0.11.2](https://github.com/messense/cargo-portable/releases/tag/v0.11.2),
`cargo-portable-x86_64-unknown-linux-gnu.tar.xz` (published SHA-256
`a56d354731c72855a3da11438e630354d766bdb7895df9973ac574316b5a806a`).
The Debian hashes record the downloads used here, not independent signatures.

The runner builds the same C object and DSO for both links. The positive
control uses Debian 2.28 `Scrt1.o`, `crti.o`, `crtn.o`, libc and
`libc_nonshared.a` with LLD. The candidate uses `cargo-portable cc`; Rust uses
`cargo-portable build`, both targeting `.2.28`. Each run invokes the matching
loader with cache disabled and an explicit library path. The runner checks the
libc banner, ELF entry, interpreter, versions and two-pointer C preinit size.
It exits nonzero on discrepancies or setup errors. No known failure is waived.
The nested Cargo workspace and manual runner stay outside default CI.

## Results and limits

On Debian 13 with Clang/LLD 20.1.8, binutils 2.44, rustc 1.101.0 and QEMU
10.0.13, the verified release and the checkout's local release binary gave
the same results. The 2.28 packages were `2.28-10+deb10u1`; newer libc banners
were `2.41-12+deb13u6` (native) and `2.41-11` (AArch64 cross).

| Architecture | Runtime | Debian C, both modes | v0.11.2 C, both modes | v0.11.2 Rust |
| --- | --- | --- | --- | --- |
| x86-64 | 2.28 | pass | `PQDPQABML21bad` | pass |
| x86-64 | 2.41 | pass | `PQDPQABML21bad` | pass |
| AArch64 (QEMU) | 2.28 | pass | `PQDPQABML21bad` | pass |
| AArch64 (QEMU) | 2.41 | pass | `PQDPQABML21bad` | pass |

All six ELF checks passed per run. The highest Rust GLIBC need was 2.28 on
both targets. All eight candidate C executions returned the right status but
repeated `PQ` after `D`, so the runner exited 1. This isolates a behavioral
difference between links, not its internal cause.

The matrix straddles 2.34 but does not run that exact release, every intervening
version, native Arm hardware, or direct kernel interpreter selection. It does
not inspect stack contents, stack-end offsets, every call's alignment, legacy
init/fini tags in isolation, empty environments, privileged execution, unwind
metadata or Rust panic paths. It checks direct executable needs, not a recursive
dependency audit. Static linking, alternative libcs and abnormal exit are outside
this contract.
