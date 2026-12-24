"""Check --licenses against dist's ordered notices, and the archive when supplied."""

import lzma
from pathlib import Path
import subprocess
import sys
import tomllib


binary = Path(sys.argv[1])
dist = tomllib.loads(Path("dist-workspace.toml").read_text())["dist"]
sources = [Path(name) for name in dist["include"]]
expected = b"\n".join(source.read_bytes() for source in sources)
if len(sys.argv) == 3:
    for source in sources:
        packaged = binary.with_name(source.name)
        if packaged.read_bytes() != source.read_bytes():
            sys.exit(f"{packaged} differs from {source}")
    expected += lzma.decompress(Path(sys.argv[2]).read_bytes())

if subprocess.check_output([binary, "--licenses"]) != expected:
    sys.exit("--licenses differs from the release notices; check dist.include and VENDORED_LICENSES")
