#!/usr/bin/env bash
# Run in a scratch directory. Only clang.tar.xz is needed by cargo-dist.
set -euo pipefail
here=$(cd "$(dirname "$0")/clang" && pwd)
jobs=${CMAKE_BUILD_PARALLEL_LEVEL:-$(nproc 2>/dev/null || sysctl -n hw.ncpu)}
[[ $jobs =~ ^[1-9][0-9]*$ ]] || { echo "Invalid parallel build level: $jobs" >&2; exit 1; }

configure() {
    bash "$here/configure.sh" "$src"
    cmake -S "$src/llvm" -B build -G Ninja -DCMAKE_BUILD_TYPE=MinSizeRel \
        -DLLVM_ENABLE_PROJECTS=clang -DCLANG_ENABLE_STATIC_ANALYZER=OFF \
        -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF -DLLVM_APPEND_VC_REV=OFF \
        -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_INCLUDE_TESTS=OFF -DLLVM_PARALLEL_LINK_JOBS=1 \
        -DLLVM_ENABLE_ASSERTIONS=OFF -DLLVM_ENABLE_PLUGINS=OFF -DCLANG_LINK_CLANG_DYLIB=OFF "$@"
}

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
        # Rust does not ship a usable LLVM DLL. Build once with the same
        # backends as the official Windows driver, and statically link the CRT.
        major=22
        tag=llvmorg-22.1.8
        src=llvm-project-$tag
        fetch "https://codeload.github.com/llvm/llvm-project/tar.gz/refs/tags/$tag" llvm.tar.gz ad18b70e287954c3d62bc7e0b86e7b7af2adf87bcfce21c15fe717f101d7aace
        # Skip test trees and utility symlinks that require Windows privileges.
        tar xf llvm.tar.gz --exclude="$src/clang/test" --exclude="$src/llvm/test" \
            --exclude="$src/llvm/utils/mlgo-utils/*.py" "$src"/{llvm,clang,cmake,third-party}
        configure -DCMAKE_C_COMPILER=cl -DCMAKE_CXX_COMPILER=cl \
            -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded -DLLVM_ENABLE_ZLIB=OFF \
            '-DLLVM_TARGETS_TO_BUILD=AArch64;ARM;BPF;NVPTX;RISCV;WebAssembly;X86'
        ninja -C build -j "$jobs" portable-clang
        cp build/bin/portable-clang.exe build/bin/clang.exe
        driver=(bin/clang.exe bin/libclang.dll)
        ;;
    *-linux-gnu|*-apple-darwin)
        if [[ $1 == *-linux-gnu ]]; then
            # Only extract G++ (for discovery) and the matching headers and
            # static archive. Clang and cargo-portable provide everything else.
            repo=$(cd "$(dirname "$0")/.." && pwd)
            channel=https://conda.anaconda.org/conda-forge
            case "$1" in
                x86_64-unknown-linux-gnu)
                    fetch "$channel/linux-64/gxx_impl_linux-64-13.4.0-h5415f34_20.conda" gxx.conda 688ef3ea82110a862b3b6be6175b087c698b54c542944fc8b7b92f2bffb82050
                    fetch "$channel/noarch/libstdcxx-devel_linux-64-13.4.0-h6963c3b_120.conda" std.conda c322903ff3c6330ad9a9da72b2b86503595fc072a7d90405021491168c21701c ;;
                aarch64-unknown-linux-gnu)
                    fetch "$channel/linux-aarch64/gxx_impl_linux-aarch64-13.4.0-hde1a13e_20.conda" gxx.conda 81bb5bc4fc1778f8699a4d675b45ccf81ad974fdb0bbb063e0bcf3cee9977776
                    fetch "$channel/noarch/libstdcxx-devel_linux-aarch64-13.4.0-h54ca4b8_20.conda" std.conda 8bebed8bee0f1c89752d576b9bebcf6324368d4381e2c1c2aab7922c2dc6b19b ;;
                *) echo "Unsupported GNU host: $1" >&2; exit 1 ;;
            esac
            mkdir gcc
            for pkg in gxx.conda std.conda; do
                unzip -p "$pkg" 'pkg-*.tar.zst' | tar --zstd -xf - -C gcc
            done
            # The pack uses modern math.h even at 2.17. Tell <cmath> to use
            # its builtins instead of the pre-2.23 ::isinf/::isnan overloads.
            sed -i 's/^#define _GLIBCXX_NO_OBSOLETE_ISINF_ISNAN_DYNAMIC .*/#define _GLIBCXX_NO_OBSOLETE_ISINF_ISNAN_DYNAMIC 1/' \
                gcc/lib/gcc/*/13.4.0/include/c++/*/bits/os_defines.h
            cargo build --locked --manifest-path "$repo/Cargo.toml" -p cargo-portable --target-dir bootstrap
            wrappers=$(CARGO_PORTABLE_GXX="$PWD/gcc/bin/${1%%-*}-conda-linux-gnu-g++" \
                bootstrap/debug/cargo-portable env --shell sh --target "$1.2.17")
            eval "$wrappers"
            cc_var=CC_${1//-/_}
            cxx_var=CXX_${1//-/_}
            export CC=${!cc_var} CXX=${!cxx_var}
        fi
        # Match Rust 1.100.1's fork, backends and ABI settings. Linking the
        # official dylib also resolves C++ error categories against Rust's
        # copy of libstdc++ on Linux.
        major=23
        rev=0a5579eb649d3634a9c30ac873300cc2944fa070
        src=llvm-project-$rev
        fetch "https://codeload.github.com/rust-lang/llvm-project/tar.gz/$rev" llvm.tar.gz 7091936a040073d4ac7d9a150f558c1e488eadd8ae3565b654fed3b7be17a576
        tar xf llvm.tar.gz
        rustlib=$(rustup run --install 1.100.1 rustc --print sysroot)/lib
        flags=(-DLLVM_LINK_LLVM_DYLIB=ON -DLLVM_UNREACHABLE_OPTIMIZE=OFF
            '-DLLVM_TARGETS_TO_BUILD=AArch64;AMDGPU;ARM;BPF;Hexagon;LoongArch;MSP430;Mips;NVPTX;PowerPC;RISCV;Sparc;SystemZ;WebAssembly;X86'
            '-DLLVM_EXPERIMENTAL_TARGETS_TO_BUILD=AVR;M68k;CSKY;Xtensa'
            -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON '-DCMAKE_CXX_FLAGS_MINSIZEREL=-Oz -DNDEBUG')
        if [[ $1 == *-apple-darwin ]]; then
            name=libLLVM.dylib
            # Match Rust 1.100.1's libLLVM, not the build runner's macOS.
            case "$1" in
                x86_64-apple-darwin) minos=10.12 ;;
                aarch64-apple-darwin) minos=11.0 ;;
                *) echo "Unsupported macOS host: $1" >&2; exit 1 ;;
            esac
            flags+=("-DCMAKE_OSX_DEPLOYMENT_TARGET=$minos")
            flags+=(-DLLVM_VERSIONED_DYLIB_NAME_ON_DARWIN=OFF '-DCMAKE_INSTALL_RPATH=@loader_path/../lib')
        else
            name=libLLVM.so.23.1
            flags+=(-DLLVM_USE_LINKER=lld -DLLVM_ENABLE_ZLIB=OFF)
        fi
        configure "${flags[@]}"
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
        ninja -C build -f frontend.ninja -t commands portable-clang > build/clang-commands.txt
        if grep -Fq "build lib/$name: " build/frontend.ninja || grep -Fq 'lib/libLLVMCodeGen.a' build/clang-commands.txt; then
            echo 'Clang would rebuild the LLVM backend' >&2
            exit 1
        fi
        # Removing the backend also drops the ordering edge from
        # BackendUtil.cpp to the generated TargetLibraryInfo.inc.
        ninja -C build -f frontend.ninja -j "$jobs" analysis_gen
        test -s build/include/llvm/Analysis/TargetLibraryInfo.inc
        ninja -C build -f frontend.ninja -j "$jobs" portable-clang
        bash "$here/package.sh" build
        if [[ $1 == *-linux-gnu ]]; then
            driver=(bin/clang lib/libclang.so)
        else
            driver=(bin/clang lib/libclang.dylib)
        fi
        ;;
    *) echo "Unsupported Clang host: $1" >&2; exit 1 ;;
esac

cp "$src/llvm/LICENSE.TXT" build/LICENSE-LLVM.txt
cp "$src/clang/LICENSE.TXT" build/LICENSE-Clang.txt
COPYFILE_DISABLE=1 tar -cJh -f clang.tar.xz -C build "${driver[@]}" "lib/clang/$major/include" LICENSE-LLVM.txt LICENSE-Clang.txt
