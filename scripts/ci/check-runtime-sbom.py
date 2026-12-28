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
    out = Path(cache) / "build output"
    build = [binary, "portable", "build", "--sbom", "--release", "--locked", "--offline",
             "--manifest-path", "tests/fixtures/hello/Cargo.toml", "--target-dir", out]
    gnu = "x86_64-unknown-linux-gnu"
    subprocess.run([*build, "--target", gnu + ".2.28"], env=offline, check=True)
    image = out / gnu / "release/hello"
    sidecar = image.with_name("hello.cdx.json")
    export = [binary, "portable", "sbom", "--artifact", image, "--strict"]
    raw = subprocess.check_output(export, env=offline)
    assert raw == sidecar.read_bytes() and cache.encode() not in raw
    linked = json.loads(raw)
    validator.validate(linked)
    assert linked["metadata"]["lifecycles"] == [{"phase": "build"}]
    assert linked["metadata"]["component"]["hashes"] == [
        {"alg": "SHA-256", "content": hashlib.sha256(image.read_bytes()).hexdigest()}]
    files = {f["name"] for f in linked["components"]}
    assert "sysroot/Scrt1.o" in files and "sysroot/libc.so" not in files
    # Cargo-fresh images require matching evidence. A modified report or image must fail closed.
    subprocess.run([*build, "--target", gnu + ".2.28"], env=offline, check=True)
    sidecar.write_bytes(raw.replace(b"Scrt1.o", b"other.o"))
    changed = subprocess.run(export, env=offline, capture_output=True)
    assert changed.returncode and not changed.stdout and b"report SHA-256 mismatch" in changed.stderr
    sidecar.write_bytes(raw)
    with image.open("ab") as f:
        f.write(b"postprocessed")
    changed = subprocess.run(export, env=offline, capture_output=True)
    assert changed.returncode and not changed.stdout and b"artifact SHA-256 mismatch" in changed.stderr
    sidecar.unlink()
    missing = subprocess.run([*build, "--target", gnu + ".2.28"], env=offline, capture_output=True)
    assert missing.returncode and b"new --target-dir" in missing.stderr, missing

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

        # Rust's default CRT mode varies by target. Exercise both kinds of link.
        static = target.startswith("x86_64-")
        flags = "-Ctarget-feature=" + ("+" if static else "-") + "crt-static"
        subprocess.run([*build, "--target", target], env=dict(offline, RUSTFLAGS=flags), check=True)
        artifact = [binary, "portable", "sbom", "--artifact", out / target / "release/hello"]
        linked = json.loads(subprocess.check_output([*artifact, "--strict"], env=offline))
        validator.validate(linked)
        files = {c["name"]: c for c in linked["components"]}
        if static:
            archive = files[libc["name"]]
            assert archive["hashes"] == libc["hashes"] and archive["components"]
            # The wrapper and allocator implementation share each basename.
            for stem in ("free", "realloc"):
                members = [m for m in archive["components"] if m["name"] in (stem + ".lo", stem + ".o")]
                assert len({m["hashes"][0]["content"] for m in members}) == 2, members
        else:
            assert libc["name"] not in files and "self-contained/Scrt1.o" in files
        assert not any(p["name"] == "cargo-portable:gap" for p in linked["metadata"]["properties"])
        if static:
            # Debug sections repeat in same-named members and outlive discarded code.
            debug = [arg for arg in build if arg != "--release"]
            subprocess.run([*debug, "--target", target], env=dict(offline, RUSTFLAGS=flags), check=True)
            artifact[4] = out / target / "debug/hello"
            linked = json.loads(subprocess.check_output([*artifact, "--strict"], env=offline))
            archive = next(c for c in linked["components"] if c["name"] == libc["name"])
            assert not {"connect.lo", "connect.o"} & {m["name"] for m in archive["components"]}

        # Even a syntactically valid edit must invalidate the receipt in normal mode.
        evidence, = (Path(cache) / "provenance").glob(f"*-{target}/distribution.json")
        with evidence.open("ab") as f:
            f.write(b"\n")
        changed = subprocess.run(export, env=offline, capture_output=True)
        assert changed.returncode and not changed.stdout and b"SHA-256 mismatch" in changed.stderr, changed
