#!/usr/bin/env bash
# Run on Linux after fetching cpptest dependencies, with the pinned local pack.
set -euo pipefail
bin=${CARGO_PORTABLE_BIN:-target/release/cargo-portable}
pack=${CARGO_PORTABLE_DATA:?set CARGO_PORTABLE_DATA to the pinned tarball directory}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export CARGO_PORTABLE_CACHE_DIR="$work/cache"
export CARGO_PORTABLE_DATA_URL=http://127.0.0.1:1
unset CARGO_PORTABLE_DATA CARGO_PORTABLE_DATA_UNVERIFIED CARGO_NET_OFFLINE
# Force the first header request to come from a build script's compiler wrapper.
export CARGO_PORTABLE_BINDGEN=0
target=x86_64-unknown-linux-gnu.2.17
build() {
    "$bin" portable build --offline --locked --target "$target" \
        --manifest-path tests/fixtures/cpptest/Cargo.toml --target-dir "$work/$1"
}

if build cold >"$work/log" 2>&1; then
    echo 'unexpected cold build success' >&2
    exit 1
fi
grep -F 'offline' "$work/log" | grep -F 'cargo portable prepare' || { cat "$work/log"; exit 1; }
if grep -F 'cargo-portable: downloading' "$work/log"; then exit 1; fi

CARGO_PORTABLE_DATA="$pack" "$bin" portable prepare --target "$target" --target=x86_64-unknown-linux-gnu.2.28 --offline
"$bin" cache list >"$work/c-only"
grep '^glibc/x86_64-unknown-linux-gnu-2.28-' "$work/c-only"
if grep 'libcxx' "$work/c-only"; then exit 1; fi
if build no-cxx >"$work/log" 2>&1; then exit 1; fi
grep -F "cargo portable prepare --target $target --cxx" "$work/log" || { cat "$work/log"; exit 1; }

CARGO_PORTABLE_DATA="$pack" "$bin" portable prepare --target "$target" --cxx --offline
"$bin" cache verify
"$bin" cache list >"$work/before"
grep '^libcxx' "$work/before"
build warm
"$work/warm/x86_64-unknown-linux-gnu/debug/cpptest" | grep -Fx 'from C++: map=2 caught=1 thread_tls=3 rt=1'
"$bin" cache list | diff -u "$work/before" -

# A replaced local tarball must not silently reuse its old extraction.
mkdir "$work/local"
version=$(sed -n 's/^pub const PACK_VERSION: &str = "\([^"]*\)";$/\1/p' crates/cross-sysroot/src/data.rs)
asset="cross-sysroot-data-$version-linux.tar.xz"
archive="$work/local/$asset"
cp -p "$pack/$asset" "$archive"
chmod u+w "$archive"
# Reuse the warmed extraction even if the new digest hint cannot be written.
chmod a-w "$work/cache/data"
CARGO_PORTABLE_DATA="$work/local" "$bin" portable prepare --target "$target" --offline
chmod u+w "$work/cache/data"
CARGO_PORTABLE_DATA="$work/local" "$bin" portable prepare --target "$target" --offline
# Corrupt the hints and verify a fresh lookup repairs their receipts.
for hint in "$work/cache/data"/local-*/metadata.json; do
    printf broken >"$hint"
done
CARGO_PORTABLE_DATA="$work/local" "$bin" portable prepare --target "$target" --offline
CARGO_PORTABLE_DATA="$pack" "$bin" portable prepare --target "$target" --cxx --offline
"$bin" cache verify
printf broken | dd of="$archive" conv=notrunc status=none
touch -r "$pack/$asset" "$archive"
if CARGO_PORTABLE_DATA="$work/local" "$bin" portable prepare --target "$target" --offline >"$work/log" 2>&1; then
    echo 'unexpected cache hit for replaced Linux headers' >&2
    exit 1
fi

# A shared cache root can contain unrelated files and links to other caches.
cache=$("$bin" cache dir)
[[ $cache == "$work/cache" ]]
mkdir "$cache/data/unrelated"
touch "$cache/data/unrelated/keep" "$cache/keep"
mv "$cache/glibc" "$work/glibc"
ln -s "$work/glibc" "$cache/glibc"
printf broken >"$cache"/data/*-linux-*/parts/linux
if "$bin" cache verify >"$work/log" 2>&1; then exit 1; fi
grep -F 'invalid data/' "$work/log"
"$bin" cache clean
[[ -f $cache/keep && -f $cache/data/unrelated/keep && -L $cache/glibc ]]
ls "$work/glibc"/*/libc.so
"$bin" cache list | grep -Fx 'no managed cache entries'
