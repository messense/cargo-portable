"""Publish a checked header pack without replacing any release assets."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def api(endpoint):
    # List releases including drafts. A failed lookup must never mean "new tag".
    pages = subprocess.check_output([
        "gh", "api", "--paginate", "--slurp", f"repos/{{owner}}/{{repo}}/{endpoint}"
    ])
    return [item for page in json.loads(pages) for item in page]


def publish(version, directory):
    tag = f"data-{version}"
    source = os.environ["GITHUB_SHA"]
    sums = directory / "SHA256SUMS"
    parts = sorted(directory.glob("*.tar.xz"))
    hashes = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in parts}
    if not parts or sorted(sums.read_text().splitlines()) != sorted(
        f"{digest}  {name}" for name, digest in hashes.items()
    ):
        sys.exit("SHA256SUMS does not match the header pack")
    hashes[sums.name] = hashlib.sha256(sums.read_bytes()).hexdigest()

    matches = [r for r in api("releases?per_page=100") if r["tag_name"] == tag]
    if len(matches) > 1:
        sys.exit(f"Multiple releases for {tag}; refusing to publish")
    if matches:
        release = matches[0]
        draft = release["draft"]
        existing = set()
        for asset in release["assets"]:
            name = asset["name"]
            if name not in hashes or asset.get("digest") != f"sha256:{hashes[name]}":
                sys.exit(f"{tag}: cannot verify identical {name}; bump PACK_VERSION")
            existing.add(name)
        missing = [p for p in parts if p.name not in existing]
        if sums.name not in existing:
            # Without the checksum list only the original build can resume a partial draft.
            if missing and not (draft and release["target_commitish"] == source):
                sys.exit(f"{tag}: incomplete pack without SHA256SUMS; bump PACK_VERSION")
            subprocess.run(["gh", "release", "upload", tag, sums], check=True)
    else:
        refs = api(f"git/matching-refs/tags/{tag}")
        if any(ref["ref"] == f"refs/tags/{tag}" for ref in refs):
            sys.exit(f"{tag} already exists without a release; bump PACK_VERSION")
        data = Path(__file__).resolve().parents[1] / "crates/cross-sysroot/src/data.rs"
        zig = re.search(r'pub const ZIG_VERSION: &str = "([^"]+)";', data.read_text(encoding="utf-8"))[1]
        notes = (
            f"C/C++ header pack {version}, built by `scripts/build-header-pack.py`: "
            f"OS headers and libc++ from Zig {zig}, libc++ 18 from Zig 0.13.0, "
            "illumos headers from the project’s sysroot and source trees, "
            "source-derived interfaces for ARM64 illumos, DragonFly BSD, Haiku, "
            f"GNU/Hurd and OpenHarmony, and LLVM libunwind sources.\n\n```\n{sums.read_text()}```"
        )
        # Reserve the complete set of hashes before uploading any parts.
        subprocess.run([
            "gh", "release", "create", tag, "--draft", "--target", source,
            "--title", f"Header pack {version}", "--notes", notes, sums,
        ], check=True)
        draft = True
        missing = parts

    if missing:
        subprocess.run(["gh", "release", "upload", tag, *missing], check=True)
    if draft:
        subprocess.run(["gh", "release", "edit", tag, "--draft=false", "--latest=false"], check=True)


if __name__ == "__main__":
    publish(sys.argv[1], Path(sys.argv[2]))
