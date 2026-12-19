#!/usr/bin/env python3
"""Check for new stable Zig releases and apply header-pack updates.

Queries https://ziglang.org/download/index.json (or --index-file for offline
testing), compares the newest stable semver release against ZIG_VERSION in
crates/cross-sysroot/src/data.rs, and optionally updates the repository files.

usage:
  scripts/check-zig-update.py --check [--index-file PATH] [--root DIR]
  scripts/check-zig-update.py --apply [--index-file PATH] [--pack-dir DIR] [--force] [--root DIR]
  scripts/check-zig-update.py --self-test
"""

import argparse
import ast
from datetime import datetime, timezone
import hashlib
import http.server
import importlib.util
import io
import json
import lzma
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
import urllib.request
from pathlib import Path

ZIG_INDEX_URL = "https://ziglang.org/download/index.json"
LIBCXX_ZIG_URL = "https://codeberg.org/ziglang/zig/raw/tag/{v}/src/libs/libcxx.zig"
RELEASE_BASE_URL = (
    "https://github.com/messense/cargo-portable/releases/download/data-{pack_version}"
)
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")


def parse_semver(version: str):
    """Parse a strict stable X.Y.Z semver string into an int tuple, or None."""
    m = SEMVER_RE.fullmatch(version.strip())
    if not m:
        return None
    return (int(m.group(1)), int(m.group(2)), int(m.group(3)))


def load_index(index_file: Path | None = None) -> dict:
    if index_file is not None:
        return json.loads(index_file.read_text(encoding="utf-8"))
    with urllib.request.urlopen(ZIG_INDEX_URL, timeout=60) as resp:
        return json.loads(resp.read().decode("utf-8"))


def latest_stable_release(index: dict) -> tuple[str, str, str]:
    """Return (version, tarball_url, shasum) for the newest stable Zig release."""
    best = None
    for key, entry in index.items():
        if key == "master" or not isinstance(entry, dict):
            continue
        parsed = parse_semver(key)
        if parsed is None:
            continue
        linux = entry.get("x86_64-linux")
        if not isinstance(linux, dict):
            continue
        tarball = linux.get("tarball")
        shasum = linux.get("shasum")
        if not tarball or not shasum:
            continue
        if best is None or parsed > best[0]:
            best = (parsed, key, tarball, shasum)
    if best is None:
        raise RuntimeError("no stable x86_64-linux release found in Zig index")
    return best[1], best[2], best[3]


def read_current_zig_version(data_rs: Path) -> str:
    text = data_rs.read_text(encoding="utf-8")
    m = re.search(r'^pub const ZIG_VERSION: &str = "([^"]+)";$', text, re.M)
    if not m:
        raise RuntimeError(f"could not find ZIG_VERSION in {data_rs}")
    return m.group(1)


def compute_status(root: Path, index: dict) -> dict:
    current = read_current_zig_version(root / "crates/cross-sysroot/src/data.rs")
    latest, tarball_url, shasum = latest_stable_release(index)
    cur_parsed = parse_semver(current)
    lat_parsed = parse_semver(latest)
    if cur_parsed is None or lat_parsed is None:
        raise RuntimeError(f"invalid semver comparison: current={current!r}, latest={latest!r}")
    return {
        "current_version": current,
        "latest_version": latest,
        "tarball_url": tarball_url,
        "shasum": shasum,
        "update_available": lat_parsed > cur_parsed,
    }


def fetch_libcxx_zig_sha256(version: str) -> str:
    url = LIBCXX_ZIG_URL.format(v=version)
    print(f"downloading {url}", file=sys.stderr)
    with urllib.request.urlopen(url, timeout=60) as resp:
        data = resp.read()
    return hashlib.sha256(data).hexdigest()


