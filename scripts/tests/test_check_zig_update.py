"""Exercise Zig release checks, pin updates and mirror fallback offline."""

import ast
import hashlib
import http.server
from importlib import import_module
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import sources

update = import_module("check-zig-update")


class CheckZigUpdateTests(unittest.TestCase):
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
        ver, url, sha = update.latest_stable_release(index)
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
            data_rs = tmp_path / "crates/cross-sysroot/src/data.rs"
            data_rs.parent.mkdir(parents=True)
            shutil.copy2(sources.DATA_RS, data_rs)
            for current, available in [("0.17.10", True), ("0.18.0", False), ("0.18.1", False)]:
                sources.update_data_rs(data_rs, current, "20261219", [("linux", "a" * 64)])
                status = update.compute_status(tmp_path, update.load_index(index_file))
                self.assertEqual(status["current_version"], current)
                self.assertEqual(status["latest_version"], "0.18.0")
                self.assertEqual(status["update_available"], available)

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
                shutil.copy2(sources.ROOT / rel, dst)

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
                update.update_build_header_pack(
                    tmp_root / "scripts/build-header-pack.py", new_ver, zig_sha, "3" * 64, libcxx_sha
                )
                sources.update_data_rs(
                    tmp_root / "crates/cross-sysroot/src/data.rs", new_ver, new_pack, parts
                )
                update.update_licenses(tmp_root / "crates/cross-sysroot/data/LICENSES", new_ver)
                update.update_ci_yml(tmp_root / ".github/workflows/ci.yml", new_ver)

            # Verify build-header-pack.py UPSTREAM_SHA256 parses cleanly and has new_ver.
            bhp_text = (tmp_root / "scripts/build-header-pack.py").read_text(encoding="utf-8")
            tree = ast.parse(bhp_text)
            pins = next(
                ast.literal_eval(n.value)
                for n in tree.body
                if isinstance(n, ast.Assign)
                and any(isinstance(t, ast.Name) and t.id == "UPSTREAM_SHA256" for t in n.targets)
            )
            self.assertEqual(pins[new_ver], {"zig": zig_sha, "src": "3" * 64, "libcxx.zig": libcxx_sha})

            # Verify data.rs values and check-header-pack.sh sed compatibility.
            data_text = (tmp_root / "crates/cross-sysroot/src/data.rs").read_text(encoding="utf-8")
            self.assertIn(f'pub const ZIG_VERSION: &str = "{new_ver}";', data_text)
            self.assertIn(f'pub const PACK_VERSION: &str = "{new_pack}";', data_text)
            self.assertIn(
                f'"https://github.com/messense/cargo-portable/releases/download/data-{new_pack}";',
                data_text,
            )
            self.assertEqual(
                sources.read_data_rs(tmp_root / "crates/cross-sysroot/src/data.rs"), (new_ver, new_pack, dict(parts))
            )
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

    def test_fetch_falls_back_past_bad_mirrors(self):
        urls = sources.zig_urls("0.17.1", " https://m1.example/zig/ , , https://m2.example/zig ")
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
                elif self.path.startswith("/truncated/"):
                    self.send_response(200)
                    self.send_header("Content-Length", str(len(good_payload)))
                    self.end_headers()
                    self.wfile.write(good_payload[:5])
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
                f"http://127.0.0.1:{port}/truncated/zig.tar.xz?source=github-messense-cargo-portable",
                f"http://127.0.0.1:{port}/good/zig.tar.xz?source=github-messense-cargo-portable",
            ]
            got = sources.fetch_any(candidates, expected_sha256=good_sha)
            self.assertEqual(got, good_payload)
            self.assertEqual(
                seen_paths,
                [
                    "/down/zig.tar.xz?source=github-messense-cargo-portable",
                    "/corrupt/zig.tar.xz?source=github-messense-cargo-portable",
                    "/truncated/zig.tar.xz?source=github-messense-cargo-portable",
                    "/good/zig.tar.xz?source=github-messense-cargo-portable",
                ],
            )
            with self.assertRaises(SystemExit):
                sources.fetch_any(candidates[:3], expected_sha256=good_sha)
        finally:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    unittest.main()
