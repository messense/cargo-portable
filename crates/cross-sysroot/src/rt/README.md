`targets.txt` lists extra compiler-rt builtins by Rust triple, without the
deployment version. Keep these lists narrow: the sysroot, Rust and explicit
libraries already provide most builtins. In particular, do not add a second
atomic lock table on targets with an existing atomic runtime.

`atomic.rs` rebases the generic dispatch and pointer hash on
[LLVM 20.1.8 atomic.c](https://github.com/llvm/llvm-project/blob/87f0227cb60147a26a1eeb4fb06e3b505e9c7261/compiler-rt/lib/builtins/atomic.c).
This is the current port base, not a claim about the original unversioned port.
Local adaptations include 64 cache-line-aligned locks, sequentially consistent
operations, volatile byte copies, ARMv5 loads and the wide integer ABI adapters.

To refresh `builtins/`, copy the same relative paths from LLVM's
`compiler-rt/lib/builtins` (llvmorg-20.1.8, license in LICENSE.TXT), except:

* `clear_cache.c` comes from llvmorg-22.1.0 for the s390x no-op.
* `freebsd_clear_cache.c` is local. LLVM's fallback aborts on RISC-V FreeBSD.
* `truncxfhf2.c` uses `SRC_80` directly to avoid double rounding via float.
* `include/` contains local freestanding headers for `-DNDEBUG`. MIPS uses
  libc's `_flush_cache` and needs no syscall declarations.

When adding a source, include its private header dependencies and check the
generated symbols for that target. Some upstream files compile to empty
objects on ABIs without the corresponding floating-point type.

`profile/` holds LLVM's profile runtime for `profiler.rs`: the files of
`compiler-rt/lib/profile` that ELF targets compile, plus `InstrProfData.inc`
and `instr_prof_interface.h` from `compiler-rt/include/profile` in
`include/profile/`. They come from rust-lang/llvm-project
0a5579eb649d3634a9c30ac873300cc2944fa070, the LLVM 23.1 of Rust 1.100.1 that
`scripts/build-clang.sh` also builds. When Rust moves to a new LLVM major,
refresh them from its `src/llvm-project` commit and update `LLVM_MAJOR`.

`sanitizer/` contains `msan_interface.h` and `common_interface_defs.h` from
`compiler-rt/include/sanitizer` at the same Rust LLVM commit. Refresh both
when updating the profile runtime.
