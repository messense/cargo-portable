#!/usr/bin/env bash
# Exercise the shipped wrapper and compiler, not the bootstrap build or doctor.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xf "$1" -C "$work" --strip-components=1
bin=$work/cargo-portable
python3 -I scripts/ci/check-release-licenses.py "$bin" "$CARGO_PORTABLE_RUST_NOTICES"
unset CLANG RUSTC CARGO_PORTABLE_CLANG_ARCHIVE
export CARGO_PORTABLE_CACHE_DIR="$work/cache"
triple=x86_64-unknown-linux-gnu
target=$triple.2.17

export RUSTUP_TOOLCHAIN=stable
rustc -vV
# Exercise the packaged lock writer without fetching live channel metadata.
fixture=tests/fixtures/native-lock
mkdir "$work/native-lock"
cp -R "$fixture"/{Cargo.toml,Cargo.lock,src} "$work/native-lock/"
jq -c . "$fixture/Portable.lock" > "$work/native-lock/Portable.lock"
"$bin" native lock --manifest-path "$work/native-lock/Cargo.toml"
cmp "$fixture/Portable.lock" "$work/native-lock/Portable.lock"

for pass in cold offline; do
    export CARGO_TARGET_DIR="$work/$pass"
    args=()
    if [[ $pass == offline ]]; then
        # PRs supply the unpublished libc++ sources only for the cold build.
        unset CARGO_PORTABLE_DATA
        args+=(--offline)
    fi
    "$bin" build --locked --audit --target "$target" "${args[@]}" \
        --manifest-path tests/fixtures/cpptest/Cargo.toml
    compiler=$(sed -n 's/^clang=//p' "$CARGO_TARGET_DIR"/cargo-portable/"$target"/*/config)
    echo "$pass compiler: $compiler"
    [[ -x $compiler && $compiler == "$CARGO_PORTABLE_CACHE_DIR"/clang/*/bin/clang ]]
    exe=$CARGO_TARGET_DIR/$triple/debug/cpptest
    if [[ $pass == cold ]]; then
        "$exe"
    else
        bash scripts/ci/test-glibc-2.17.sh "$exe"
    fi | grep -Fx 'from C++: map=2 caught=1 thread_tls=3 rt=1'
done

# Rust 1.96 ships LLVM 22. A successful build must explain the fallback and
# use that same system compiler in the generated wrapper.
export RUSTUP_TOOLCHAIN=1.96.0 CARGO_TARGET_DIR="$work/fallback"
"$bin" build --locked --audit --target "$target" --manifest-path tests/fixtures/ctest/Cargo.toml \
    2>&1 | tee "$work/log"
compiler=$(sed -n 's/^clang=//p' "$work"/fallback/cargo-portable/"$target"/*/config)
[[ -x $compiler && $compiler != "$work"/* && ${compiler##*/} == clang* ]]
grep -F 'embedded clang unavailable: selected rustc uses LLVM 22.' "$work/log" | grep -F "falling back to $compiler"
"$work/fallback/$triple/debug/ctest" | grep -E '^sha256\(abc\)=\[ba, 78, 16, bf\] sqlite=3\.[0-9.]+ 3$'
