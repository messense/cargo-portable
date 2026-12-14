#!/bin/sh
# Refresh the vendored data in crates/cross-sysroot/data from a zig release.
# The zig binary is never run; only files from its lib/ directory are copied.
# usage: scripts/update-data.sh <zig version>
set -eu
version=${1:?usage: $0 <zig version>}
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tarball=$tmp/zig.tar.xz
curl -sSfL "https://ziglang.org/download/$version/zig-x86_64-linux-$version.tar.xz" -o "$tarball"
# Check against the zig sha256 pinned in build-header-pack.py when present.
pin=$(python3 -c '
import ast, sys
tree = ast.parse(open(sys.argv[1]).read())
for node in tree.body:
    if isinstance(node, ast.Assign) and any(getattr(t, "id", None) == "UPSTREAM_SHA256" for t in node.targets):
        pins = ast.literal_eval(node.value)
        print(pins.get(sys.argv[2], {}).get("zig", ""))
' "$root/scripts/build-header-pack.py" "$version")
if [ -n "$pin" ]; then
    echo "$pin  $tarball" | sha256sum -c -
fi
tar xJf "$tarball" -C "$tmp"
lib=$(echo "$tmp"/zig-*/lib)
data=$root/crates/cross-sysroot/data
cp "$lib/libc/glibc/abilists" "$data/abilists"
cp "$lib/libc/darwin/libSystem.tbd" "$lib/libc/darwin/SDKSettings.json" "$data/"
for os in freebsd netbsd openbsd; do cp "$lib/libc/$os/abilists" "$data/$os.abilists"; done
echo "updated $data from zig $version; update the version in $data/LICENSES"
