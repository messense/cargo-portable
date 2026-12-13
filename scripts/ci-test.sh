#!/usr/bin/env bash
# Build the test fixtures with cargo-portable and run every binary.
#
# usage: scripts/ci-test.sh linux   # glibc/musl under qemu, windows-gnu under wine,
#                                   # x86_64 glibc 2.17 under CentOS 7's ld-2.17.so;
#                                   # Darwin binaries are built and copied to $DARWIN_OUT
#        scripts/ci-test.sh macos   # runs $DARWIN_IN (built on Linux) and native builds
#
# env: CARGO_PORTABLE_BIN  the cargo-portable executable (default target/release/cargo-portable)
#      GLIBC217_ROOT       CentOS 7 glibc + libgcc extracted root, with lib64/ld-2.17.so (linux)
#      CARGO_PORTABLE_DATA the header pack, for the C/C++ fixtures (linux)
#      DARWIN_OUT/DARWIN_IN directory for the Darwin binaries
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
fixtures=$root/tests/fixtures
bin=$(cd "$root" && realpath "${CARGO_PORTABLE_BIN:-target/release/cargo-portable}")
failures=0

HELLO="hello args=1 map=3 unwind_ok=true t=true"
CTEST="sha256(abc)=[ba, 78, 16, bf] sqlite=3"
CPPTEST="from C++: map=2 caught=1 thread_tls=3"

# A PATH with cargo, rustc and cargo-portable, plus whatever tools are named.
# Pure-Rust builds get no cc at all; C builds get clang as both clang and cc.
make_path() {
    local dir
    dir=$(mktemp -d)
    ln -s "$(command -v cargo)" "$(command -v rustc)" "$dir/"
    ln -s "$bin" "$dir/cargo-portable"
    for tool in "$@"; do
        ln -s "$(command -v clang)" "$dir/$tool"
    done
    echo "$dir"
}
NOCC_PATH=$(make_path)
CLANG_PATH=$(make_path clang cc)

pass() { echo "ok   $1"; }
fail() {
    echo "FAIL $1: $2"
    failures=$((failures + 1))
}

# build <fixture> <target> <PATH>
build() {
    (cd "$fixtures/$1" && PATH=$3 cargo portable build -q --release --target "$2")
}

exe() {
    local triple=${2%%.2.*}
    local path=$fixtures/$1/target/$triple/release/$1
    [[ $triple == *windows* ]] && path=$path.exe
    echo "$path"
}

# run <target> <binary>
run() {
    case $1 in
    x86_64-unknown-linux-gnu.2.17)
        "$GLIBC217_ROOT/lib64/ld-2.17.so" --library-path "$GLIBC217_ROOT/lib64" "$2" ;;
    x86_64-unknown-linux-*) "$2" ;;
    aarch64-unknown-linux-gnu*) qemu-aarch64 -L /usr/aarch64-linux-gnu "$2" ;;
    aarch64-unknown-linux-musl) qemu-aarch64 "$2" ;;
    armv7-unknown-linux-gnueabihf*) qemu-arm -L /usr/arm-linux-gnueabihf "$2" ;;
    *windows*) WINEDEBUG=-all timeout 300 wine "$2" ;;
    *) echo "don't know how to run $1" >&2; return 1 ;;
    esac
}

# The binary must not need a glibc version newer than the target's.
check_glibc() {
    local want=${2#*-linux-gnu*.} max
    [[ $2 == *-linux-gnu*.* ]] || return 0
    max=$(readelf -V "$1" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -n 1)
    if [[ $(printf '%s\n%s\n' "$max" "$want" | sort -V | tail -n 1) != "$want" ]]; then
        fail "$3" "needs GLIBC_$max, newer than $want"
        return 1
    fi
}

# test_fixture <fixture> <target> <PATH> <expected output>
test_fixture() {
    local name="$1 $2" out path
    if ! build "$1" "$2" "$3"; then
        fail "$name" "build failed"
        return
    fi
    path=$(exe "$1" "$2")
    check_glibc "$path" "$2" "$name" || return
    out=$(run "$2" "$path" 2>/dev/null) || true
    if [[ $out == *"$4"* ]]; then
        pass "$name"
    else
        fail "$name" "unexpected output: $out"
    fi
}

linux() {
    : "${GLIBC217_ROOT:?set GLIBC217_ROOT to the extracted CentOS 7 glibc}"
    for t in x86_64-unknown-linux-gnu.2.17 aarch64-unknown-linux-gnu.2.17 armv7-unknown-linux-gnueabihf.2.17 \
        x86_64-unknown-linux-gnu.2.34 aarch64-unknown-linux-gnu.2.34 armv7-unknown-linux-gnueabihf.2.34 \
        x86_64-unknown-linux-musl aarch64-unknown-linux-musl x86_64-pc-windows-gnu; do
        test_fixture hello "$t" "$NOCC_PATH" "$HELLO"
    done

    mkdir -p "${DARWIN_OUT:?set DARWIN_OUT}"
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
        if build hello "$t" "$NOCC_PATH"; then
            cp "$(exe hello "$t")" "$DARWIN_OUT/hello-$t"
            pass "hello $t (built; runs in the macOS job)"
        else
            fail "hello $t" "build failed"
        fi
    done

    for t in aarch64-unknown-linux-gnu.2.17 x86_64-unknown-linux-gnu.2.17 aarch64-unknown-linux-musl x86_64-pc-windows-gnu; do
        test_fixture ctest "$t" "$CLANG_PATH" "$CTEST"
        test_fixture cpptest "$t" "$CLANG_PATH" "$CPPTEST"
    done
}

# run_mac <name> <binary> [arch prefix...]
run_mac() {
    local name=$1 path=$2 out
    shift 2
    chmod +x "$path"
    out=$("$@" "$path" 2>/dev/null) || true
    if [[ $out == *"$HELLO"* ]]; then pass "$name"; else fail "$name" "unexpected output: $out"; fi
}

macos() {
    # Cross-built on Linux.
    run_mac "hello aarch64-apple-darwin (from Linux)" "${DARWIN_IN:?set DARWIN_IN}/hello-aarch64-apple-darwin"
    run_mac "hello x86_64-apple-darwin (from Linux, Rosetta)" "$DARWIN_IN/hello-x86_64-apple-darwin" arch -x86_64
    # Built on this Mac.
    for t in aarch64-apple-darwin x86_64-apple-darwin; do
        if build hello "$t" "$NOCC_PATH"; then
            if [[ $t == x86_64* ]]; then
                run_mac "hello $t (native)" "$(exe hello "$t")" arch -x86_64
            else
                run_mac "hello $t (native)" "$(exe hello "$t")"
            fi
        else
            fail "hello $t (native)" "build failed"
        fi
    done
    # A macOS host can build for Linux too; the result runs in the Linux job's setup only.
    if build hello aarch64-unknown-linux-gnu.2.17 "$NOCC_PATH" &&
        file "$(exe hello aarch64-unknown-linux-gnu)" | grep -q "ELF 64-bit LSB pie executable, ARM aarch64"; then
        pass "hello aarch64-unknown-linux-gnu.2.17 (built on macOS)"
    else
        fail "hello aarch64-unknown-linux-gnu.2.17 (built on macOS)" "build failed"
    fi
}

case ${1:-} in
linux) linux ;;
macos) macos ;;
*) echo "usage: $0 linux|macos" >&2; exit 2 ;;
esac

if ((failures > 0)); then
    echo "$failures failed"
    exit 1
fi
echo "all passed"
