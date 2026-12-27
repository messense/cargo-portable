"""Exercise real rustup archives and offline runtime export in an isolated cache."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib

from jsonschema import Draft7Validator


schema = subprocess.check_output([
    "curl", "-fsSL", "--retry", "3",
    "https://raw.githubusercontent.com/CycloneDX/specification/"
    "0bd48c88d1b1877c7a3536252e06893850763190/schema/bom-1.6.schema.json",
])
if hashlib.sha256(schema).hexdigest() != "18f57f7482593bad9f21b4feed09084640cbeff419d62ad5090c5ceccca5b37d":
    sys.exit("unexpected CycloneDX schema digest")
validator = Draft7Validator(json.loads(schema))
rustlib = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()) / "lib/rustlib"
channel = tomllib.loads((rustlib / "multirust-channel-manifest.toml").read_text())
binary = sys.argv[1]

with tempfile.TemporaryDirectory() as cache:
    online = dict(os.environ, CARGO_PORTABLE_CACHE_DIR=cache, CARGO_NET_OFFLINE="false")
    offline = dict(online, CARGO_NET_OFFLINE="true", HTTPS_PROXY="http://127.0.0.1:1")
    llvm = None
    for target in ("x86_64-unknown-linux-musl", "riscv64gc-unknown-linux-musl"):
        prepare = [binary, "portable", "prepare", "--compiler-rt", "--target", target]
        result = subprocess.run(prepare, env=online, stderr=subprocess.PIPE, check=True)
        sys.stderr.buffer.write(result.stderr)
        sys.stderr.buffer.flush()
        if llvm and (b"api.github.com" in result.stderr or b"rust.googlesource.com" in result.stderr):
            sys.exit("second target did not reuse Rust source lookups")

        subprocess.run([*prepare, "--offline"], env=offline, check=True)
        export = [binary, "portable", "sbom", "--runtime", "--target", target]
        raw = subprocess.check_output([*export, "--strict", "--offline"], env=offline)
        assert raw == subprocess.check_output(export, env=offline)
        bom = json.loads(raw)
        validator.validate(bom)
        assert bom["specVersion"] == "1.6"
        props = {p["name"]: p["value"] for p in bom["metadata"]["properties"]}
        assert "cargo-portable:gap" not in props
        assert props["cargo-portable:target"] == target
        assert props["cargo-portable:rust_std_archive_sha256"] == channel["pkg"]["rust-std"]["target"][target]["xz_hash"]
        revision = props["cargo-portable:rust_std_llvm_revision"]
        assert revision and (llvm is None or revision == llvm)
        llvm = revision
        libc = next(c for c in bom["components"] if c["name"] == "self-contained/libc.a")
        digest = hashlib.sha256((rustlib / target / "lib/self-contained/libc.a").read_bytes()).hexdigest()
        assert {"alg": "SHA-256", "content": digest} in libc["hashes"]

        # Even a syntactically valid edit must invalidate the receipt in normal mode.
        evidence, = (Path(cache) / "provenance").glob(f"*-{target}/distribution.json")
        with evidence.open("ab") as f:
            f.write(b"\n")
        changed = subprocess.run(export, env=offline, capture_output=True)
        assert changed.returncode and not changed.stdout and b"SHA-256 mismatch" in changed.stderr, changed
