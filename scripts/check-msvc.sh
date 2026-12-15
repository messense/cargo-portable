#!/usr/bin/env bash
# A freestanding PE needs neither Microsoft headers nor redistributable libraries.
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export PATH="$PWD/target/release:$PATH"
export CARGO_TARGET_DIR="$work/target" CARGO_PORTABLE_MSVC_SDK="$work/sdk"
mkdir -p "$work/sdk/crt/"{include,lib/{x86,x86_64,aarch64}}
mkdir -p "$work/sdk/sdk/include/"{ucrt,um,shared,winrt}

cat > "$work/CMakeLists.txt" <<'EOF'
cmake_minimum_required(VERSION 3.20)
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
project(msvc C)
set(CMAKE_C_STANDARD_LIBRARIES "")
add_executable(probe probe.c probe.rc)
target_link_options(probe PRIVATE -Wl,/entry:start,/nodefaultlib)
EOF
echo 'void start(void) {}' > "$work/probe.c"
echo '1 RCDATA { 42 }' > "$work/probe.rc"

for arch in x86_64 i686 aarch64; do
    case $arch in
        x86_64) machine=AMD64 ;;
        i686) machine=I386 ;;
        aarch64) machine=ARM64 ;;
    esac
    vars=$(cargo portable env --target "$arch-pc-windows-msvc" --manifest-path tests/fixtures/hello/Cargo.toml)
    eval "$vars"
    toolchain=CMAKE_TOOLCHAIN_FILE_${arch}_pc_windows_msvc
    for crt in msvcrt libcmt; do
        build=$work/$arch-$crt
        export CARGO_CFG_TARGET_FEATURE=""
        if [[ $crt == libcmt ]]; then export CARGO_CFG_TARGET_FEATURE=crt-static; fi
        cmake -S "$work" -B "$build" -G Ninja -DCMAKE_BUILD_TYPE=Debug -DCMAKE_TOOLCHAIN_FILE="${!toolchain}"
        cmake --build "$build"
        llvm-readobj-20 --coff-directives "$build/CMakeFiles/probe.dir/probe.c.obj" | grep -F "/DEFAULTLIB:$crt.lib"
        llvm-readobj-20 --file-headers --coff-resources "$build/probe.exe" > "$build/pe.txt"
        grep -F "Machine: IMAGE_FILE_MACHINE_$machine " "$build/pe.txt"
        grep -F 'Type: RCDATA' "$build/pe.txt"
    done
done
