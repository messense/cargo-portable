#!/usr/bin/env bash
# Build JNI shared libraries with the selected backend and inspect them on Linux.
set -euo pipefail
portable=${CARGO_PORTABLE_BIN:-target/debug/cargo-portable}
fixture=tests/fixtures/android
export CARGO_TARGET_DIR="$PWD/$fixture/target"
build() {
    "$portable" portable build --locked --manifest-path "$fixture/Cargo.toml" "$@"
}

check() {
    local so="$CARGO_TARGET_DIR/$1/debug/libandroid_jni.so"
    readelf -h "$so" | grep -F "$2"
    nm -D --defined-only "$so" | grep ' T Java_org_example_Probe_length$'
    readelf -d "$so" | grep -F 'Shared library: [liblog.so]'
    if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
        readelf -x .note.android.ident "$so" | grep -F "$(printf '%02x000000' "$api")"
    fi
    if [[ $1 == aarch64-* || $1 == x86_64-* ]]; then
        readelf -Wl "$so" | awk '$1 == "LOAD" {print $NF}' | (
            count=0
            while read -r alignment; do
                echo "$1 LOAD alignment: $alignment"
                (( alignment >= 16384 )) || exit 1
                (( ++count ))
            done
            (( count > 0 ))
        )
    fi
}
apis=(24)
if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
    apis=({21..37})
    unset ANDROID_NDK_HOME
fi
for api in "${apis[@]}"; do
    TARGET_CFLAGS=-DEXPECTED_API=$api build --target aarch64-linux-android.$api --target armv7-linux-androideabi.$api \
        --target x86_64-linux-android.$api --target i686-linux-android.$api
    check aarch64-linux-android AArch64
    check armv7-linux-androideabi ARM
    check x86_64-linux-android 'Advanced Micro Devices X86-64'
    check i686-linux-android 'Intel 80386'
done

build --target aarch64-linux-android.30 --features memfd
nm -D "$CARGO_TARGET_DIR/aarch64-linux-android/debug/libandroid_jni.so" | grep ' U memfd_create@LIBC_R'
# Reuse the same Cargo output directory to catch stale API-specific links.
if build --target aarch64-linux-android.29 --features memfd >"$CARGO_TARGET_DIR/link.log" 2>&1; then
    echo 'API 29 unexpectedly linked memfd_create' >&2
    exit 1
fi
grep 'undefined symbol: memfd_create' "$CARGO_TARGET_DIR/link.log" || { cat "$CARGO_TARGET_DIR/link.log"; exit 1; }

if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
    hint='cargo-portable: note: portable Android only links shared libraries'
    if grep -F "$hint" "$CARGO_TARGET_DIR/link.log"; then
        echo 'unexpected executable hint for a failed shared link' >&2
        exit 1
    fi
    if build --target aarch64-linux-android.24 --features configure-probe >"$CARGO_TARGET_DIR/probe.log" 2>&1; then
        echo 'portable Android unexpectedly linked an executable' >&2
        exit 1
    fi
    grep -F "$hint" "$CARGO_TARGET_DIR/probe.log" || { cat "$CARGO_TARGET_DIR/probe.log"; exit 1; }
fi
