# GNU rust-lld legacy callback ABI

The GNU driver brackets user inputs with `lld/crtbeginS.o` and `lld/crtendS.o`
when startup files are enabled. Other linkers keep the ordinary handle object
and manage legacy sections themselves. No changes to process entry, libc
wrappers or the separate shared-object finalizer are required.

* The ELF gABI (Dynamic Linking, Initialization and Termination Functions)
  specifies forward `DT_INIT_ARRAY` and reverse `DT_FINI_ARRAY` execution.
  Provide one ordinary slot in each array in the leading object. Thus legacy
  initialization precedes ordinary user slots and legacy destruction follows
  them, before the driver's earlier DSO finalizer. Priority slots retain their
  linker-defined positions.
* The Itanium C++ ABI §3.3.5 requires a distinct hidden `__dso_handle` per
  image. Preserve the observed self-address value. No extra libc imports,
  including for empty tables or links without default libraries.
* Legacy layout and order are compatibility conventions, not ELF requirements.
  Each writable `.ctors` and `.dtors` starts with an all-ones pointer word and
  ends with a zero word at hidden `__CTOR_END__` or `__DTOR_END__`, respectively.
  Use the target's pointer size, alignment and byte order. Between boundaries,
  invoke C `void(void)` pointers in reverse address order for constructors and
  increasing address order for destructors. Skip zero words, including linker
  alignment gaps. Do not rely on a null terminator to find the extent.
* No interposition across global loads. Each image runs its own tables on load
  and last close (or process exit), including a fresh cycle on reload. Leave
  registered cleanup to the existing finalizer. Malformed pointers, custom
  section layouts and suffixed legacy sections are outside this contract.

Inputs: repository architecture, driver ordering, existing runtime tests and
ELF metadata/data from the baseline at `4dd27353` (no disassembly). A source
declaration search also showed the generator signature, word-size expression,
two leading marker declarations and two hook declarations. Integration research
included the generator's introductory comment and the separate `dso_fini.rs`
assembly conventions. No previous callback bodies or upstream CRT sources
were consulted for design. This is a single
author workflow, not blind or separated-team clean-room certification. It
makes no licensing determination.
