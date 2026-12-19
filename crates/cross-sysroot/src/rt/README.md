`targets.txt` lists extra compiler-rt builtins by Rust triple, without the
deployment version. Keep these lists narrow: the sysroot, Rust and explicit
libraries already provide most builtins. In particular, do not add a second
atomic lock table on targets with an existing atomic runtime.

To refresh `builtins/`, copy the same relative paths from LLVM's
`compiler-rt/lib/builtins` (llvmorg-20.1.8, license in LICENSE.TXT), except:

* `clear_cache.c` comes from llvmorg-22.1.0 for the s390x no-op.
* `truncxfhf2.c` uses `SRC_80` directly to avoid double rounding via float.
* `include/` contains local freestanding headers for `-DNDEBUG`. MIPS uses
  libc's `_flush_cache` and needs no syscall declarations.

When adding a source, include its private header dependencies and check the
generated symbols for that target. Some upstream files compile to empty
objects on ABIs without the corresponding floating-point type.
