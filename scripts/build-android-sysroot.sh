#!/usr/bin/env bash
# Build a local, link-only Android sysroot from AOSP and LLVM source on Linux.
set -euo pipefail
out=${1:?usage: build-android-sysroot.sh NEW_DIRECTORY}
mkdir -- "$out"
cd -- "$out"
root=$PWD
work=$(mktemp -d "$root/build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$work"
export PATH="$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin:$PATH"
clang=${CLANG:-clang}
inc=$root/usr/include
# crtbegin.c includes ../../bionic/libc_init_common.h.
crt=libc/arch-common/bionic
mkdir -p "$inc/android" "$crt" libc/bionic private
base=https://android.googlesource.com/platform
bionic=731631f300090436d7f5df80d50b6275c8c60a93
soong=d046c2afef086a35d24222b09f4d2c4914e8a2a5
logging=bcac7c30d88a3773a7c0bc9f5617a23a886331fd
jni=aef2939781fc0b57b4477df7160935cdf5697919
fetch() { curl --retry 3 -fsSL "$1"; }
file() { fetch "$base/$1/+/$2/$3?format=TEXT" | base64 -d > "$4"; }
file bionic "$bionic" libc/NOTICE "$root/NOTICE.bionic"
file libnativehelper "$jni" NOTICE "$root/NOTICE.libnativehelper"
cat > "$root/SOURCES" <<EOF
Android link-only sysroot. Do not package the stub shared libraries.
Bionic headers, CRT and symbol maps: $base/bionic/+/$bionic
JNI headers: $base/libnativehelper/+/$jni
Android log header and symbol map: $base/system/logging/+/$logging
Stub generator: $base/build/soong/+/$soong
Static libunwind: https://github.com/llvm/llvm-project/tree/llvmorg-20.1.8/libunwind
EOF
for dir in include kernel/uapi kernel/android/uapi; do
    fetch "$base/bionic/+archive/$bionic/libc/$dir.tar.gz" | tar xz -C "$inc"
done
fetch "$base/bionic/+archive/$bionic/libc/arch-common/bionic.tar.gz" | tar xz -C "$crt"
file bionic "$bionic" libc/bionic/libc_init_common.h libc/bionic/libc_init_common.h
for f in private/bionic_asm{,_arm,_arm64,_riscv64,_x86,_x86_64,_note}.h; do
    file bionic "$bionic" "libc/$f" "$f"
done
for lib in libc libdl libm; do
    file bionic "$bionic" "$lib/$lib.map.txt" "$lib.map.txt"
done
file system/logging "$logging" liblog/liblog.map.txt liblog.map.txt
file system/logging "$logging" liblog/include/android/log.h "$inc/android/log.h"
file libnativehelper "$jni" include_jni/jni.h "$inc/jni.h"
for tool in symbolfile ndkstubgen; do
    file build/soong "$soong" "cc/$tool/__init__.py" "$tool.py"
done
u=libunwind-20.1.8.src
fetch "https://github.com/llvm/llvm-project/releases/download/llvmorg-20.1.8/$u.tar.xz" > unwind.tar.xz
sha256sum -c <<'EOF'
0bced9d701e300f8fe6599523367e214c1f928ac559afceece58f47018e9c4a7  unwind.tar.xz
7408548e9750330940ca203ca87dd78010160e54cfbe1e233287d827e5a5b10e  symbolfile.py
66889d65ab68833d8c2fca647ac3820a54fe7835a4815294de61fb17beb13a4a  ndkstubgen.py
EOF
tar xJf unwind.tar.xz
cp "$u/LICENSE.TXT" "$root/LICENSE.libunwind"
cp -r "$crt" "$root/bionic-crt-sources"
echo '{}' > api.json
for arch in arm64 arm x86 x86_64 riscv64; do
    floor=21
    headers=${arch%_64}
    case $arch in
        arm64) triple=aarch64-linux-android; opts=(-mno-outline-atomics) ;;
        arm) triple=armv7a-linux-androideabi; opts=(-mfloat-abi=softfp -mfpu=vfpv3-d16) ;;
        x86) triple=i686-linux-android; opts=(-mstackrealign) ;;
        x86_64) triple=x86_64-linux-android; opts=() ;;
        riscv64) triple=riscv64-linux-android; opts=(-march=rv64gcv_zba_zbb_zbs -mabi=lp64d); floor=35; headers=riscv ;;
    esac
    dir=$root/usr/lib/$triple
    mkdir -p "$dir" "$arch"
    cc=("$clang" --sysroot="$root" -idirafter "$inc/asm-$headers" "${opts[@]}" -O2 -fPIC)
    # Build once at the floor: later headers can introduce references to stderr.
    for src in "$u"/src/{libunwind.cpp,Unwind-EHABI.cpp,UnwindLevel1.c,UnwindLevel1-gcc-ext.c,UnwindRegistersRestore.S,UnwindRegistersSave.S}; do
        case $src in
            *.cpp) lang=(-std=c++17 -fno-exceptions -fno-rtti -nostdinc++) ;;
            *.c) lang=(-std=c99 -fexceptions) ;;
            *) lang=() ;;
        esac
        "${cc[@]}" --target="$triple$floor" -I"$u/include" -D_LIBUNWIND_IS_NATIVE_ONLY -DNDEBUG \
            -funwind-tables -ffunction-sections -fdata-sections "${lang[@]}" -c "$src" -o "$arch/${src##*/}.o"
    done
    llvm-ar crs "$dir/libunwind.a" "$arch"/*.o
    for ((api=floor; api<=37; api++)); do
        echo "Building $triple.$api"
        dst=$dir/$api
        mkdir "$dst"
        target=--target=$triple$api
        for lib in libc libdl libm liblog; do
            PYTHONHASHSEED=0 python3 ndkstubgen.py --arch "$arch" --api "$api" --api-map api.json "$lib.map.txt" stub.c stub.map stub.lst
            "${cc[@]}" "$target" -fno-builtin -c stub.c -o stub.o
            version=()
            if ((api >= 23)); then version=(--version-script=stub.map); fi
            rust-lld -flavor gnu -shared -soname "$lib.so" "${version[@]}" stub.o -o "$dst/$lib.so"
        done
        "${cc[@]}" "$target" -D__ASSEMBLY__ -DPLATFORM_SDK_VERSION="$api" -I. -c "$crt/crtbrand.S" -o brand.o
        "${cc[@]}" "$target" -c "$crt/crtbegin_so.c" -o begin.o
        rust-lld -flavor gnu -r begin.o brand.o -o "$dst/crtbegin_so.o"
        "${cc[@]}" "$target" -c "$crt/crtbegin.c" -o begin.o
        rust-lld -flavor gnu -r begin.o brand.o -o "$dst/crtbegin_dynamic.o"
        "${cc[@]}" "$target" -D__ASSEMBLY__ -I. -c "$crt/crtend_so.S" -o "$dst/crtend_so.o"
        "${cc[@]}" "$target" -D__ASSEMBLY__ -I. -c "$crt/crtend.S" -o "$dst/crtend_android.o"
    done
done
touch "$root/android-v1"
