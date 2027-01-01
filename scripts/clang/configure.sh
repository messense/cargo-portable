#!/usr/bin/env bash
# Apply only to a disposable checkout of the pinned LLVM source.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dir=$1/clang/tools/libclang
mkdir -p "$dir/portable"
cp "$here"/{entry.cpp,main.c} "$dir/portable/"
cp "$here/combined.cmake" "$dir/"
if ! grep -q clang_portable_main "$dir/libclang.map"; then
    sed '/^    clang_Cursor_isGCCAssemblyVolatile;$/a\
    clang_portable_main;
' "$dir/libclang.map" > "$dir/libclang.map.new"
    mv "$dir/libclang.map.new" "$dir/libclang.map"
fi
grep -q clang_portable_main "$dir/libclang.map"
if ! grep -q 'include(combined.cmake)' "$dir/CMakeLists.txt"; then
    echo 'include(combined.cmake)' >> "$dir/CMakeLists.txt"
fi
