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
cmake_minimum_required(VERSION ${policy_version})
set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
project(msvc C)
if(NOT MSVC OR NOT CMAKE_C_COMPILER_ID STREQUAL "Clang")
  message(FATAL_ERROR "Expected Clang with the MSVC frontend")
endif()
set(CMAKE_C_STANDARD_LIBRARIES "")
find_path(dep_include portable-dep.h)
add_executable(probe probe.c probe.rc)
target_include_directories(probe PRIVATE "${dep_include}")
target_compile_options(probe PRIVATE $<$<COMPILE_LANGUAGE:C>:/source-charset:utf-8>)
target_link_libraries(probe PRIVATE MixedCase)
target_link_options(probe PRIVATE /entry:start /nodefaultlib)
EOF
printf '#include <portable-dep.h>\nvoid start(void) { helper(); }\n' > "$work/probe.c"
echo 'void helper(void) {}' > "$work/helper.c"
echo '1 RCDATA { 42 }' > "$work/probe.rc"

host=$work/target/debug/build/dep/out
mkdir -p "$host/include"
echo '#error host header' > "$host/include/portable-dep.h"
for arch in x86_64 i686 aarch64; do
    case $arch in
        x86_64) machine=AMD64 ;;
        i686) machine=I386 ;;
        aarch64) machine=ARM64 ;;
    esac
    vars=$(cargo portable env --target "$arch-pc-windows-msvc" --manifest-path tests/fixtures/hello/Cargo.toml)
    eval "$vars"
    toolchain=CMAKE_TOOLCHAIN_FILE_${arch}_pc_windows_msvc
    cc=CC_${arch}_pc_windows_msvc
    sdk_arch=$arch
    if [[ $arch == i686 ]]; then sdk_arch=x86; fi
    [[ ${!cc} == */clang-cl ]]
    "${!cc}" /c "$work/helper.c" "/Fo$work/helper.obj"
    llvm-lib-20 "/out:$work/sdk/crt/lib/$sdk_arch/mixedcase.lib" "$work/helper.obj"
    dep=$work/target/$arch-pc-windows-msvc/debug/build/dep/out
    mkdir -p "$dep/include"
    echo 'void helper(void);' > "$dep/include/portable-dep.h"
    export CMAKE_PREFIX_PATH="$host:$dep"
    for crt in msvcrt libcmt; do
        build=$work/$arch-$crt
        export CARGO_CFG_TARGET_FEATURE=""
        policy_version=3.20
        # Older projects predate CMP0091 and use the Debug flags for CRT selection.
        if [[ $arch == i686 ]]; then policy_version=3.14; fi
        if [[ $crt == libcmt ]]; then export CARGO_CFG_TARGET_FEATURE=crt-static; fi
        cmake -S "$work" -B "$build" -G Ninja -Dpolicy_version="$policy_version" -DCMAKE_BUILD_TYPE=Debug -DCMAKE_TOOLCHAIN_FILE="${!toolchain}"
        cmake --build "$build"
        llvm-readobj-20 --coff-directives "$build/CMakeFiles/probe.dir/probe.c.obj" | grep -F "/DEFAULTLIB:$crt.lib"
        llvm-readobj-20 --file-headers --coff-resources "$build/probe.exe" > "$build/pe.txt"
        grep -F "Machine: IMAGE_FILE_MACHINE_$machine " "$build/pe.txt"
        grep -F 'Type: RCDATA' "$build/pe.txt"
    done
done
