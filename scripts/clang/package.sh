#!/usr/bin/env bash
# Prepare the two binaries without bundling the Rust toolchain's LLVM.
set -euo pipefail
cd "$1"
if [[ -L bin/clang ]]; then unlink bin/clang; fi
cp bin/portable-clang bin/clang
strip bin/clang
if [[ $(uname) == Darwin ]]; then
    strip -x lib/libclang.dylib
    otool -L bin/clang | grep -F '@rpath/libclang.dylib '
    otool -L lib/libclang.dylib | grep -F '@rpath/libLLVM.dylib '
    otool -l bin/clang | grep -F 'path @loader_path/../lib '
    otool -l lib/libclang.dylib | grep -F 'path @loader_path '
    codesign --force --sign - lib/libclang.dylib
    codesign --force --sign - bin/clang
else
    strip --strip-unneeded lib/libclang.so
    rustllvm=$(basename "$(readlink lib/libLLVM.so.23.1)")
    patchelf --replace-needed "$rustllvm" libLLVM.so.23.1 \
        --force-rpath --set-rpath '$ORIGIN' lib/libclang.so
    patchelf --force-rpath --set-rpath '$ORIGIN/../lib' bin/clang
    patchelf --print-needed bin/clang | grep -Fx libclang.so
    patchelf --print-needed lib/libclang.so | grep -Fx libLLVM.so.23.1
fi
LD_BIND_NOW=1 bin/clang --version
