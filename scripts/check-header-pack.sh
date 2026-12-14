#!/bin/sh
# Check the header pack parts in <dir> against the sha256s pinned in
# crates/cross-sysroot/src/data.rs, and that <dir> has every pinned part.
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
