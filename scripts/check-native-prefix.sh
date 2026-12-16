#!/usr/bin/env bash
# Cross-build against a target installation with a conflicting host copy.
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export PATH="$PWD/target/release:$PATH" CARGO_TARGET_DIR="$work/target"
cd "$work"
target=aarch64-unknown-linux-gnu.2.17
prefix="$work/arm deps"
host=$work/host
for dir in "$host" "$prefix"; do
    mkdir -p "$dir"/{include,lib64/pkgconfig}
    if [[ $dir == "$host" ]]; then
        version=1
        arch=()
    else
        version=2
        arch=(--target=aarch64-linux-gnu)
    fi
    echo "#define PROBE_VERSION $version" > "$dir/include/probe.h"
    echo "int probe_v$version(void);" >> "$dir/include/probe.h"
    echo "int probe_v$version(void) { return $version; }" |
        "${CLANG:-clang}" "${arch[@]}" -x c -c - -o probe.o
    ar crs "$dir/lib64/libprobe.a" probe.o
    cat > "$dir/lib64/pkgconfig/probe.pc" <<EOF
prefix=$dir
Name: probe
Description: native dependency test
Version: $version
Libs: -L"\${prefix}/lib64" -lprobe
Cflags: -I"\${prefix}/include"
EOF
done
export CMAKE_PREFIX_PATH=$host HOST_PKG_CONFIG_PATH=$host/lib64/pkgconfig
export CMAKE_LIBRARY_PATH=$host/lib64
touch "$host/include/host-only.h"

cat > Cargo.toml <<'EOF'
[package]
name = "consumer"
version = "0.1.0"
edition = "2024"

[build-dependencies]
pkg-config = "0.3"
bindgen = "0.72"

[workspace]
EOF
cat > build.rs <<'EOF'
fn main() {
    // Do not let pkg-config supply -L: exercise the Rust linker independently.
    let lib = pkg_config::Config::new().cargo_metadata(false).probe("probe").unwrap();
    assert_eq!(lib.version, "2");
    assert_eq!(lib.include_paths, [std::env::current_dir().unwrap().join("arm deps/include")]);
    let bindings = bindgen::Builder::default().header_contents("probe.h", "#include <probe.h>")
        .generate().unwrap();
    bindings.write_to_file(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("bindings.rs")).unwrap();
    println!("cargo:rustc-link-lib=probe");
}
EOF
mkdir src
cat > src/main.rs <<'EOF'
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
fn main() { assert_eq!(unsafe { probe_v2() }, 2); }
EOF
cargo portable build --target "$target" --native-prefix 'arm deps'

cat > CMakeLists.txt <<'EOF'
cmake_minimum_required(VERSION 3.16)
project(consumer C)
find_path(headers probe.h REQUIRED)
find_library(lib probe REQUIRED)
find_path(leak host-only.h)
if(leak OR NOT headers STREQUAL "${CMAKE_SOURCE_DIR}/arm deps/include" OR
   NOT lib STREQUAL "${CMAKE_SOURCE_DIR}/arm deps/lib64/libprobe.a")
  message(FATAL_ERROR "Wrong search paths: ${headers}, ${lib}, ${leak}")
endif()
find_package(PkgConfig REQUIRED)
pkg_check_modules(PROBE REQUIRED probe=2)
add_executable(consumer main.c)
target_link_libraries(consumer PRIVATE probe)
EOF
echo '#include <probe.h>
#include <stdint.h>
int main(void) { return probe_v2() != 2; }' > main.c
vars=$(cargo portable env --target "$target" --native-prefix="$prefix" --bindgen)
# A new setup must not repoint a previously exported wrapper.
cargo portable env --target "$target" --native-prefix="$host" >/dev/null
cargo portable env --target "$target" >/dev/null
overrides=$(PKG_CONFIG_LIBDIR_aarch64_unknown_linux_gnu=/custom \
    CMAKE_TOOLCHAIN_FILE=/custom BINDGEN_EXTRA_CLANG_ARGS=-DCUSTOM \
    cargo portable env --target "$target" --native-prefix="$prefix" --cmake --bindgen)
if grep -Eq '^export (PKG_CONFIG_LIBDIR|CMAKE_TOOLCHAIN_FILE|BINDGEN_EXTRA_CLANG_ARGS)_' <<< "$overrides"; then
    echo 'Replaced an explicit override' >&2
    exit 1
fi
eval "$vars"
[[ $BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu == *"$prefix/include"* ]]
[[ $(PKG_CONFIG_PATH_aarch64_unknown_linux_gnu=$HOST_PKG_CONFIG_PATH \
    "$PKG_CONFIG_aarch64_unknown_linux_gnu" --modversion probe) == 1 ]]
cmake -S . -B build -DCMAKE_TOOLCHAIN_FILE="$CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_gnu"
cmake --build build
[[ $(PKG_CONFIG_PATH=$HOST_PKG_CONFIG_PATH pkg-config --modversion probe) == 1 ]]
if command -v qemu-aarch64 && [[ -d /usr/aarch64-linux-gnu ]]; then
    qemu-aarch64 -L /usr/aarch64-linux-gnu target/aarch64-unknown-linux-gnu/debug/consumer
    qemu-aarch64 -L /usr/aarch64-linux-gnu build/consumer
fi
