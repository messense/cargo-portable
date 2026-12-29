"""Collect the locked release target's notices in CARGO_PORTABLE_RUST_NOTICES."""

import json
import lzma
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib


# These crates omit the workspace LICENSE. Review it at the revision in
# .cargo_vcs_info.json before adding a new version to this fallback.
upstream = {
    # github.com/conda/rattler
    ("file_url", "0.3.3"): "rattler",
    ("rattler_conda_types", "0.61.0"): "rattler",
    ("rattler_conda_version", "0.4.0"): "rattler",
    ("rattler_digest", "2.1.1"): "rattler",
    ("rattler_macros", "1.3.2"): "rattler",
    ("rattler_redaction", "0.2.8"): "rattler",
    ("rattler_solve", "17.0.0"): "rattler",
    # github.com/Canop/lazy-regex and github.com/phylum-dev/purl
    ("lazy-regex-proc_macros", "3.6.2"): "lazy-regex",
    ("purl", "0.1.6"): "purl",
}

dist = tomllib.loads(Path("dist-workspace.toml").read_text())["dist"]


def cargo(*args):
    return subprocess.check_output(
        ["cargo", *args, "--locked", "--features", ",".join(dist["features"])], encoding="utf-8"
    )


target = sys.argv[1]
tree = cargo(
    "tree",
    "--workspace",
    "--edges=normal",
    "--prefix=none",
    "--format={p}",
    f"--target={target}",
)
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
packages = json.loads(cargo("metadata", "--format-version=1", f"--filter-platform={target}"))[
    "packages"
]
notices = {}
lines = [f"\nRust dependencies and source archives for {target}:"]
for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
    name, version = pkg["name"], pkg["version"]
    if (name, f"v{version}") not in used or not pkg["source"]:
        continue
    if pkg["source"] != "registry+https://github.com/rust-lang/crates.io-index":
        raise SystemExit(f"review source and notices for {name}")
    lines.append(
        f"{name} {version} ({pkg['license']}) https://crates.io/api/v1/crates/{name}/{version}/download"
    )
    root = Path(pkg["manifest_path"]).parent
    files = sorted(
        p
        for p in root.rglob("*")
        if p.is_file()
        and re.match(r"license|licence|copying|notice|copyright|unlicense|authors", p.name, re.I)
    )
    if not files:
        repo = upstream.get((name, version))
        if not repo:
            raise SystemExit(f"missing notices for {name} {version}")
        root = Path(__file__).parent / "licenses"
        files = [root / f"{repo}.LICENSE"]
    for path in files:
        text = "\n".join(
            line.rstrip() for line in path.read_text(encoding="utf-8").splitlines()
        ).strip()
        notices.setdefault(text, []).append(
            f"{name} {version}: {path.relative_to(root).as_posix()}"
        )

for text, names in notices.items():
    lines.extend(["", "=" * 72, *names, "", text])

Path(os.environ["CARGO_PORTABLE_RUST_NOTICES"]).write_bytes(
    lzma.compress(("\n".join(lines) + "\n").encode())
)
