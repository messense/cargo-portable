"""Bind reviewed musl and LLVM source declarations to a Rust distribution offline."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--keyring", required=True, type=Path, help="trusted Rust release GPG keyring")
    parser.add_argument("--manifest", required=True, type=Path, help="original channel TOML with adjacent .asc")
    parser.add_argument("--target", required=True)
    parser.add_argument("--archive", required=True, type=Path, help="rust-std tar.xz for the target")
    parser.add_argument("--llvm-revision", required=True, help="reviewed src/llvm-project gitlink")
    parser.add_argument("--musl-version", required=True, help="reviewed musl base version")
    parser.add_argument("--musl-recipe", required=True, help="recipe path in the matching Rust commit")
    args = parser.parse_args()
    if not re.fullmatch(r"[0-9a-f]{40}", args.llvm_revision):
        parser.error("expected a full LLVM commit")

    manifest = args.manifest.read_bytes()
    subprocess.run(["gpgv", "--keyring", args.keyring.resolve(), f"{args.manifest}.asc", "-"],
                   input=manifest, check=True)
    package = tomllib.loads(manifest.decode())["pkg"]["rust-std"]
    dist = package["target"][args.target]
    data = args.archive.read_bytes()
    if hashlib.sha256(data).hexdigest() != dist["xz_hash"]:
        parser.error("rust-std archive does not match the signed manifest")

    root = Path(urlsplit(dist["xz_url"]).path).name.removesuffix(".tar.xz")
    prefix = f"{root}/rust-std-{args.target}/lib/rustlib/{args.target}/lib/self-contained/"
    files = {}
    commit = None
    with tarfile.open(fileobj=io.BytesIO(data), mode="r|xz") as archive:
        for entry in archive:
            if entry.name == f"{root}/git-commit-hash" and entry.isfile():
                commit = archive.extractfile(entry).read().decode().strip()
            if not entry.name.startswith(prefix):
                continue
            name = entry.name.removeprefix(prefix)
            key = f"self-contained/{name}"
            if not entry.isfile() or not name or "/" in name or key in files:
                parser.error(f"unexpected rust-std entry: {entry.name}")
            files[key] = hashlib.file_digest(archive.extractfile(entry), "sha256").hexdigest()
    if commit != package["git_commit_hash"] or "self-contained/libc.a" not in files:
        parser.error("missing musl runtime or incorrect rust-std commit")
    print(json.dumps(dict(target=args.target, rust_commit=commit, archive_sha256=dist["xz_hash"],
                          llvm_revision=args.llvm_revision, musl_version=args.musl_version,
                          musl_recipe=args.musl_recipe, files=files), sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
