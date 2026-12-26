#!/usr/bin/env bash
# Build JNI shared libraries and executables with the selected backend and inspect them on Linux.
# Run `RUSTUP_TOOLCHAIN=nightly bash scripts/ci-android.sh riscv64` with rust-src.
set -euo pipefail
shopt -s globstar
portable=${CARGO_PORTABLE_BIN:-target/debug/cargo-portable}
fixture=tests/fixtures/android
export CARGO_TARGET_DIR="$PWD/$fixture/target"
build() {
    "$portable" portable build --audit --locked --manifest-path "$fixture/Cargo.toml" "$@"
}

check() {
    local so="$CARGO_TARGET_DIR/$1/debug/libandroid_jni.so" exe="$CARGO_TARGET_DIR/$1/debug/android-jni"
    local linker=/system/bin/linker elf
    "$portable" portable audit --target "$1.$api" "$so" "$exe"
    nm -D --defined-only "$so" | grep ' T Java_org_example_Probe_length$'
    readelf -d "$so" | grep -F 'Shared library: [liblog.so]'
    if [[ $1 == aarch64-* || $1 == x86_64-* || $1 == riscv64-* ]]; then
        linker+=64
    fi
    readelf -l "$exe" | grep -F "[Requesting program interpreter: $linker]"
    readelf -d "$exe" | grep -E 'FLAGS_1.* PIE'
    readelf -d "$exe" | grep -F 'Shared library: [libc.so]'
    for elf in "$so" "$exe"; do
        readelf -h "$elf" | grep -F "$2"
        if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable || $1 == riscv64-* ]]; then
            readelf -x .note.android.ident "$elf" | grep -F "$(printf '%02x000000' "$api")"
        fi
        if [[ $1 == riscv64-* ]]; then
            readelf -h "$elf" | grep -F 'double-float ABI'
            readelf -Wl "$elf" | grep -F GNU_EH_FRAME
        elif [[ $1 == aarch64-* || $1 == x86_64-* ]]; then
            readelf -Wl "$elf" | awk '$1 == "LOAD" {print $NF}' | (
                count=0
                while read -r alignment; do
                    echo "$1 LOAD alignment: $alignment"
                    (( alignment >= 16384 )) || exit 1
                    (( ++count ))
                done
                (( count > 0 ))
            )
        fi
    done
}
if [[ ${1:-} == riscv64 ]]; then
    unset ANDROID_NDK_HOME CARGO_PORTABLE_ANDROID_BACKEND
    triple=riscv64-linux-android
    for api in 35 36 37; do
        TARGET_CFLAGS=-DEXPECTED_API=$api build --features configure-probe --target "$triple.$api"
        check "$triple" RISC-V
    done
    # Partial links must leave __divti3 for the final C link, where Rust's
    # compiler_builtins may also need a fallback unwind personality.
    app=$CARGO_TARGET_DIR/$triple/div
    echo 'volatile __int128 a = 33, b = 3; int main(void) { return a / b != 11; }' > "$app.c"
    "$portable" portable cc --target "$triple.35" -r "$app.c" -o "$app.o"
    nm -u "$app.o" | grep ' U __divti3$'
    "$portable" portable cc --target "$triple.35" "$app.o" -o "$app"
    "$portable" portable audit --target "$triple.35" "$app"
    # Exercise both the Rust personality and a supplemental compiler-rt helper.
    cc=$("$portable" portable env --target "$triple.35" --json | python3 -c 'import json,sys; print(json.load(sys.stdin)["env"]["CC_riscv64_linux_android"])')
    echo 'extern _Complex long double __multc3(long double, long double, long double, long double);
          long double quad(void) { return __real__ __multc3(1, 2, 3, 4); }' > "$app.quad.c"
    "$cc" -c "$app.quad.c" -o "$app.quad.o"
    nm -u "$app.quad.o" | grep ' U __multc3$'
    # A regular file makes accidental writes to the caller's cache fail even as root.
    CARGO_PORTABLE_CACHE_DIR="$app.o" "$cc" "$app.o" "$app.quad.o" -Wl,-u,quad -o "$app.wrapper"
    "$portable" portable audit --target "$triple.35" "$app.wrapper"
    # Exported wrappers from before runtime_root have no personality archive.
    mkdir -p "$app.legacy"
    cp -L "$cc" "$app.legacy/cc"
    grep -v '^runtime_root=' "$(dirname "$cc")/config" > "$app.legacy/config"
    echo 'int main(void) { return 0; }' > "$app.legacy/main.c"
    CARGO_PORTABLE_CACHE_DIR="$app.legacy/cache" "$app.legacy/cc" "$app.legacy/main.c" -o "$app.legacy/main"

    # A direct C import must fail at link time and in a retrospective audit.
    app=$CARGO_TARGET_DIR/$triple/lchmod
    echo 'extern int lchmod(const char*, unsigned); int main(void) { return lchmod(".", 0); }' > "$app.c"
    "$portable" portable cc --target "$triple.36" "$app.c" -o "$app"
    "$portable" portable audit --target "$triple.36" "$app"
    if "$portable" portable audit --json --target "$triple.35" "$app" > "$app.json"; then
        echo 'API 35 unexpectedly accepted lchmod' >&2
        exit 1
    fi
    grep -F 'lchmod@LIBC_36 (libc.so) introduced in Android API 36' "$app.json"
    if "$portable" portable cc --target "$triple.35" "$app.c" -o "$app" > "$app.log" 2>&1; then
        echo 'API 35 unexpectedly linked lchmod' >&2
        exit 1
    fi
    grep -F 'undefined symbol: lchmod' "$app.log"
    exit 0