def update_build_header_pack(path: Path, version: str, zig_sha256: str, libcxx_sha256: str) -> None:
    text = path.read_text(encoding="utf-8")
    tree = ast.parse(text)
    target_node = None
    for node in tree.body:
        if isinstance(node, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == "UPSTREAM_SHA256" for t in node.targets
        ):
            target_node = node
            break
    if target_node is None:
        raise RuntimeError(f"could not find UPSTREAM_SHA256 in {path}")
    pins = ast.literal_eval(target_node.value)
    pins[version] = {
        "zig": zig_sha256,
        "libcxx.zig": libcxx_sha256,
    }
    ordered_keys = sorted(
        pins.keys(),
        key=lambda v: (parse_semver(v) is not None, parse_semver(v) or (), v),
    )
    rendered = ["UPSTREAM_SHA256 = {"]
    for k in ordered_keys:
        entry = pins[k]
        rendered.append(f'    "{k}": {{')
        rendered.append(f'        "zig": "{entry["zig"]}",')
        rendered.append(f'        "libcxx.zig": "{entry["libcxx.zig"]}",')
        rendered.append("    },")
    rendered.append("}")

    lines = text.splitlines(keepends=True)
    replacement = "".join(line + "\n" for line in rendered)
    updated = (
        "".join(lines[: target_node.lineno - 1])
        + replacement
        + "".join(lines[target_node.end_lineno :])
    )
    path.write_text(updated, encoding="utf-8")


def parse_sha256sums(sums_path: Path, pack_version: str) -> list[tuple[str, str]]:
    prefix = f"cross-sysroot-data-{pack_version}-"
    suffix = ".tar.xz"
    parts = []
    for raw in sums_path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line:
            continue
        sha, filename = line.split(None, 1)
        filename = filename.strip()
        if not (filename.startswith(prefix) and filename.endswith(suffix)):
            raise RuntimeError(f"unexpected SHA256SUMS entry: {line!r}")
        part = filename[len(prefix) : -len(suffix)]
        parts.append((part, sha))
    if not parts:
        raise RuntimeError(f"no parts found in {sums_path}")
    return parts


def _sub_once(pattern: str, repl: str, text: str, label: str, flags: int = 0) -> str:
    new_text, count = re.subn(pattern, repl, text, count=1, flags=flags)
    if count != 1:
        raise RuntimeError(f"failed to update {label}")
    return new_text


def update_data_rs(
    path: Path, zig_version: str, pack_version: str, parts: list[tuple[str, str]]
) -> None:
    text = path.read_text(encoding="utf-8")
    text = _sub_once(
        r'^pub const ZIG_VERSION: &str = "[^"]+";$',
        f'pub const ZIG_VERSION: &str = "{zig_version}";',
        text,
        "ZIG_VERSION in data.rs",
        flags=re.M,
    )
    text = _sub_once(
        r'^pub const PACK_VERSION: &str = "[^"]+";$',
        f'pub const PACK_VERSION: &str = "{pack_version}";',
        text,
        "PACK_VERSION in data.rs",
        flags=re.M,
    )
    base_url = RELEASE_BASE_URL.format(pack_version=pack_version)
    text = _sub_once(
        r'^pub const BASE_URL: &str =\s*\n?\s*"[^"]+";$',
        f'pub const BASE_URL: &str =\n    "{base_url}";',
        text,
        "BASE_URL in data.rs",
        flags=re.M,
    )
    part_lines = ["pub const PARTS: &[(&str, &str)] = &["]
    for part, sha in parts:
        part_lines.append("    (")
        part_lines.append(f'        "{part}",')
        part_lines.append(f'        "{sha}",')
        part_lines.append("    ),")
    part_lines.append("];")
    text = _sub_once(
        r"^pub const PARTS: &\[\(&str, &str\)\] = &\[.*?\n\];$",
        "\n".join(part_lines),
        text,
        "PARTS in data.rs",
        flags=re.M | re.S,
    )
    path.write_text(text, encoding="utf-8")


def update_licenses(path: Path, zig_version: str) -> None:
    text = path.read_text(encoding="utf-8")
    text = _sub_once(
        r"(The following files come from zig )[^']+'s lib/ directory",
        rf"\g<1>{zig_version}'s lib/ directory",
        text,
        "zig version line in LICENSES",
    )
    text = _sub_once(
        r"\(https://ziglang\.org/download/[^/]+/\), unmodified:",
        f"(https://ziglang.org/download/{zig_version}/), unmodified:",
        text,
        "zig download URL in LICENSES",
    )
    path.write_text(text, encoding="utf-8")


