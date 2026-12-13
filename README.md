# cargo-portable

Cross compile Rust projects to other targets and older glibc versions using
only the rustup toolchain: `rustc` is the assembler and `rust-lld` the
linker. Crates that build C or C++ also need a stock `clang`. No zig, Docker,
gcc or cross toolchain is involved.

```sh
rustup target add aarch64-unknown-linux-gnu
cargo portable build --release --target aarch64-unknown-linux-gnu.2.17
```

The `.2.17` suffix pins the glibc version the binary needs; without it,
glibc targets default to 2.17, the oldest version Rust supports.

| Targets | Status |
| --- | --- |
| `{x86_64,aarch64,armv7}-unknown-linux-gnu[eabihf][.<glibc>]` | glibc 2.17 to 2.44 |
| `{x86_64,aarch64}-unknown-linux-musl` | static, via rustup's self-contained musl |
| `{x86_64,aarch64}-apple-darwin` | `libSystem` only; frameworks need a real SDK in `SDKROOT` |
| `x86_64-pc-windows-gnu` | import libraries downloaded once from `static.rust-lang.org` |

## Commands

```text
cargo portable build|check|clippy|test|run|rustc|doc|install --target <target> [cargo args]
cargo portable env --target <target> [--shell sh|fish|powershell]   # env vars for plain cargo, CI or maturin
cargo portable sysroot --target <target>                             # prepare and print the sysroot path
```

For each target, cargo-portable sets `CARGO_TARGET_<T>_LINKER`, `CC_<t>`,
`CXX_<t>`, `AR_<t>` and `RANLIB_<t>` to links to itself under
`target/cargo-portable/<target>/`. Invoked as `cc`, the executable turns
rustc's gcc-style link line into a `rust-lld` command; as `ar` and `ranlib`
it writes archives itself. Build scripts and proc macros still build for the
host with the host's own toolchain.

## How glibc pinning works

The `cross-sysroot` crate generates, per target and glibc version, stub
`libc.so.6`, `libm.so.6` and the other glibc libraries from zig's `abilists`
file (vendored in `crates/cross-sysroot/data`), exporting each symbol only at
the versions that existed in that glibc release. It also writes `Scrt1.o`,
`libc_nonshared.a` and a `libgcc_s.so.1` stub. Everything is assembled with
`rustc --emit=obj` and `global_asm!` and linked with `rust-lld`, and cached in
`$CARGO_PORTABLE_CACHE_DIR` (default: the platform cache directory).

## License

MIT. The vendored data files keep their own licenses; see `crates/cross-sysroot/data/LICENSES`.
