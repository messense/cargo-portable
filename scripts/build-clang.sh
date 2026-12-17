#!/usr/bin/env bash
# Run in a scratch directory. Only clang.tar.xz is needed by cargo-dist.
set -euo pipefail
version=22.1.8
major=22
tag=llvmorg-$version
release=https://github.com/llvm/llvm-project/releases/download/$tag

fetch() {
    curl -fsSL --retry 3 "$1" -o "$2"
    if command -v sha256sum >/dev/null; then
        echo "$3  $2" | sha256sum -c -
    else
        echo "$3  $2" | shasum -a 256 -c -
    fi
}

case "$1" in
    *-windows-msvc)
        # The official Windows drivers statically link LLVM. Extract the target
        # architecture, not the runner's (WiX builds both MSIs on x64).
        if [[ $1 == aarch64-* ]]; then
            fetch "$release/LLVM-$version-woa64.exe" llvm.exe 76f44ef1ba6eeb5a65904e9500f042f588fade49952778ce48f0374daa934396
        else
            fetch "$release/LLVM-$version-win64.exe" llvm.exe 16e5709785fef73c854646241c4a92c5cd574318d1b33c63330dd7721903e55c
        fi
        7z x -obuild llvm.exe bin/clang.exe 'lib/clang/22/include/*'
        raw=https://raw.githubusercontent.com/llvm/llvm-project/$tag
        fetch "$raw/llvm/LICENSE.TXT" build/LICENSE-LLVM.txt 8d85c1057d742e597985c7d4e6320b015a9139385cff4cbae06ffc0ebe89afee
        fetch "$raw/clang/LICENSE.TXT" build/LICENSE-Clang.txt ebcd9bbf783a73d05c53ba4d586b8d5813dcdf3bbec50265860ccc885e606f47
        driver=bin/clang.exe
        ;;
    *-linux-musl|*-linux-gnu|*-apple-darwin)
        jobs=${CMAKE_BUILD_PARALLEL_LEVEL:-$(nproc 2>/dev/null || sysctl -n hw.ncpu)}
        [[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo "Invalid parallel build level: $jobs" >&2; exit 1; }
        flags=(-G Ninja)
        if [[ $1 == *-linux-musl ]]; then
            fetch "$release/llvm-project-$version.src.tar.xz" llvm.tar.xz 922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888
            tar xf llvm.tar.xz
            src=llvm-project-$version.src
            flags+=(-DCMAKE_EXE_LINKER_FLAGS=-static -DLLVM_ENABLE_ZLIB=OFF)
        else
            # Match Rust 1.100.1's fork, backends and ABI settings. Linking the
            # official dylib (not a locally built LLVM) also resolves C++ error
            # categories against Rust's copy of libstdc++ on Linux.
            major=23
            rev=0a5579eb649d3634a9c30ac873300cc2944fa070
            src=llvm-project-$rev
            fetch "https://codeload.github.com/rust-lang/llvm-project/tar.gz/$rev" llvm.tar.gz 7091936a040073d4ac7d9a150f558c1e488eadd8ae3565b654fed3b7be17a576
            tar xf llvm.tar.gz
            rustlib=$(rustup run --install 1.100.1 rustc --print sysroot)/lib
            flags+=(-DLLVM_LINK_LLVM_DYLIB=ON -DCLANG_LINK_CLANG_DYLIB=OFF
                -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_UNREACHABLE_OPTIMIZE=OFF -DLLVM_ENABLE_PLUGINS=OFF
                '-DLLVM_TARGETS_TO_BUILD=AArch64;AMDGPU;ARM;BPF;Hexagon;LoongArch;MSP430;Mips;NVPTX;PowerPC;RISCV;Sparc;SystemZ;WebAssembly;X86'
                '-DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD=AVR;M68k;CSKY;Xtensa'
                -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON '-DCMAKE_CXX_FLAGS_MINSIZEREL=-Oz -DNDEBUG')
            if [[ $1 == *-apple-darwin ]]; then
                name=libLLVM.dylib
                flags+=(-DLLVM_VERSIONED_DYLIB_NAME_ON_DARWIN=OFF '-DCMAKE_INSTALL_RPATH=@loader_path/../lib')
            else
                name=libLLVM.so.23.1
                flags+=(-DLLVM_USE_LINKER=lld)
            fi
        fi
        cmake -S "$src/llvm" -B build -DCMAKE_BUILD_TYPE=MinSizeRel \
            -DLLVM_ENABLE_PROJECTS=clang -DCLANG_ENABLE_STATIC_ANALYZER=OFF \
            -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_APPEND_VC_REV=OFF \
            -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_INCLUDE_TESTS=OFF -DLLVM_PARALLEL_LINK_JOBS=1 \
            "${flags[@]}"
        if [[ $1 == *-linux-musl ]]; then
            ninja -C build -j "$jobs" clang
        else
            # Use rustc's library as an input instead of rebuilding the entire
            # backend. clang also has an order-only dependency on LLVMCodeGen.
            libs=("$rustlib/$name"*)
            if [[ ${#libs[@]} != 1 || ! -f ${libs[0]} ]]; then
                echo "Expected one $name library in $rustlib" >&2
                exit 1
            fi
            ln -s "${libs[0]}" "build/lib/$name"
            grep -Fq "build lib/$name: " build/build.ninja || { echo "Missing Ninja rule for $name" >&2; exit 1; }
            sed -E -e "/^build lib\\/$name: /,/^$/d" -e '/^build .*\|\| /s/(\|\| .*)lib\/libLLVMCodeGen\.a( |$)/\1/' \
                build/build.ninja > build/frontend.ninja
            ninja -C build -f frontend.ninja -t commands clang > build/clang-commands.txt
            if grep -Fq "build lib/$name: " build/frontend.ninja || grep -Fq 'lib/libLLVMCodeGen.a' build/clang-commands.txt; then
                echo 'Clang would rebuild the LLVM backend' >&2
                exit 1
            fi
            # Removing the backend also drops the ordering edge from
            # BackendUtil.cpp to the generated TargetLibraryInfo.inc.
            ninja -C build -f frontend.ninja -j "$jobs" analysis_gen
            test -s build/include/llvm/Analysis/TargetLibraryInfo.inc
            ninja -C build -f frontend.ninja -j "$jobs" clang
        fi
        driver=bin/clang
        strip "build/bin/clang-$major"
        if [[ $1 == *-linux-gnu ]]; then
            patchelf --replace-needed "${libs[0]##*/}" "$name" \
                --force-rpath --set-rpath '$ORIGIN/../lib' build/bin/clang-23
            patchelf --print-needed build/bin/clang-23 | grep -Fx "$name"
            [[ $(patchelf --print-rpath build/bin/clang-23) == '$ORIGIN/../lib' ]]
        elif [[ $1 == *-apple-darwin ]]; then
            otool -L build/bin/clang-23 | grep -F "@rpath/$name "
            otool -l build/bin/clang-23 | grep -F 'path @loader_path/../lib '
            codesign --force --sign - build/bin/clang-23
        fi
        cp "$src/llvm/LICENSE.TXT" build/LICENSE-LLVM.txt
        cp "$src/clang/LICENSE.TXT" build/LICENSE-Clang.txt
        ;;
    *) echo "Unsupported Clang host: $1" >&2; exit 1 ;;
esac

# Dereference bin/clang so extraction needs no symlink privileges.
COPYFILE_DISABLE=1 tar -cJh -f clang.tar.xz -C build "$driver" "lib/clang/$major/include" LICENSE-LLVM.txt LICENSE-Clang.txt
