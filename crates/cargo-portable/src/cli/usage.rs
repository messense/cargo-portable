//! Usage text for `cargo portable` and its subcommands.

pub(crate) const USAGE: &str = "\
cargo-portable: cross-compile portable Rust binaries without Docker, gcc, or preinstalled cross-compiler sysroots

usage:
  cargo portable build --target <target> [--audit] [--sbom] [--isolated] [cargo args]
  cargo portable <build|check|clippy|test|run|rustc|doc|install> [--target <target> [--native-prefix <dir>]] [cargo args]
  cargo portable <other cargo subcommand> [subcommand words] [--target <target>] [args]
  cargo portable targets [--json]
  cargo portable doctor --target <target> [--json] [--project [--manifest-path <path>] [--native-prefix <dir>]]
  cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell | --json] [--cmake] [--meson] [--bindgen] [--manifest-path <path>] [--offline]
  cargo portable sysroot --target <target> [--offline]
  cargo portable prepare --target <spec> [--target <spec> ...] [--compiler-rt] [--cxx] [--offline]
  cargo portable sbom --runtime --target <spec> [--strict] [--offline]
  cargo portable sbom --artifact <file> [--strict] [--offline]
  cargo portable cache <dir|list|verify|prune|clean>
  cargo portable self update [--dry-run] [--version <version>] [--skip-attestation] [--offline]
  cargo portable fetch-macos-sdk [--version <ver>] [--catalog-url <url>] [--list] [--offline]
  cargo portable fetch-msvc-sdk [--accept-license] [--arch <arch>] [--crt-version <ver>] [--sdk-version <ver>] [--list] [--offline]
  cargo portable <cc|c++> [--target <target>] [--native-prefix <dir>] [clang/gcc args]
  cargo portable ld [-target <target> | --target <target>] [raw linker args]
  cargo portable clang [clang args] (with the embedded-clang feature)
  cargo portable ar [--format=<format>] <operation> <archive> [files...]
  cargo portable ranlib [--format=<format>] <archive>...
  cargo portable lib /out:<archive> <inputs>...
  cargo portable dlltool -m <machine> -d <file.def> -l <archive> [-D <dll>]
  cargo portable nm [options] <file>...
  cargo portable strip [llvm-strip options] <file>...
  cargo portable objcopy [llvm-objcopy options] <input> [output]
  cargo portable audit [--json] [--deny-absolute-rpath] [--recursive --sysroot <root>] [--target <target>] <file>...
  cargo portable audit [--json] --diff <previous-binary> <current-binary>
  cargo portable --licenses  Show bundled third-party notices

Without --target, Cargo subcommands run without cross-compilation setup.

run and test: [--runner qemu|wine|wasmtime] [--runtime <root>] [--pixi[=<env>]] [-- <args>...]
  --pixi installs a locked Linux glibc target environment instead of --native-prefix.
  QEMU uses --runtime, a matching --pixi sysroot, or a pinned glibc download, in that order.
  Existing Cargo runners take precedence.

Run `cargo portable targets` to list supported targets.
";

pub(crate) const ARCHIVE_USAGE: &str = "\
Build and inspect static and import libraries without a target sysroot

usage:
  cargo portable ar [--format=<format>] <operation> <archive> [files...]
  cargo portable ranlib [--format=<format>] <archive>...
  cargo portable lib /out:<archive> <inputs>...
  cargo portable dlltool -m <machine> -d <file.def> -l <archive> [-D <dll>]

ar: r replace, q append, d delete, t list, x extract, s index (e.g. rcs).
ranlib: rebuild each archive's symbol index.
Formats: gnu (ELF or MinGW), darwin (Mach-O), coff (MSVC).
COFF objects default to GNU indexes. Use --format=coff for MSVC.
Specify --format for new empty archives. Use llvm-ar for bitcode.
lib: combine COFF objects and libraries into an MSVC library.
dlltool machines: i386, i386:x86-64, arm, arm64, aarch64.
";

pub(crate) const SELF_UPDATE_USAGE: &str = "\
Update cargo-portable installed by the GitHub release shell or PowerShell installer
By default, installation verifies build attestations with an authenticated GitHub CLI (gh).

usage:
  cargo portable self update [--dry-run] [--version <version>] [--skip-attestation] [--offline]

  --offline            Block update checks and downloads, including dry runs
  --dry-run            Report the update without installing it
  --version <version>  Install a specific release, even an older one (default: latest stable)
  --skip-attestation   Skip GitHub build attestation verification for this update only.
                       SHA-256 and version checks still run but cannot prove who built the binary.
";

pub(crate) const ENV_USAGE: &str = "\
Print environment variables to cross compile with plain cargo