def update_ci_yml(path: Path, zig_version: str, pack_version: str) -> None:
    if not path.is_file():
        return
    text = path.read_text(encoding="utf-8")
    if not re.search(r"^\s+ZIG_VERSION:\s+\S+$", text, re.M):
        return
    text = _sub_once(
        r"^(\s+ZIG_VERSION:\s+)\S+$",
        rf"\g<1>{zig_version}",
        text,
        "ZIG_VERSION in ci.yml",
        flags=re.M,
    )
    text = _sub_once(
        r"^(\s+PACK_VERSION:\s+)\S+$",
        rf'\g<1>"{pack_version}"',
        text,
        "PACK_VERSION in ci.yml",
        flags=re.M,
    )
    path.write_text(text, encoding="utf-8")


def apply_update(
    root: Path,
    status: dict,
    pack_dir: Path | None = None,
    force: bool = False,
) -> dict:
    if not status["update_available"] and not force:
        return {**status, "applied": False}

    version = status["latest_version"]
    pack_version = datetime.now(timezone.utc).strftime("%Y%m%d")
    zig_sha256 = status["shasum"]
    libcxx_sha256 = fetch_libcxx_zig_sha256(version)

    update_build_header_pack(
        root / "scripts/build-header-pack.py",
        version,
        zig_sha256,
        libcxx_sha256,
    )

    subprocess.run(
        [str(root / "scripts/update-data.sh"), version],
        cwd=root,
        check=True,
    )

    tmp_ctx = None
    if pack_dir is None:
        tmp_ctx = tempfile.TemporaryDirectory(prefix="cargo-portable-pack-")
        target_pack_dir = Path(tmp_ctx.name)
    else:
        target_pack_dir = pack_dir
        target_pack_dir.mkdir(parents=True, exist_ok=True)

    try:
        subprocess.run(
            [
                sys.executable,
                "-I",
                str(root / "scripts/build-header-pack.py"),
                "--zig-version",
                version,
                pack_version,
                str(target_pack_dir),
            ],
            cwd=root,
            check=True,
        )
        parts = parse_sha256sums(target_pack_dir / "SHA256SUMS", pack_version)
    finally:
        if tmp_ctx is not None:
            tmp_ctx.cleanup()

    update_data_rs(
        root / "crates/cross-sysroot/src/data.rs",
        version,
        pack_version,
        parts,
    )
    update_licenses(root / "crates/cross-sysroot/data/LICENSES", version)
    update_ci_yml(root / ".github/workflows/ci.yml", version, pack_version)

    return {
        **status,
        "applied": True,
        "pack_version": pack_version,
        "libcxx_zig_sha256": libcxx_sha256,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check or apply Zig header-pack updates.")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="Print update status JSON and exit 0.")
    mode.add_argument("--apply", action="store_true", help="Apply update when a newer release exists.")
    mode.add_argument("--self-test", action="store_true", help="Run embedded unit tests.")
    parser.add_argument("--index-file", type=Path, help="Local Zig index.json for offline use.")
    parser.add_argument("--pack-dir", type=Path, help="Directory to keep built header pack parts.")
    parser.add_argument("--force", action="store_true", help="Apply even if already on latest.")
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parent.parent,
        help="Repository root directory.",
    )
    args = parser.parse_args(argv)

    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(CheckZigUpdateTests)
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if result.wasSuccessful() else 1

    index = load_index(args.index_file)
    status = compute_status(args.root, index)
    if args.check:
        print(json.dumps(status, indent=2))
        return 0

    outcome = apply_update(args.root, status, pack_dir=args.pack_dir, force=args.force)
    print(json.dumps(outcome, indent=2))
    return 0


