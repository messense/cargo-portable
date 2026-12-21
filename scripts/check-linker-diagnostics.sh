#!/usr/bin/env bash
# Run with the Linux cross-build job's targets and Clang.
set -euo pipefail
bin=${CARGO_PORTABLE_BIN:-target/release/cargo-portable}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_TERM_COLOR=never
unset SDKROOT MACOSX_DEPLOYMENT_TARGET CARGO_ENCODED_RUSTFLAGS

expect_failure() {
    local message=$1
    shift
    if "$@" >"$work/log" 2>&1; then
        echo "expected failure: $message" >&2
        exit 1
    fi
    grep -F "$message" "$work/log" || { cat "$work/log" >&2; exit 1; }
}

# Link against Apple's SQLite instead of the fixture's bundled copy. The same
# dependency graph must work at the floor suggested by the failed link.
sqlite() {
    "$bin" build --locked --manifest-path tests/fixtures/ctest/Cargo.toml \
        --target-dir "$work/sqlite" --no-default-features --target "universal2-apple-darwin.$1"
}
expect_failure 'strong import _sqlite3_error_offset' sqlite 12.0
grep -F 'universal2-apple-darwin.13.0' "$work/log"
sqlite 13.0

hello() {
    RUSTFLAGS="$lint $2" "$bin" build --locked --manifest-path tests/fixtures/hello/Cargo.toml \
        --target-dir "$work/$mode" --target "$1"
}

# Force a second link with a warm runtime cache. Cargo and rustc enforce
# warnings independently, so don't let one mask a failure of the other.
export CARGO_PORTABLE_CACHE_DIR="$work/cache"
for mode in rustc cargo; do
    if [[ $mode == rustc ]]; then
        lint=-Dlinker-messages
        export CARGO_BUILD_WARNINGS=warn
    else
        lint=''
        export CARGO_BUILD_WARNINGS=deny
    fi
    hello powerpc-unknown-linux-gnu.2.17 -Cinstrument-coverage
    arm=armv7-unknown-linux-gnueabihf
    expect_failure 'overriding `-z now`' hello "$arm.2.22" -Crelro-level=full
    hello "$arm.2.22" -Crelro-level=partial
    hello "$arm.2.23" -Crelro-level=full
    expect_failure 'ignoring ELF-only `-z now`' hello x86_64-pc-windows-gnu -Clink-arg=-Wl,-z,now
    hello x86_64-pc-windows-gnu ''
    expect_failure 'linking with rust-lld' hello x86_64-unknown-linux-gnu -Clink-arg=-fuse-ld=bfd
    hello x86_64-unknown-linux-gnu -Clink-arg=-fuse-ld=lld
done