usage:
  cargo portable env --target <target> [--native-prefix <dir>] [--shell sh|fish|powershell | --json] [--cmake] [--meson] [--bindgen] [--manifest-path <path>] [--offline]

--offline uses local inputs and exports CARGO_NET_OFFLINE=true

--json prints an env object without PATH and two arrays of directories:
path_prepend goes before the caller's PATH and path_append goes after it

--native-prefix adds a dependency installation for one target, including
its headers, libraries and pkg-config files, without replacing the sysroot

--cmake also sets CMAKE_TOOLCHAIN_FILE_<target> to a CMake toolchain file
for the `cmake` crate, which stops CMake from finding the host's headers
and libraries

--meson also sets MESON_CROSS_FILE_<target> for meson setup --cross-file
on supported Linux, macOS and MinGW targets

--bindgen also sets BINDGEN_EXTRA_CLANG_ARGS_<target> with the target and
header pack flags for bindgen, plus LIBCLANG_PATH and CLANG_PATH for
bundled runtime loading unless already set
";

pub(crate) const PREPARE_USAGE: &str = "\
Warm sysroots and C headers, optionally building compiler builtins or the C++ runtime

usage:
  cargo portable prepare --target <spec> [--target <spec> ...] [--compiler-rt] [--cxx] [--offline]

Rust-only targets prepare just the Rust libraries; omit --compiler-rt and --cxx.
Online preparation also caches SBOM evidence for installed Linux musl targets
and Vega libunwind from Rust distribution archives and GitHub.
For MSVC, run fetch-msvc-sdk first or set CARGO_PORTABLE_ACCEPT_MSVC_LICENSE=true
to accept Microsoft's license and fetch missing SDKs during online preparation.
";

pub(crate) const SBOM_USAGE: &str = "\
Print a CycloneDX 1.6 JSON inventory of native runtime inputs

usage:
  cargo portable sbom --runtime --target <spec> [--strict] [--offline]
  cargo portable sbom --artifact <file> [--strict] [--offline]

--runtime lists pre-build candidates for one prepared target using the same
toolchain, cache and CLANG setting as prepare. --artifact verifies the adjacent
.cdx.json generated by build --sbom for Linux GNU or musl with rust-lld.
Always offline. Diagnostics go to stderr.
Online prepare caches Rust distribution provenance for installed musl targets
and Vega libunwind. Missing evidence appears as inventory gaps.
With --strict, any gap fails export without JSON. Prepare with --compiler-rt
to include optional builtins on targets that use them.
";

pub(crate) const CACHE_USAGE: &str = "\
Manage cargo-portable's cache, independently of Cargo and rustup

usage:
  cargo portable cache dir      Print the cache directory
  cargo portable cache list     List managed entries
  cargo portable cache verify   Check cached contents without downloading
  cargo portable cache prune    Remove obsolete generator and header pack entries
                                Add --dry-run to preview keys and file sizes
  cargo portable cache clean    Remove managed entries, including cached SDKs

Run prune and clean between builds. Prune skips locked entries, but readers
do not hold locks. Other cargo-portable versions may need to rebuild or download.
";

pub(crate) const TARGETS_USAGE: &str =
    "List supported mappings and Rust standard library installation status

usage:
  cargo portable targets [--json]
";

pub(crate) const DOCTOR_USAGE: &str =
    "Check build prerequisites without preparing a sysroot or downloading assets

usage:
  cargo portable doctor --target <target> [--json] [--project [--manifest-path <path>] [--native-prefix <dir>]]

--project checks Cargo metadata and native dependencies without running build scripts.
Blockers return a nonzero exit status. Optional tools and project findings do not.
";

pub(crate) const SYSROOT_USAGE: &str = "\
Prepare and print the sysroot path for each target

usage:
  cargo portable sysroot --target <target> [--offline]

--offline requires all inputs to be available locally
";

pub(crate) const FETCH_MACOS_SDK_USAGE: &str = "\
Fetch and cache an official macOS SDK from Apple's Software Update catalog

usage:
  cargo portable fetch-macos-sdk [--version <ver>] [--catalog-url <url>] [--list] [--offline]

Prints the cached SDK path to stdout, suitable for:
  export SDKROOT=\"$(cargo portable fetch-macos-sdk)\"

options:
  --version <ver>      Select a specific SDK version (e.g. 15.4, 15, or MacOSX15.4.sdk)
  --catalog-url <url>  Override Apple's Software Update catalog URL
  --list               Read the catalog without downloading SDK packages
  --offline            Block network access, including catalog requests
";

