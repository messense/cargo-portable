#!/usr/bin/env bash
# Run from the repository root. Only expose verified bytes to cargo-dist.
set -euo pipefail
repo=messense/cargo-portable
manifest=scripts/clang-manifest.json
archive="clang-${1:?expected a host triple}.tar.xz"
tag=$(jq -ej '.tag' "$manifest")
source_commit=$(jq -ej '.source' "$manifest")
digest=$(jq -ej --arg archive "$archive" '.sha256[$archive]' "$manifest")
[[ $tag =~ ^clang-[1-9][0-9]*$ && $source_commit =~ ^[0-9a-f]{40}$ && $digest =~ ^[0-9a-f]{64}$ ]]

mkdir -p .cache
cd .cache
gh release download "$tag" --repo "$repo" --pattern "$archive" --clobber
if command -v sha256sum >/dev/null; then
    echo "$digest  $archive" | sha256sum -c -
else
    echo "$digest  $archive" | shasum -a 256 -c -
fi
gh attestation verify "$archive" --repo "$repo" \
    --signer-workflow "$repo/.github/workflows/clang.yml" \
    --source-ref refs/heads/main --source-digest "$source_commit" --deny-self-hosted-runners
mv -f "$archive" clang.tar.xz
