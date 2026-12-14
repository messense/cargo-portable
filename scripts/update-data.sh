#!/bin/sh
# Refresh the vendored data in crates/cross-sysroot/data from a zig release.
# The zig binary is never run; only files from its lib/ directory are copied.
# Honors ZIG_MIRRORS (comma-separated mirror base URLs) before falling back to
# ziglang.org, always verifying the downloaded tarball against UPSTREAM_SHA256
# in scripts/build-header-pack.py.
# usage: scripts/update-data.sh <zig version>
set -eu
version=${1:?usage: $0 <zig version>}
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tarball=$tmp/zig.tar.xz
filename="zig-x86_64-linux-$version.tar.xz"

# Require the zig sha256 pinned in build-header-pack.py so every mirror is
# cryptographically verified before unpacking.
pin=$(python3 -c '
import ast, sys
tree = ast.parse(open(sys.argv[1]).read())
for node in tree.body:
    if isinstance(node, ast.Assign) and any(getattr(t, "id", None) == "UPSTREAM_SHA256" for t in node.targets):
        pins = ast.literal_eval(node.value)
        print(pins.get(sys.argv[2], {}).get("zig", ""))
' "$root/scripts/build-header-pack.py" "$version")
if [ -z "$pin" ]; then
    echo "error: no pinned zig sha256 for $version in scripts/build-header-pack.py UPSTREAM_SHA256" >&2
    exit 1
fi

urls=$(python3 -c '
import os, sys
version, filename = sys.argv[1], sys.argv[2]
for entry in os.environ.get("ZIG_MIRRORS", "").split(","):
    base = entry.strip().rstrip("/")
    if base:
        print(f"{base}/{filename}?source=github-messense-cargo-portable")
print(f"https://ziglang.org/download/{version}/{filename}")
' "$version" "$filename")

downloaded=0
while IFS= read -r url; do
    [ -n "$url" ] || continue
    rm -f "$tarball"
    echo "downloading $url" >&2
    if ! curl -sSfL --connect-timeout 30 "$url" -o "$tarball"; then
        echo "warning: mirror failed ($url): download error; trying next URL" >&2
        continue
    fi
    got=$(python3 -c '
import hashlib, sys
h = hashlib.sha256()
with open(sys.argv[1], "rb") as f:
    for chunk in iter(lambda: f.read(65536), b""):
        h.update(chunk)
print(h.hexdigest())
' "$tarball")
    if [ "$got" != "$pin" ]; then
        echo "warning: mirror failed ($url): sha256 $got != expected $pin; trying next URL" >&2
        rm -f "$tarball"
        continue
    fi
    downloaded=1
    break
done <<EOF
$urls
EOF

if [ "$downloaded" -ne 1 ]; then
    echo "error: failed to download verified $filename from all configured URLs" >&2
    exit 1
fi

tar xJf "$tarball" -C "$tmp"
lib=$(echo "$tmp"/zig-*/lib)
data=$root/crates/cross-sysroot/data
cp "$lib/libc/glibc/abilists" "$data/abilists"
cp "$lib/libc/darwin/libSystem.tbd" "$lib/libc/darwin/SDKSettings.json" "$data/"
for os in freebsd netbsd openbsd; do cp "$lib/libc/$os/abilists" "$data/$os.abilists"; done
echo "updated $data from zig $version; update the version in $data/LICENSES"