class CheckZigUpdateTests(unittest.TestCase):
    REPO_ROOT = Path(__file__).resolve().parent.parent

    def test_semver_sorting_skips_master_and_prereleases(self):
        index = {
            "master": {
                "x86_64-linux": {
                    "tarball": "https://ziglang.org/builds/zig-x86_64-linux-0.99.0-dev.1.tar.xz",
                    "shasum": "a" * 64,
                }
            },
            "0.17.2": {
                "x86_64-linux": {
                    "tarball": "https://ziglang.org/download/0.17.2/zig-x86_64-linux-0.17.2.tar.xz",
                    "shasum": "b" * 64,
                }
            },
            "0.17.10": {
                "x86_64-linux": {
                    "tarball": "https://ziglang.org/download/0.17.10/zig-x86_64-linux-0.17.10.tar.xz",
                    "shasum": "c" * 64,
                }
            },
            "0.18.0-rc.1": {
                "x86_64-linux": {
                    "tarball": "https://ziglang.org/download/0.18.0-rc.1/zig.tar.xz",
                    "shasum": "d" * 64,
                }
            },
            "0.18.0": {"aarch64-linux": {"tarball": "https://example/a", "shasum": "e" * 64}},
        }
        ver, url, sha = latest_stable_release(index)
        self.assertEqual(ver, "0.17.10")
        self.assertEqual(
            url, "https://ziglang.org/download/0.17.10/zig-x86_64-linux-0.17.10.tar.xz"
        )
        self.assertEqual(sha, "c" * 64)

    def test_compute_status_from_index_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            index_file = tmp_path / "index.json"
            index_file.write_text(
                json.dumps(
                    {
                        "master": {"x86_64-linux": {"tarball": "x", "shasum": "0" * 64}},
                        "0.18.0": {
                            "x86_64-linux": {
                                "tarball": "https://ziglang.org/download/0.18.0/zig-x86_64-linux-0.18.0.tar.xz",
                                "shasum": "1" * 64,
                            }
                        },
                    }
                ),
                encoding="utf-8",
            )
            status = compute_status(self.REPO_ROOT, load_index(index_file))
            self.assertEqual(status["latest_version"], "0.18.0")
            self.assertTrue(status["update_available"])

    def test_file_updates_on_temp_copy_and_idempotence(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            rel_files = [
                "scripts/build-header-pack.py",
                "crates/cross-sysroot/src/data.rs",
                "crates/cross-sysroot/data/LICENSES",
                ".github/workflows/ci.yml",
            ]
            for rel in rel_files:
                dst = tmp_root / rel
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(self.REPO_ROOT / rel, dst)

            new_ver = "0.18.0"
            new_pack = "20261219"
            zig_sha = "1" * 64
            libcxx_sha = "2" * 64
            parts = [
                ("linux", "a" * 64),
                ("darwin", "b" * 64),
                ("windows", "c" * 64),
                ("wasi", "d" * 64),
                ("freebsd", "e" * 64),
                ("netbsd", "f" * 64),
                ("openbsd", "0" * 64),
                ("libcxx", "9" * 64),
                ("libcxx18", "8" * 64),
                ("illumos", "7" * 64),
            ]

            for _ in range(2):
                update_build_header_pack(
                    tmp_root / "scripts/build-header-pack.py", new_ver, zig_sha, libcxx_sha
                )
                update_data_rs(
                    tmp_root / "crates/cross-sysroot/src/data.rs", new_ver, new_pack, parts
                )
                update_licenses(tmp_root / "crates/cross-sysroot/data/LICENSES", new_ver)
                update_ci_yml(tmp_root / ".github/workflows/ci.yml", new_ver, new_pack)

            # Verify build-header-pack.py UPSTREAM_SHA256 parses cleanly and has new_ver.
            bhp_text = (tmp_root / "scripts/build-header-pack.py").read_text(encoding="utf-8")
            tree = ast.parse(bhp_text)
            pins = next(
                ast.literal_eval(n.value)
                for n in tree.body
                if isinstance(n, ast.Assign)
                and any(isinstance(t, ast.Name) and t.id == "UPSTREAM_SHA256" for t in n.targets)
            )
            self.assertEqual(pins[new_ver], {"zig": zig_sha, "libcxx.zig": libcxx_sha})

            # Verify data.rs values and check-header-pack.sh sed compatibility.
            data_text = (tmp_root / "crates/cross-sysroot/src/data.rs").read_text(encoding="utf-8")
            self.assertIn(f'pub const ZIG_VERSION: &str = "{new_ver}";', data_text)
            self.assertIn(f'pub const PACK_VERSION: &str = "{new_pack}";', data_text)
            self.assertIn(
                f'"https://github.com/messense/cargo-portable/releases/download/data-{new_pack}";',
                data_text,
            )
            self.assertEqual(read_current_zig_version(tmp_root / "crates/cross-sysroot/src/data.rs"), new_ver)
            # Check exact sed extraction used by scripts/check-header-pack.sh.
            extracted = subprocess.check_output(
                [
                    "sh",
                    "-c",
                    'sed -n \'/^pub const PARTS/,/^];/s/^ *"\\([^"]*\\)",$/\\1/p\' "$1" | paste - -',
                    "sh",
                    str(tmp_root / "crates/cross-sysroot/src/data.rs"),
                ],
                text=True,
            ).splitlines()
            self.assertEqual(extracted, [f"{p}\t{s}" for p, s in parts])

            # Verify LICENSES and ci.yml.
            lic_text = (tmp_root / "crates/cross-sysroot/data/LICENSES").read_text(encoding="utf-8")
            self.assertIn(f"from zig {new_ver}'s lib/ directory", lic_text)
            self.assertIn(f"(https://ziglang.org/download/{new_ver}/), unmodified:", lic_text)

            ci_text = (tmp_root / ".github/workflows/ci.yml").read_text(encoding="utf-8")
            self.assertIn(f"  ZIG_VERSION: {new_ver}\n", ci_text)
            self.assertIn(f'  PACK_VERSION: "{new_pack}"\n', ci_text)

    def test_build_header_pack_mirror_urls_and_checksum_fallback(self):
        spec = importlib.util.spec_from_file_location(
            "build_header_pack", self.REPO_ROOT / "scripts/build-header-pack.py"
        )
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)

        urls = mod.zig_urls("0.17.1", " https://m1.example/zig/ , , https://m2.example/zig ")
        self.assertEqual(
            urls,
            [
                "https://m1.example/zig/zig-x86_64-linux-0.17.1.tar.xz?source=github-messense-cargo-portable",
                "https://m2.example/zig/zig-x86_64-linux-0.17.1.tar.xz?source=github-messense-cargo-portable",
                "https://ziglang.org/download/0.17.1/zig-x86_64-linux-0.17.1.tar.xz",
            ],
        )

        good_payload = b"valid-zig-tarball"
        good_sha = hashlib.sha256(good_payload).hexdigest()
        seen_paths = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen_paths.append(self.path)
                if self.path.startswith("/down/"):
                    self.send_response(503)
                    self.end_headers()
                elif self.path.startswith("/corrupt/"):
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b"tampered-bytes")
                elif self.path.startswith("/good/"):
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(good_payload)
                else:
                    self.send_response(404)
                    self.end_headers()

            def log_message(self, format, *args):
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            candidates = [
                f"http://127.0.0.1:{port}/down/zig.tar.xz?source=github-messense-cargo-portable",
                f"http://127.0.0.1:{port}/corrupt/zig.tar.xz?source=github-messense-cargo-portable",
                f"http://127.0.0.1:{port}/good/zig.tar.xz?source=github-messense-cargo-portable",
            ]
            got = mod.fetch_any(candidates, expected_sha256=good_sha)
            self.assertEqual(got, good_payload)
            self.assertEqual(
                seen_paths,
                [
                    "/down/zig.tar.xz?source=github-messense-cargo-portable",
                    "/corrupt/zig.tar.xz?source=github-messense-cargo-portable",
                    "/good/zig.tar.xz?source=github-messense-cargo-portable",
                ],
            )
            with self.assertRaises(SystemExit):
                mod.fetch_any(candidates[:2], expected_sha256=good_sha)
        finally:
            server.shutdown()
            server.server_close()

    def test_update_data_sh_mirror_fallback_and_sha256_verification(self):
        version = "0.99.0"
        members = {
            f"zig-x86_64-linux-{version}/lib/libc/glibc/abilists": b"glibc-abilists\n",
            f"zig-x86_64-linux-{version}/lib/libc/darwin/libSystem.tbd": b"darwin-tbd\n",
            f"zig-x86_64-linux-{version}/lib/libc/darwin/SDKSettings.json": b'{"Version":"15.0"}\n',
            f"zig-x86_64-linux-{version}/lib/libc/freebsd/abilists": b"freebsd-abilists\n",
            f"zig-x86_64-linux-{version}/lib/libc/netbsd/abilists": b"netbsd-abilists\n",
            f"zig-x86_64-linux-{version}/lib/libc/openbsd/abilists": b"openbsd-abilists\n",
        }
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w") as tf:
            for name, content in members.items():
                info = tarfile.TarInfo(name)
                info.size = len(content)
                tf.addfile(info, io.BytesIO(content))
        tarball = lzma.compress(raw.getvalue(), format=lzma.FORMAT_XZ)
        tarball_sha = hashlib.sha256(tarball).hexdigest()

        seen_paths = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen_paths.append(self.path)
                if self.path.startswith("/down/"):
                    self.send_response(503)
                    self.end_headers()
                elif self.path.startswith("/corrupt/"):
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b"bad-tarball-data")
                elif self.path.startswith("/good/"):
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(tarball)
                else:
                    self.send_response(404)
                    self.end_headers()

            def log_message(self, format, *args):
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory() as tmp:
                tmp_root = Path(tmp)
                (tmp_root / "scripts").mkdir()
                (tmp_root / "crates/cross-sysroot/data").mkdir(parents=True)
                shutil.copy2(
                    self.REPO_ROOT / "scripts/build-header-pack.py",
                    tmp_root / "scripts/build-header-pack.py",
                )
                shutil.copy2(
                    self.REPO_ROOT / "scripts/update-data.sh",
                    tmp_root / "scripts/update-data.sh",
                )
                update_build_header_pack(
                    tmp_root / "scripts/build-header-pack.py",
                    version,
                    tarball_sha,
                    "0" * 64,
                )
                env = os.environ.copy()
                env["ZIG_MIRRORS"] = (
                    f"http://127.0.0.1:{port}/down/,"
                    f" http://127.0.0.1:{port}/corrupt ,"
                    f"http://127.0.0.1:{port}/good"
                )
                subprocess.run(
                    ["sh", str(tmp_root / "scripts/update-data.sh"), version],
                    cwd=tmp_root,
                    env=env,
                    check=True,
                )
                data_dir = tmp_root / "crates/cross-sysroot/data"
                self.assertEqual((data_dir / "abilists").read_bytes(), b"glibc-abilists\n")
                self.assertEqual((data_dir / "libSystem.tbd").read_bytes(), b"darwin-tbd\n")
                self.assertEqual(
                    (data_dir / "SDKSettings.json").read_bytes(), b'{"Version":"15.0"}\n'
                )
                self.assertEqual((data_dir / "freebsd.abilists").read_bytes(), b"freebsd-abilists\n")
                self.assertEqual((data_dir / "netbsd.abilists").read_bytes(), b"netbsd-abilists\n")
                self.assertEqual((data_dir / "openbsd.abilists").read_bytes(), b"openbsd-abilists\n")
                expected_qs = f"zig-x86_64-linux-{version}.tar.xz?source=github-messense-cargo-portable"
                self.assertEqual(
                    seen_paths,
                    [f"/down/{expected_qs}", f"/corrupt/{expected_qs}", f"/good/{expected_qs}"],
                )
        finally:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    raise SystemExit(main())
