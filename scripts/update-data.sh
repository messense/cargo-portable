#!/bin/sh
# Refresh the vendored data in crates/cross-sysroot/data from a zig release.
# The zig binary is never run; only files from its lib/ directory are copied.
# usage: scripts/update-data.sh <zig version>
set -eu
version=${1:?usage: $0 <zig version>}
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -sSfL "https://ziglang.org/download/$version/zig-x86_64-linux-$version.tar.xz" | tar xJ -C "$tmp"
lib=$(echo "$tmp"/zig-*/lib)
data=$root/crates/cross-sysroot/data
cp "$lib/libc/glibc/abilists" "$data/abilists"
cp "$lib/libc/darwin/libSystem.tbd" "$lib/libc/darwin/SDKSettings.json" "$data/"
for os in freebsd netbsd openbsd; do cp "$lib/libc/$os/abilists" "$data/$os.abilists"; done
echo "updated $data from zig $version; update the version in $data/LICENSES"
