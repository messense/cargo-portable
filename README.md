# cargo-portable

[![CI](https://github.com/messense/cargo-portable/workflows/CI/badge.svg)](https://github.com/messense/cargo-portable/actions?query=workflow%3ACI)
[![Crates.io](https://img.shields.io/crates/v/cargo-portable.svg)](https://crates.io/crates/cargo-portable)
[![docs.rs](https://docs.rs/cargo-portable/badge.svg)](https://docs.rs/cargo-portable/)

Cross-compile Rust projects to Linux (any glibc version or musl), macOS,
Windows, FreeBSD, NetBSD, and WASI using only the rustup toolchain. Pure
Rust builds need nothing besides `rustup`. C dependencies need a stock clang;
[C++ dependencies](#c-and-c-dependencies) using libc++ need clang 16+, Apple
clang 15+, or a compatible zig clang. No Docker, gcc, or cross-compiler
sysroot is required.

```sh
rustup target add aarch64-unknown-linux-gnu
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

## Installation

Prebuilt binaries for Linux, macOS, and Windows are attached to each
[GitHub release](https://github.com/messense/cargo-portable/releases):

```sh
# Linux and macOS
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.sh | sh

# Windows
powershell -ExecutionPolicy Bypass -c "irm https://github.com/messense/cargo-portable/releases/latest/download/cargo-portable-installer.ps1 | iex"

# With cargo-binstall
cargo binstall cargo-portable

# From source
cargo install cargo-portable
```

## Usage

Run any Cargo build command through `cargo portable` with `--target`:

```sh
cargo portable build --release --target x86_64-unknown-linux-gnu.2.17
cargo portable check --target aarch64-unknown-linux-musl
cargo portable test --no-run --target aarch64-apple-darwin
cargo portable build --release --target universal2-apple-darwin
```

Supported Cargo subcommands are `build`, `check`, `clippy`, `test`, `run`,
`rustc`, `doc`, `install`, and `bench`. Other subcommands, including ones
you install such as `cargo nextest`, run with the same environment, and
`--target` goes after their own subcommand words:

```sh
cargo portable nextest run --target x86_64-unknown-linux-gnu.2.17
```

Without an explicit `--target`, Cargo subcommands pass through to Cargo
without preparing wrappers or a sysroot. Cargo's own target configuration
still applies. For `cargo portable metadata --filter-platform`, the wrapper
strips supported glibc and BSD version suffixes before Cargo queries rustc.
Arguments after `--` go through unchanged.

To pick a toolchain, put it before `portable`, as in
`cargo +nightly portable build`.

`install` works from any directory, as `cargo install` does:

```sh
cargo portable install --target x86_64-unknown-linux-musl ripgrep
```

Rustup installs targets per toolchain. If the project pins Rust in
`rust-toolchain.toml`, run `rustup target add` in the project directory,
using the target triple without any version suffix.

### Running cross-compiled programs and tests

`run` and `test` use Cargo's normal execution behavior by default. To run a
single target through an emulator, install it on `PATH` and pass `--runner`
before `--`. Cargo passes everything after `--` to the program or test harness.

```sh
cargo portable run --target aarch64-unknown-linux-gnu.2.17 \
  --runner qemu --runtime /usr/aarch64-linux-gnu -- 'two words'
cargo portable test --target armv7-unknown-linux-musleabihf --runner qemu -- --nocapture
cargo portable run --target x86_64-pc-windows-gnu --runner wine
cargo portable test --target wasm32-wasip1 --runner wasmtime
```

For Linux, `qemu` selects the QEMU user-mode executable for the target, such
as `qemu-aarch64`. Static musl needs no runtime. For glibc or dynamic musl,
pass a root containing the target loader and shared libraries. For example,
on Debian, install `qemu-user`, `libc6-arm64-cross` and `libgcc-s1-arm64-cross`
for the first command. `--runtime` sets `QEMU_LD_PREFIX` (like `qemu -L`).
The glibc version suffix controls linking only. **The generated sysroot
contains link stubs and cannot run programs.**

Use `wine` for Windows targets supported by your Wine installation and
`wasmtime` for WASI. An existing Cargo runner in `.cargo/config.toml`,
`CARGO_TARGET_<TRIPLE>_RUNNER` or `--config` takes precedence, including
over `--runtime`. Use Cargo's runner setting for custom commands or flags.

### Discover targets and check prerequisites

```sh
cargo portable targets
cargo portable targets --json
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17
cargo portable doctor --target aarch64-unknown-linux-gnu.2.17 --project \
  --native-prefix /opt/deps/aarch64 --json
```

`targets` lists supported Rust-to-clang mappings even when the selected Rust
toolchain lacks the standard library. **Installed** means Rust has the target
library directory, not that all SDKs and native tools are ready. JSON returns
an array of objects with `target`, `installed` (boolean, or `null` if rustc
couldn't be queried) and `mappings`. Each mapping has `rust`, `clang` and
`baseline` (a string or `null`). `universal2-apple-darwin` has two mappings
and needs both Rust targets installed.

`doctor` checks rustc, rust-lld, the Rust target, deployment baseline, SDKs
and cache path. It exits nonzero for blockers and suggests fixes. Missing
clang or incompatible libc++ support only matters for native dependencies.
Neither command builds the project, prepares a sysroot, writes to the cache
or fetches assets. The cache check inspects directory metadata without a
write test. A later build can still need downloads, such as MinGW libraries
or C headers.

Add `--project` to inspect the current project or pass `--manifest-path
path/to/Cargo.toml` with it. Doctor runs `cargo metadata --frozen` for the
Rust target without running build scripts. If Cargo needs a lockfile or
uncached sources, doctor falls back to workspace declarations and warns that
the results are incomplete. Run `cargo fetch` to enable the full check.

Doctor looks for native dependencies, checks the target's `pkg-config`
search paths and flags bindgen configuration problems. Pass the same
`--native-prefix` you plan to build with to check headers, library
architectures (including ELF objects in static archives) and shared
libraries' glibc requirements. These are **advisory checks**: metadata
cannot tell which libraries a build script will actually use.

With or without `--project`, `--json` prints one object with `ok` and a
`checks` array. Each check has a `check` identifier, `message`, `target`
(`null` for host-wide checks) and `level` (`ok`, `info`, `optional`,
`warning` or `blocker`). Only blockers set `ok` to `false` and cause a
nonzero exit status.

### Pinning glibc and BSD versions

Append a version suffix to `--target` to pin the minimum OS runtime version:

- **glibc**: `--target aarch64-unknown-linux-gnu.2.17` pins glibc 2.17
  (`manylinux2014`). Without a suffix, glibc targets default to the oldest
  version Rust supports on that architecture (2.17 on most targets, 2.29 on
  `riscv64gc`, and 2.36 on `loongarch64`).
- **FreeBSD and NetBSD**: `--target x86_64-unknown-freebsd.15` or
  `--target x86_64-unknown-netbsd.10.1` pins the minimum OS release.

By default Cargo puts every version of a target in `target/<triple>/`, so
building `.2.17` after `.2.28` replaces the previous artifacts. Use
`--isolated` to keep them side by side and `--audit` to check what you ship.
The flags work independently:

```sh
cargo portable build --isolated --audit --target x86_64-unknown-linux-gnu.2.17
cargo portable build --isolated --audit --target x86_64-unknown-linux-gnu.2.34
```

`--isolated` puts the first build under
`target/cargo-portable/isolated/x86_64-unknown-linux-gnu.2.17/x86_64-unknown-linux-gnu/debug/`.
`--target-dir` or Cargo's configured target directory replaces the initial
`target/`. Multiple targets share one directory keyed by the sorted set of
deployment targets. Run separate commands for different pins of one triple.

After Cargo succeeds, `--audit` checks the executables and shared libraries
Cargo reported, including cached outputs and merged universal2 images. It
skips host build scripts, proc macros and static archives. The checks match
`cargo portable audit --target`: architecture and glibc requirements on
Linux GNU, slices and explicit deployment pins on macOS, and format and
architecture on Windows. Unsupported targets, no linked outputs, or failed
checks give a nonzero exit status. Diagnostics go to stderr. With
`--message-format=json`, stdout remains Cargo's JSON stream, so use the
command's exit status for CI even when Cargo reports `build-finished` success.

### Auditing ELF deployment requirements

`cargo portable audit` reads an ELF binary or shared library and reports its
architecture, interpreter, direct dependencies (`DT_NEEDED`), and the minimum
glibc its symbol version requirements imply. It only parses the file, so it
works on any host and for any architecture:

```console
$ cargo portable audit target/aarch64-unknown-linux-gnu/release/hello
target/aarch64-unknown-linux-gnu/release/hello:
  architecture: aarch64 (ELF64, little-endian)
  interpreter:  /lib/ld-linux-aarch64.so.1
  needed:       libgcc_s.so.1, libc.so.6
  min glibc:    2.34 (GLIBC_2.34 from libc.so.6)
```

In CI, pass `--target` with a glibc version to fail when a binary needs a
newer glibc than that, or is built for another architecture. The output
lists each imported symbol that exceeds the pin:

```console
$ cargo portable audit --target aarch64-unknown-linux-gnu.2.28 target/aarch64-unknown-linux-gnu/release/hello
...
  target:       aarch64-unknown-linux-gnu.2.28: needs glibc 2.34, newer than 2.28, for
    gettid@GLIBC_2.30 (libc.so.6)
    __libc_start_main@GLIBC_2.34 (libc.so.6)
    ...
cargo-portable: error: target/aarch64-unknown-linux-gnu/release/hello needs a newer glibc than aarch64-unknown-linux-gnu.2.28
```

Without a version suffix, `--target` checks against the oldest glibc Rust
supports on that architecture, as builds do. Binaries linked with
`-z pack-relative-relocs` require `GLIBC_ABI_DT_RELR`, which glibc 2.36
introduced, and `audit` counts it as 2.36.

`audit` also lists the `GLIBCXX_*`, `CXXABI_*` and `GCC_*` versions the
file imports and the libraries that provide them. These do not count toward
the glibc pin. It reports both `DT_RPATH` and `DT_RUNPATH` when present.
Use `--deny-absolute-rpath` with or without `--target` to reject any
colon-separated entry starting with `/`, such as `/home/build/lib`.
Relative paths and `$ORIGIN/../lib` pass. By default `audit` never expands tokens or
checks whether directories or libraries exist on the host.

```sh
cargo portable audit --json --deny-absolute-rpath \
  --target x86_64-unknown-linux-gnu.2.28 app libplugin.so > audit.json
```

`--json` writes one array to stdout in input order, even for one file.
The command exits 0 if every file passes and 1 otherwise. JSON mode keeps
checking the remaining files after an error. Invalid arguments still
produce a diagnostic on stderr instead of a JSON report.

Each result has `file`, `ok` (boolean) and `errors` (an array of diagnostic
strings, empty on success). Unreadable or unparseable files have only these
fields. Parsed ELF files also include:

| Fields | Meaning |
| --- | --- |
| `format`, `arch`, `bits`, `endian` | `"elf"`, architecture, 32 or 64, `"little"` or `"big"` |
| `interpreter`, `min_glibc`, `target` | Interpreter path, minimum glibc version such as `"2.34"`, and target checked, each a string or `null` if absent |
| `needed`, `rpath`, `runpath` | Ordered arrays of direct dependencies and individual search path entries, empty if absent |
| `requirements` | Array of version needs, for example `{"library":"libc.so.6","name":"GLIBC_2.34","symbols":["__libc_start_main"]}`. Imported symbols are sorted and may be empty. |

#### Check the libraries you deploy

```sh
cargo portable audit --recursive --sysroot ./rootfs \
  --target aarch64-unknown-linux-gnu.2.17 ./rootfs/bin/app
```

Use a staged target filesystem containing the actual runtime libraries.
`--recursive` requires both `--sysroot` and `--target`. It follows `DT_NEEDED`
breadth-first, checks each library once against the same architecture, glibc
pin and optional `--deny-absolute-rpath` policy, and reports failures with
their chain, such as `app -> libplugin.so -> libcodec.so: not found in sysroot`.
The interpreter is reported but is not a `DT_NEEDED` dependency.

Target absolute paths, including symlink destinations, start at the sysroot.
`$ORIGIN` and `${ORIGIN}` use the directory of the object declaring the path.
An input outside the sysroot has no target origin. RUNPATH replaces RPATH
for that object's direct dependencies; only RPATH passes down to descendants.
After these paths, the search checks `/lib/<multiarch>` and `/usr/lib/<multiarch>`
(for example `aarch64-linux-gnu`), `/lib64` and `/usr/lib64` on 64-bit targets,
then `/lib` and `/usr/lib`. A dependency containing `/` uses its target path
directly. Empty and working-directory-relative search entries are ignored.
The audit never runs the files or uses host libraries, environment search
paths, loader caches or `ld.so.conf`.

With `--json`, each parsed input gains a `dependencies` array. Entries include
the first `chain` (input followed by dependency names), target `path` (`null`
if unresolved), `ok`, `errors` and, when parsed, the same ELF fields as above.
`min_glibc` always describes the individual file. The input's `ok` and `errors`
cover the whole traversal, so a 2.17 application fails a 2.17 check if one of
its libraries imports a `GLIBC_2.34` symbol.

### Auditing Windows executables and DLLs

`cargo portable audit` reads PE32 and PE32+ images on any host. It never
runs the file, loads DLLs or searches for them on disk.

```sh
cargo portable audit app.exe plugin.dll
cargo portable audit --json --target x86_64-pc-windows-msvc app.exe plugin.dll
```

A Windows target (`gnu`, `gnullvm` or `msvc`) checks the PE format, machine
architecture and bitness. The declared subsystem version is a header value,
not a verified minimum Windows version. Runtime names identify direct DLL
dependencies, not the compiler that built the image. Delay-loaded DLLs may
only be needed when a particular function runs. Static libraries, transitive
dependencies and DLLs opened dynamically with `LoadLibrary` aren't listed.

Parsed PE files use the same `file`, `ok`, `errors` and nullable `target`
fields as ELF reports. `--deny-absolute-rpath` has no effect on PE.

| Fields | Meaning |
| --- | --- |
| `format`, `kind`, `machine`, `arch`, `bits`, `endian` | `"pe"`, `"exe"` or `"dll"`, numeric COFF machine code, architecture, 32 or 64, `"little"` |
| `subsystem`, `subsystem_version` | Subsystem and declared major.minor string, for example `"console"` and `"6.0"` |
| `imports`, `delay_imports` | DLL names in each import table's order, empty arrays if absent |
| `runtimes` | Recognized imports from both tables, for example `{"family":"MSVC","library":"VCRUNTIME140.dll"}`. Families include UCRT (including `api-ms-win-crt-*`), MSVCRT, MSVC and MinGW. |

### Use with plain Cargo, CI, and maturin

`cargo portable env` prepares the sysroot and wrappers and prints the
environment variables for plain `cargo` or tools that invoke `cargo`
themselves:

```sh
cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell] [--cmake] [--bindgen]
```

For example, building a `manylinux2014` (`glibc 2.17`) wheel for `aarch64`
from any host:

```sh
rustup target add aarch64-unknown-linux-gnu
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
maturin build --release --target aarch64-unknown-linux-gnu --compatibility manylinux2014
```

Pass `--cmake` to also export `CMAKE_TOOLCHAIN_FILE_<target>` for crates
that use `cmake-rs`, keeping CMake's `find_path` and `find_library` from
picking up host headers or libraries. Pass `--bindgen` to also export
`BINDGEN_EXTRA_CLANG_ARGS_<target>` with the target and header pack flags
for `bindgen`. Build commands set it automatically for cross targets and
for glibc or musl on the host triple when `Cargo.lock` lists `bindgen`, the
lockfile is missing, or you pass `--features`, `-F`, or `--all-features`.
These flags can enable bindgen without adding it to the lockfile.

For Autotools projects that run `configure --host=$TARGET`, cross builds
and `cargo portable env` (except MSVC and WASI) prepend tools such as
`aarch64-unknown-linux-gnu-gcc` to `PATH` so they use `cargo-portable`'s
pinned sysroot instead of any pre-installed cross toolchain. Unprefixed
commands such as `gcc` still build for the host.

Use `cargo portable sysroot --target <target>` to prepare and print the
cached sysroot path for a target.

### Preparing for offline builds

Install the Rust targets and fetch your project's Cargo dependencies separately.
Then warm cargo-portable's cache with the same target specs, Rust toolchain and
compiler you will use offline:

```sh
rustup target add aarch64-unknown-linux-gnu x86_64-unknown-linux-musl
cargo fetch --locked
cargo portable prepare --target aarch64-unknown-linux-gnu.2.17 \
    --target x86_64-unknown-linux-musl --cxx
cargo portable build --offline --target aarch64-unknown-linux-gnu.2.17
```

`prepare` needs no Cargo project. It prepares each sysroot (including
rust-mingw where needed) and C headers. `--cxx` also builds the matching
libc++ and libc++abi with clang or Zig. MSVC uses Microsoft's STL instead:
run `cargo portable fetch-msvc-sdk --arch <arch>` and accept the license
separately, or set `CARGO_PORTABLE_MSVC_SDK`. For macOS, `prepare` uses the
built-in stubs. If you need a full SDK, set `SDKROOT` to one before building.

Cargo's `--offline` and `--frozen` disable cargo-portable downloads during
setup and in compiler and linker wrappers. Set `CARGO_NET_OFFLINE=true` for
standalone commands or wrappers from `cargo portable env`. Local generation
still works, so pure Rust builds that need no downloads can start with an
empty cache. To prepare without network access, use `prepare --offline` with
local inputs. Pinned tarballs in `CARGO_PORTABLE_DATA` populate the same
cache as downloads. Keep that variable set for custom or unpacked packs.

`cargo portable cache dir` prints the cache root. `cache list` lists managed
entries and `cache verify` checks their SHA-256 fingerprints against the
contents recorded when created, without contacting a server. Mutable wrapper
directories only have an ownership check. Verification detects local changes;
it does not authenticate the cache. Only reuse caches from trusted sources.

Run `cargo portable cache clean` **between builds** to remove managed entries,
including fetched SDKs. It leaves lock files, unmarked entries from older
versions, unrelated directories, project outputs, Cargo and rustup alone.
Use `CARGO_PORTABLE_CACHE_DIR` to isolate a cache or restore it in CI.

### Node.js addons with napi-rs

Set the glibc version in `cargo portable env` and give `napi build` the
plain Rust triple. The napi CLI runs `cargo metadata` directly, so setting
`CARGO=cargo-portable` alone won't handle a version suffix there.

```sh
rustup target add aarch64-unknown-linux-gnu
eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17)"
napi build --platform --release --target aarch64-unknown-linux-gnu
```

For musl, disable static CRT linking so rustc can emit the addon's `cdylib`:

```sh
rustup target add x86_64-unknown-linux-musl
eval "$(cargo portable env --target x86_64-unknown-linux-musl)"
RUSTFLAGS="-C target-feature=-crt-static" \
  napi build --platform --release --target x86_64-unknown-linux-musl
```

For `windows-gnu`, napi-rs may also require `LIBNODE_PATH` pointing to a
directory containing `libnode.dll` and a matching `libnode.dll.a` import
library. Scope ELF linker flags such as `-Wl,-z,nodelete` to Linux in your
Cargo config: `cfg(target_env = "gnu")` matches MinGW too.

### musl shared libraries and musllinux wheels

musl targets link statically by default, and rustc builds no `cdylib` for
them. With `-C target-feature=-crt-static`, rustc builds the `cdylib` and
links binaries dynamically against `libc.musl-<arch>.so.1`, Alpine's soname,
which auditwheel's musllinux policy requires; binaries load
`/lib/ld-musl-<arch>.so.1`. The unwinder links statically, as in static
builds, so libc is the only dependency and wheels need nothing bundled:

```sh
eval "$(cargo portable env --target x86_64-unknown-linux-musl)"
RUSTFLAGS="-C target-feature=-crt-static" \
  maturin build --release --target x86_64-unknown-linux-musl --compatibility musllinux_1_2
```

A `cargo portable cc` link with `-shared` is dynamic too; C executables stay
static.

### Compile C and C++ without Cargo

`cargo portable cc` and `cargo portable c++` run the same C and C++ driver
that Cargo builds use, with the same sysroot, headers, `libc++`, and
`rust-lld` link, for one `--target`:

```sh
cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello
cargo portable c++ --target x86_64-pc-windows-gnullvm hello.cpp -o hello.exe
cargo portable cc --target aarch64-apple-darwin -c util.c -o util.o
```

Every argument other than `--target` goes to the driver, which accepts the
usual gcc and clang flags (`-c`, `-I`, `-D`, `-L`, `-l`, `-Wl,...`). For
build systems that need a compiler path, such as CMake or `./configure`, use
the `CC_<target>` and `CXX_<target>` wrappers from `cargo portable env`.

### Faster linking with mold or wild

Links use `rust-lld` by default. For Linux targets, pass `-fuse-ld=mold` or
`-fuse-ld=wild` to link with [mold](https://github.com/rui314/mold) or
[wild](https://github.com/davidlattimore/wild) instead, keeping the same
sysroot and glibc pin:

```toml
# .cargo/config.toml
[target.x86_64-unknown-linux-gnu]
rustflags = ["-C", "link-arg=-fuse-ld=mold"]
```

The linker must be on `PATH`, or named by path (`-fuse-ld=/path/to/mold`).
clang's `--ld-path=/path/to/mold` works too and, as in clang, takes
precedence over `-fuse-ld=`.
mold works on every Linux target; wild works on `x86_64`, `aarch64`,
`riscv64gc`, and `loongarch64`. Other targets link with `rust-lld` and print
a note. mold and wild cannot link LLVM bitcode, so cross-language LTO
(`-Clinker-plugin-lto`) needs `rust-lld`.

## Supported targets

| Targets | Notes |
| --- | --- |
| `{x86_64,aarch64,armv7,i686,powerpc64le,s390x}-unknown-linux-gnu[eabihf][.<glibc>]`, `armv5te-unknown-linux-gnueabi[.<glibc>]` | glibc 2.17 to 2.44 |
| `riscv64gc-unknown-linux-gnu[.<glibc>]`, `loongarch64-unknown-linux-gnu[.<glibc>]` | glibc 2.29 / 2.36 to 2.44 |
| `{x86_64,aarch64,i686,powerpc64le}-unknown-linux-musl`, `{arm,armv7}-unknown-linux-musleabihf` | Static linking via rustup's self-contained musl; shared libraries and `-crt-static` binaries link dynamically |
| `{x86_64,aarch64}-apple-darwin[.version]` | [macOS deployment target](#macos-deployment-target), `libSystem` and [common framework stubs](#macos-frameworks); set `SDKROOT` for a full SDK |
| `universal2-apple-darwin[.version]` | Builds both macOS targets and merges binaries, dylibs, and `.a` archives into `target/universal2-apple-darwin/` |
| `{x86_64,i686}-pc-windows-gnu`, `{x86_64,aarch64}-pc-windows-gnullvm` | Import libraries downloaded once from `static.rust-lang.org`; `windows-gnu` raw-dylib imports (`windows-sys` 0.60+) use a built-in `dlltool` |
| `{x86_64,aarch64,i686}-pc-windows-msvc` | Needs Microsoft's Visual C++ runtime and Windows SDK, which `cargo portable fetch-msvc-sdk` downloads from Microsoft (see [Windows MSVC](#windows-msvc)) |
| `{x86_64,aarch64,i686}-unknown-freebsd[.<release>]` | FreeBSD 14 (default) or later |
| `x86_64-unknown-netbsd[.<release>]` | NetBSD 10.1 (default) or later |
| `wasm32-wasip1`, `wasm32-wasip2`, `wasm32-wasip1-threads` | C and C++ (`-fno-exceptions`; single-threaded for `wasip1`/`wasip2`, threaded for `wasip1-threads`). Older Apple clang lacks the `wasm32` target (use Homebrew LLVM or zig on macOS) |

## Windows MSVC

`*-pc-windows-msvc` targets link Microsoft's Visual C++ runtime and Windows
SDK, even for pure Rust. Microsoft does not allow redistributing them, so
`cargo-portable` never ships them. Fetch them once from Microsoft's Visual
Studio servers, which asks you to accept the
[Visual Studio Build Tools license](https://go.microsoft.com/fwlink/?LinkId=2327714):

```sh
rustup target add x86_64-pc-windows-msvc
cargo portable fetch-msvc-sdk                      # x86_64; asks to accept the license
cargo portable fetch-msvc-sdk --accept-license --arch aarch64,i686
cargo portable fetch-msvc-sdk --list               # available versions
cargo portable build --release --target x86_64-pc-windows-msvc
```

Each architecture downloads about 200 MB and takes about 550 MB on disk.
Every download is checked against the SHA-256 in Microsoft's manifest.
`--crt-version` and `--sdk-version` pin the Visual C++ runtime and Windows
SDK; builds use the versions fetched last. To use an SDK you already have,
such as the output of `xwin splat` (or cargo-xwin's cache), set
`CARGO_PORTABLE_MSVC_SDK` to its directory.

For MSVC targets, cc-rs and CMake use a `clang-cl` wrapper that runs the
configured clang in CL mode against Microsoft's headers and C++ standard
library. Rust and CMake link with `rust-lld` as `lld-link`, so no Visual
Studio, `cl.exe`, or `link.exe` is involved. C++ needs a clang the runtime's
STL accepts. `fetch-msvc-sdk` defaults to Visual C++ 14.51, the newest
that works with clang 20; 14.52 and later need clang 22, so pass
`--crt-version 14.52` (or newer) only with clang 22. CMake
builds (cmake-rs) use Ninja and may need `llvm-mt` and `llvm-rc` to embed
manifests during compiler checks. Versioned names such as `llvm-mt-20` work.

Some things still need tools or settings from you:

- `.rc` resource files in CMake builds need `llvm-rc`, `llvm-rc-NN` or `rc`
  on `PATH`. Set `CMAKE_RC_COMPILER` or the `RC` environment variable to
  select a specific resource compiler.
- `.asm` files that cc-rs assembles need `CC_MASM_ASM_<target>` set to
  `llvm-ml` (for example `llvm-ml-20`), since there is no `ml64.exe`.
- Use `-C target-feature=+crt-static` for the static runtime.

## C and C++ dependencies

Crates that compile C or C++ through `cc-rs`, `cmake`, or autotools need a
`clang` binary. `cargo-portable` checks these sources in order:

1. `$CLANG` (a `clang` executable or a `zig` executable run as `zig clang`)
2. The newest `clang-NN` on `PATH`
3. `clang` on `PATH`
4. `zig` on `PATH`
5. The `ziglang` Python package (`pip install ziglang`)

Any stock clang works for C. For C++, `cargo-portable` automatically selects
libc++ 18 for clang 16–19 or Apple clang 15–16, and libc++ 22 for clang 20+
or Apple clang 17+. Zig uses its bundled clang version. If a dependency needs
newer library features such as `std::atomic_ref` or `std::flat_map`, set
`CLANG` to a newer compiler. [MSVC targets](#windows-msvc) use Microsoft's STL instead.

On the first C or C++ build for a target OS,
`cargo-portable` downloads that OS's header pack part once (about 2 MB for
Linux, 0.7 MB for macOS, 5.5 MB for Windows) and caches it. C++ builds
download only the selected libc++ sources (about 1 MB). `libc++` and
`libc++abi` are built once per target and compiler version and cached.

Build scripts and proc macros continue to build for the host with the host's
own toolchain, and your `RUSTFLAGS` and `.cargo/config.toml` rustflags apply
as usual. For cross targets and all glibc targets, `cargo-portable` keeps
the Rust `pkg-config` crate from searching the host's default directories
by setting a target-specific `PKG_CONFIG_LIBDIR` to an empty value unless
you set it yourself. `PKG_CONFIG_PATH` still adds directories to search.
Build scripts that invoke `pkg-config` directly must configure its search
paths themselves. Even when the Rust target matches the host, a glibc build
uses a pinned sysroot that may lack headers for the host's libraries. When
`pkg-config` then finds no library, its error ends with a note naming the
variables to set.

Note that zig's macOS C headers are a subset of Xcode's SDK, so C crates
that need extra macOS headers (such as `sys/syscall.h` for jemalloc) require
a real macOS SDK in `SDKROOT`.

### Use installed target libraries

If a dependency needs ICU or Fontconfig, install it and its dependencies
for the target architecture and libc under one prefix. For example, with
`/opt/deps/aarch64/include/fontconfig/fontconfig.h` and
`/opt/deps/aarch64/lib/libfontconfig.a`:

```sh
cargo portable build --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64

# Or use plain Cargo in a subshell:
(
  eval "$(cargo portable env --target aarch64-unknown-linux-gnu.2.17 --native-prefix /opt/deps/aarch64 --bindgen)"
  cargo build --target aarch64-unknown-linux-gnu
)
```

Use one prefix and one target per invocation. The prefix adds `include`,
`lib` and `lib64` to the target wrappers and CMake searches. It leaves the
generated sysroot, glibc version and host tools alone. The prefix enables
the CMake toolchain file automatically. Bindgen uses the same `include`
directory when enabled as described above.

The target's `pkg-config` searches `lib/pkgconfig`, `lib64/pkgconfig` and
`share/pkgconfig` instead of host defaults. Use `.pc` files installed with
the actual prefix or relative to `${pcfiledir}`: cargo-portable does not
prepend the generated sysroot to their paths. Explicit `PKG_CONFIG_PATH`
entries still take priority, and `PKG_CONFIG_LIBDIR` replaces this search.
Prefer target-specific overrides such as `PKG_CONFIG_PATH_aarch64_unknown_linux_gnu`
so host and target builds don't share paths. You must still ship any shared
libraries the target needs at runtime.

### Missing target libraries

- glibc targets link glibc dynamically: the generated sysroot has no static
  `libc.a`, so `-C target-feature=+crt-static` fails to link there. For a
  static binary, build for the matching `*-linux-musl` target, which links
  statically by default.
- If `openssl-sys` cannot find OpenSSL, provide a target build of OpenSSL or
  enable the project's vendored feature (for example, `--features vendor-openssl`
  for `typst-cli`). Installing the host's development package won't supply
  libraries for a different architecture.
- For PyO3, specify the target Python version with `PYO3_CROSS_PYTHON_VERSION`
  or enable a compatible stable ABI feature such as `abi3-py39`. For Linux
  extension modules, use the project's maturin configuration. Direct Cargo
  builds may need the same features (for example, `--features pyo3/extension-module`
  for `nh3`) to avoid linking `libpython`. Embedding Python still requires
  the target Python library.

## macOS deployment target

Append `.major.minor` or `.major.minor.patch` to set the oldest macOS
release your binary should run on. The suffix overrides
`MACOSX_DEPLOYMENT_TARGET` for rustc, native tools and the linker.
`cargo portable env` exports the same setting. Cargo and rustup still use
the plain Rust triple, including in output paths.

```sh
cargo portable build --target aarch64-apple-darwin.13.0
cargo portable build --release --target universal2-apple-darwin.12.0
cargo portable audit --target universal2-apple-darwin.12.0 target/universal2-apple-darwin/release/hello
```

Without a suffix, builds inherit `MACOSX_DEPLOYMENT_TARGET` or use the
architecture default (10.12 for x86_64, 11.0 for aarch64). Explicit pins
must meet those minimums. Use the same suffix for every Darwin target in
one invocation because Cargo shares the environment across targets.
`universal2` applies a pin to both slices, so it requires 11.0 or newer.

`audit` reads each Mach-O slice's architecture, minimum macOS version,
linked dylibs and rpaths without loading the file. A Darwin `--target`
requires the named architecture, or both architectures for `universal2`.
With a suffix, the check also fails if a requested slice has no recorded
macOS minimum or requires a newer version. This checks the deployment
version recorded by the linker, not the availability of every API at runtime.

`audit --json` reports `format: "macho"`, the requested `target` (or `null`),
and a `slices` array with `arch`, `min_macos`, `dylibs` and `rpaths` for each
architecture. `--deny-absolute-rpath` checks every slice's `LC_RPATH` entries.

## macOS frameworks

On Linux, Darwin builds provide a fallback for `xcrun libtool -static`
when a build script needs to combine static libraries. Install
`llvm-libtool-darwin` (or `llvm-libtool-darwin-NN`) on `PATH` to use it.
An existing `xcrun` takes precedence. The fallback supports no other commands.

Darwin targets use a generated SDK by default, even on macOS hosts. In
addition to `libSystem`, it includes link stubs for selected APIs in
AppKit, AudioToolbox, CoreAudio, CoreFoundation, CoreGraphics, CoreServices
(FSEvents), CoreText, Foundation, IOKit, OpenDirectory, Security,
SystemConfiguration, UniformTypeIdentifiers, `libobjc` and `libiconv`. This
lets crates such as `ctrlc`, `notify`, `rustls-native-certs`, `cpal`,
`font-kit` and `rfd` link without Xcode.
macOS provides the implementations at runtime.

For missing symbols, other frameworks such as Metal, or code that includes
framework headers (such as `Cocoa/Cocoa.h`), set `SDKROOT` to a full macOS
SDK. A link or compile that fails for want of one ends with a note saying so:

```sh
SDKROOT="$(xcrun --sdk macosx --show-sdk-path)" \
  cargo portable build --release --target x86_64-apple-darwin
```

On non-macOS hosts (or without Xcode installed), you can opt in to
downloading Apple's Command Line Tools macOS SDK from `swcdn.apple.com`
with `cargo portable fetch-macos-sdk`:

```sh
# List available SDK releases from Apple's public Software Update catalog
cargo portable fetch-macos-sdk --list

# Fetch the latest (or a pinned) SDK into the cache and print its path
SDKROOT="$(cargo portable fetch-macos-sdk)" \
  cargo portable build --release --target aarch64-apple-darwin

SDKROOT="$(cargo portable fetch-macos-sdk --version 15.2)" \
  cargo portable build --release --target aarch64-apple-darwin
```

## Environment variables

| Variable | Effect |
| --- | --- |
| `CLANG` | Path to a `clang` binary, or a `zig` binary to run as `zig clang` |
| `SDKROOT` | macOS SDK to use for Darwin targets instead of the generated SDK |
| `CARGO_PORTABLE_BINDGEN` | Override automatic header selection for bindgen in build commands: `1` always exports `BINDGEN_EXTRA_CLANG_ARGS_<target>` (host included), `0` never exports it |
| `CARGO_PORTABLE_CACHE_DIR` | Override the cache directory (defaults to the platform cache dir) |
| `CARGO_PORTABLE_DATA` | Directory holding header pack `.tar.xz` parts or unpacked parts, instead of downloading |
| `CARGO_PORTABLE_DATA_URL` | One or more comma-separated base URLs tried in order for downloading header pack parts. Pinned SHA-256 verification still applies, and a mismatch falls back to the next mirror |
| `CARGO_PORTABLE_DATA_UNVERIFIED` | Set to `1` to disable SHA-256 verification when hosting a custom header pack via `CARGO_PORTABLE_DATA_URL` |
| `CARGO_PORTABLE_MSVC_SDK` | A Visual C++ runtime and Windows SDK in `xwin splat`'s layout for `*-pc-windows-msvc`, instead of the one `fetch-msvc-sdk` fetched |
| `CARGO_PORTABLE_RUST_MINGW` | Local `rust-mingw-*.tar.xz` tarball instead of downloading |
| `CARGO_PORTABLE_VERBOSE` | Print every `rust-lld` command line to stderr |

## Compared with other tools

| | cargo-portable | [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) | [cargo-xwin](https://github.com/rust-cross/cargo-xwin) | [cross](https://github.com/cross-rs/cross) |
| --- | --- | --- | --- | --- |
| Needs | rustup; clang for C/C++ | zig | LLVM (`lld-link`, `clang-cl`) | Docker or Podman |
| Linker | `rust-lld` | zig's `lld` | `lld-link` | Each target's `gcc` |
| glibc version | Any from 2.17, per build | Any from 2.17, per build | — | The image's |
| C/C++ | `clang` + header pack; `libc++` (MSVC STL on msvc) | `zig cc`; `libc++` | `clang-cl` + MSVC SDK; MSVC STL | `gcc`; `libstdc++` |
| Targets | glibc, musl, macOS, windows-gnu/gnullvm/msvc, FreeBSD, NetBSD, WASI (C/C++) | glibc, musl, macOS, windows-gnu | windows-msvc | Most Rust targets, with `cross test` under qemu |

## How it works

`cargo-portable` uses `rustc` (`--emit=obj` with `global_asm!`) as the
cross-assembler and `rust-lld` as the sole linker, generating versioned
glibc/BSD stub libraries and minimal startup objects on demand and caching
them per target. See [ARCHITECTURE.md](ARCHITECTURE.md) for the full design,
platform details, header pack layout, and testing setup.

## Application compatibility

The [application workflow](.github/workflows/app-compatibility.yml) runs on
Mondays at 04:23 UTC and on manual dispatch, separately from PR CI. Its job
summary shows each build, target audit and smoke test. Download the
`app-compatibility` artifact for Markdown, JSON and individual command logs.

To reproduce on x86-64 Ubuntu 24.04 with stable Rust:

```sh
sudo apt-get install clang-20 qemu-user libc6-arm64-cross libgcc-s1-arm64-cross
rustup target add aarch64-unknown-linux-gnu x86_64-unknown-linux-musl aarch64-apple-darwin
cargo build --locked --release -p cargo-portable
CLANG=/usr/bin/clang-20 python3 scripts/check-apps.py
cat target/app-compatibility/report.md
```

The [case list](scripts/check-apps.py) pins crates.io versions and defines the
expected results. `cargo portable install --locked --debug` uses each published
lockfile and a fresh install root. Linux runs check a numbered ripgrep match,
a known BLAKE3 digest or a newly created SQLite database. The GNU audit checks
the 2.17 link baseline; QEMU uses the installed AArch64 glibc. The musl tests
run natively without a target audit. macOS gets a build and audit only.

Default SQLx needs target OpenSSL. Only its known missing-OpenSSL diagnostic
is expected; a successful default run counts as an improvement. The separate
SQLite-only build must pass and does not test TLS, MySQL or PostgreSQL.
Unexpected failures mark the affected rows as regressions and fail the job
after all cases finish. Check the logs for network or toolchain failures
before attributing a regression to cargo-portable. Review the pins, smoke
checks and expectations together when updating the case list.

## License

MIT. Vendored ABI data files keep their upstream licenses (see
[crates/cross-sysroot/data/LICENSES](crates/cross-sysroot/data/LICENSES)),
and the compiler-rt ports in `crates/cross-sysroot/src/rt` keep LLVM's
`Apache-2.0 WITH LLVM-exception` license.
