#!/bin/sh
# Check the header pack parts in <dir> against the sha256s pinned in
# crates/cross-sysroot/src/data.rs, and verify the embedded packs' license texts.
# usage: scripts/check-header-pack.sh <dir>
set -eu
dir=${1:?usage: $0 <dir>}
data_rs=$(dirname "$0")/../crates/cross-sysroot/src/data.rs
version=$(sed -n 's/^pub const PACK_VERSION: &str = "\([^"]*\)";$/\1/p' "$data_rs")
# PARTS lists each part's name and sha256 on lines of their own.
sed -n '/^pub const PARTS/,/^];/s/^ *"\([^"]*\)",$/\1/p' "$data_rs" | paste - - |
    while read -r part sha; do
        echo "$sha  $dir/cross-sysroot-data-$version-$part.tar.xz"
    done | sha256sum -c

# Pinning a new pack must not silently drop full license texts or their notices.
check_licenses() {
    part=$1
    shift
    archive=$dir/cross-sysroot-data-$version-$part.tar.xz
    notice=$(tar -xOf "$archive" "parts/$part")
    for license do
        tar -xOf "$archive" "licenses/$license" | cmp - "$(dirname "$0")/licenses/$license"
        printf '%s\n' "$notice" | grep -Fq "  $license  "
    done
}
check_licenses darwin apsl-2.0.txt apsl-1.1.txt apache-2.0.txt
check_licenses linux lgpl-2.1.txt gpl-2.0.txt linux-syscall-note.txt
