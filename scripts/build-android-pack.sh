#!/usr/bin/env bash
# Release build on x86_64 Linux. Keep the compiler independent of future host bundles.
set -euo pipefail
export LC_ALL=C
[[ $(rustc -V) == 'rustc 1.100.1 '* ]] || { echo 'Use Rust 1.100.1 with llvm-tools' >&2; exit 1; }
out=${1:?usage: build-android-pack.sh OUTPUT_DIRECTORY}
mkdir -p "$out"
work=$(mktemp -d "$(realpath "$out")/build.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
curl --retry 3 -fsSL https://github.com/messense/cargo-portable/releases/download/clang-20261217/clang-x86_64-unknown-linux-gnu.tar.xz -o "$work/clang.tar.xz"
echo "83a92a934761cf91fa33bcc198319ab71c70c4fbc68e77e60fcbc7caa6e2d368  $work/clang.tar.xz" | sha256sum -c -
tar xJf "$work/clang.tar.xz" -C "$work"
ln -s "$(rustc --print sysroot)/lib/libLLVM.so.23.1-rust-1.100.1-stable" "$work/lib/libLLVM.so.23.1"
LD_LIBRARY_PATH="$work/lib" CLANG="$work/bin/clang" bash scripts/build-android-sysroot.sh "$work/sysroot"
asset=cross-sysroot-android-20261219.tar.xz
tar -C "$work/sysroot" --format=gnu --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
    --mode='u=rwX,go=rX' -cf - LICENSE.libunwind NOTICE.bionic NOTICE.libnativehelper SOURCES android-v1 bionic-crt-sources usr \
    | xz -T1 -6 > "$work/$asset"
mv "$work/$asset" "$out/$asset"
sha256sum "$out/$asset"