pub(crate) const FETCH_MSVC_SDK_USAGE: &str = "\
Fetch Microsoft's Visual C++ runtime and Windows SDK, which
*-pc-windows-msvc targets build with, from Microsoft's Visual Studio servers

usage:
  cargo portable fetch-msvc-sdk [--accept-license] [--arch <arch>] [--crt-version <ver>] [--sdk-version <ver>] [--list] [--offline]

The files come under the Visual Studio Build Tools license, which asks to be
accepted first. Builds then use the SDK this fetched last for their
architecture; set CARGO_PORTABLE_MSVC_SDK to use another one, such as an
`xwin splat` output. Prints each fetched SDK's path to stdout.

options:
  --accept-license     Accept Microsoft's license without asking
  --arch <arch>        x86_64 (default), aarch64, arm64ec, or i686; repeat or separate with commas
  --crt-version <ver>  Pin the Visual C++ runtime (e.g. 14.44); default: 14.51, the newest clang 20 can use
  --sdk-version <ver>  Pin the Windows SDK (e.g. 10.0.26100); default: the newest
  --list               List the available versions without downloading them
  --offline            Block network access, including catalog requests
";

pub(crate) const CC_USAGE: &str = "\
Compile and link C or C++ for a target, as Cargo builds do

usage:
  cargo portable cc [--target <target>] [--native-prefix <dir>] [clang/gcc args]
  cargo portable c++ [--target <target>] [--native-prefix <dir>] [clang/gcc args]

Runs the same driver as the `cc` and `c++` wrappers that `cargo portable`
gives Cargo, with the same sysroot, headers, and rust-lld link, for example:
  cargo portable cc --target aarch64-unknown-linux-gnu.2.17 hello.c -o hello
  cargo portable c++ --target x86_64-pc-windows-gnullvm hello.cpp -o hello.exe

For GNU/Linux, use -stdlib=libstdc++ to select g++'s headers and static
runtime, or set CARGO_PORTABLE_GXX to the target's g++ executable.

For standalone iOS cc, -c, -S and -E work without an SDK. For c++, Apple
headers or links, pass -isysroot or set SDKROOT to the matching iOS SDK.

For freestanding C without libc, use wasm32-freestanding or wasm32-unknown-unknown:
  cargo portable cc --target wasm32-freestanding diff.c -Wl,--export=difference -o diff.wasm

Omit the target or use -target native for the cargo-portable binary's ABI,
except that static Linux musl builds prefer glibc on detected glibc hosts.
Accepts -target, --target and --target=, including short names such as
aarch64-linux-gnu.2.17. Use one target per invocation, not universal2.
Put options before -- and literal input paths after it.
";

pub(crate) const AUDIT_USAGE: &str = "\
Report ELF architecture, interpreter, dependencies, RPATH/RUNPATH, minimum
glibc and GLIBCXX, CXXABI, GCC and FBSD version requirements; Mach-O architecture,
minimum macOS, dylibs and rpaths per slice; or PE architecture, subsystem,
declared subsystem version, DLL imports and runtime libraries. For Apple static
archives, report the target triple and highest deployment minimum.

usage:
  cargo portable audit [--json] [--deny-absolute-rpath] [--recursive --sysroot <root>] [--target <target>] <file>...
  cargo portable audit [--json] --diff <previous-binary> <current-binary>

--diff compares two ELF, Mach-O or PE files of the same format. It reports
regressions without failing. With --json it writes one comparison object.
--recursive checks PT_INTERP and follows DT_NEEDED inside --sysroot only.
It checks required versions against each versioned library it resolves.
Requires a Linux GNU --target.
Stage the input under that root to use its $ORIGIN search paths.
Without --diff, --json writes an array of per-file reports even on check failures.
--deny-absolute-rpath fails on any RPATH or RUNPATH entry starting with /.
For *-apple-darwin[.<version>], require the requested slice (both for
universal2) and check its deployment minimum against any explicit version.
For iOS, Mac Catalyst, tvOS, watchOS and visionOS static libraries, check
each member's architecture, platform and deployment minimum (.<version>).
For Linux GNU, check architecture and the target's standard interpreter path,
and list symbols requiring newer glibc than the target's version (2.17 on
most targets without a suffix). For musl, Android and the BSDs, check architecture and
the standard interpreter path; for FreeBSD, warn about symbol versions newer
than the target's release, which may be backported. Android requires a minSdk
suffix (e.g. aarch64-linux-android.24). Check known strong Android imports
against minSdk; warn about weak imports and newer declared API levels.
For Windows, check format, architecture and unambiguous MinGW CRT mismatches.
PE imports do not establish a compiler or minimum Windows version.
Files are only read, never executed.
";