fi
apis=(24)
if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
    apis=({21..37})
    unset ANDROID_NDK_HOME
    # A caller's libgcc.a must take precedence over the compatibility archive.
    gcc_dir="$CARGO_TARGET_DIR/caller-gcc"
    mkdir -p "$gcc_dir"
    echo 'int caller_gcc(void) { return 0; }' > "$gcc_dir/gcc.c"
    echo 'int caller_gcc(void); int main(void) { return caller_gcc(); }' > "$gcc_dir/main.c"
    cc=("$portable" portable cc --target aarch64-linux-android.21)
    "${cc[@]}" -c "$gcc_dir/gcc.c" -o "$gcc_dir/gcc.o"
    ar crs "$gcc_dir/libgcc.a" "$gcc_dir/gcc.o"
    "${cc[@]}" "$gcc_dir/main.c" -L"$gcc_dir" -lgcc -o "$gcc_dir/main"
fi
mkdir -p "$CARGO_TARGET_DIR"
app="$CARGO_TARGET_DIR/android-cxx"
cxx=("$portable" portable c++ --target aarch64-linux-android.21)
cat > "$app.cpp" <<'CPP'
#include <iostream>
#include <stdexcept>
#include <thread>
int main() {
    std::thread([] { std::cout << 42; }).join();
    try { throw std::runtime_error("caught"); }
    catch (const std::exception& e) { std::cout << e.what(); }
}
CPP
"${cxx[@]}" -c "$app.cpp" -o "$app.o"
"${cxx[@]}" "$app.o" -o "$app"
build --features cxx --target aarch64-linux-android.21
nm -D --defined-only "$CARGO_TARGET_DIR/aarch64-linux-android/debug/libandroid_jni.so" | grep ' T probe_cxx$'
if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
    "$portable" portable audit --target aarch64-linux-android.21 "$app"
    if readelf -d "$app" | grep -F 'libc++'; then exit 1; fi
    for lib in c++ stdc++; do
        "${cxx[@]}" -r "$app.o" -l"$lib" -o "$app.partial.o"
        readelf -h "$app.partial.o" | grep -F 'REL (Relocatable file)'
        echo "-l$lib" > "$app.rsp"
        "${cxx[@]}" -r "$app.o" "-Wl,@$app.rsp" -o "$app.partial.o"
        readelf -h "$app.partial.o" | grep -F 'REL (Relocatable file)'
    done
    "${cxx[@]}" -nostdlib++ -x c++ "$gcc_dir/gcc.c" -shared -o "$app.so"
    "${cxx[@]}" -nostdlib++ "$app.o" -lc++ -o "$app.explicit"
    echo '-lc++' > "$app.rsp"
    "${cxx[@]}" -nodefaultlibs -shared "$gcc_dir/gcc.o" "-Wl,@$app.rsp" -lc -o "$app.so"
else
    readelf -d "$app" | grep -F 'Shared library: [libc++_shared.so]'
fi
for api in "${apis[@]}"; do
    TARGET_CFLAGS=-DEXPECTED_API=$api build --features configure-probe --target aarch64-linux-android.$api --target armv7-linux-androideabi.$api \
        --target x86_64-linux-android.$api --target i686-linux-android.$api \
        --target arm-linux-androideabi.$api --target thumbv7neon-linux-androideabi.$api
    check aarch64-linux-android AArch64
    check armv7-linux-androideabi ARM
    check x86_64-linux-android 'Advanced Micro Devices X86-64'
    check i686-linux-android 'Intel 80386'
    check arm-linux-androideabi ARM
    check thumbv7neon-linux-androideabi ARM
done

# Unlike rustc, the C probe relies on the driver to request the unwind header.
for probe in "$CARGO_TARGET_DIR"/x86_64-linux-android/debug/build/**/out/conftest; do
    readelf -Wl "$probe" | grep -F GNU_EH_FRAME
done

build --target aarch64-linux-android.30 --features memfd
nm -D "$CARGO_TARGET_DIR/aarch64-linux-android/debug/libandroid_jni.so" | grep ' U memfd_create@LIBC_R'
if "$portable" portable audit --json --target aarch64-linux-android.29 \
    "$CARGO_TARGET_DIR/aarch64-linux-android/debug/libandroid_jni.so" >"$CARGO_TARGET_DIR/audit.json"; then
    echo 'API 29 unexpectedly accepted memfd_create' >&2
    exit 1
fi
grep -F 'memfd_create@LIBC_R (libc.so) introduced in Android API 30' "$CARGO_TARGET_DIR/audit.json"
if [[ ${CARGO_PORTABLE_ANDROID_BACKEND:-ndk} == portable ]]; then
    grep -F '"declared_api":30' "$CARGO_TARGET_DIR/audit.json"
fi
# Reuse the same Cargo output directory to catch stale API-specific links.
if build --target aarch64-linux-android.29 --features memfd >"$CARGO_TARGET_DIR/link.log" 2>&1; then
    echo 'API 29 unexpectedly linked memfd_create' >&2
    exit 1
fi
grep 'undefined symbol: memfd_create' "$CARGO_TARGET_DIR/link.log" || { cat "$CARGO_TARGET_DIR/link.log"; exit 1; }
