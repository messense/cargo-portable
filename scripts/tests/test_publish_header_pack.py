"""Exercise header pack retries without writing to GitHub."""

import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

publish = runpy.run_path(str(Path(__file__).resolve().parents[1] / "publish-header-pack.py"))["publish"]


@patch.dict(os.environ, GITHUB_SHA="source")
@patch("subprocess.run")
@patch("subprocess.check_output")
class PublishTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.pack = Path(tmp.name)
        self.parts = [self.pack / name for name in ("a.tar.xz", "b.tar.xz")]
        self.sums = self.pack / "SHA256SUMS"
        for part in self.parts:
            part.write_bytes(part.name.encode())
        self.sums.write_text("".join(
            f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in self.parts
        ))
        self.assets = [
            {"name": p.name, "digest": "sha256:" + hashlib.sha256(p.read_bytes()).hexdigest()}
            for p in [self.sums, *self.parts]
        ]

    def release(self, assets, draft=False):
        return json.dumps([[dict(tag_name="data-1", assets=assets, draft=draft, target_commitish="source")]])

    def test_identical_retry_is_read_only(self, api, write):
        api.return_value = self.release(self.assets)
        publish("1", self.pack)
        write.assert_not_called()

    def test_conflict_aborts_before_filling_gaps(self, api, write):
        for name in ["SHA256SUMS", "b.tar.xz", "unexpected"]:
            with self.subTest(name=name):
                api.return_value = self.release([self.assets[1], {"name": name, "digest": "sha256:bad"}])
                with self.assertRaisesRegex(SystemExit, "bump PACK_VERSION"):
                    publish("1", self.pack)
                write.assert_not_called()

    def test_dated_release_keeps_zig_version_in_notes(self, api, write):
        api.return_value = "[[]]"
        publish("20261219", self.pack)
        create = write.call_args_list[0].args[0]
        self.assertIn("data-20261219", create)
        self.assertIn("Header pack 20261219", create)
        self.assertRegex(create[create.index("--notes") + 1], r"libc\+\+ from Zig \d+\.\d+\.\d+,")

    def test_failed_upload_leaves_draft_and_retry_only_adds_missing_part(self, api, write):
        api.side_effect = ["[[]]", "[[]]", self.release(self.assets[:2], draft=True)]
        write.side_effect = [None, subprocess.CalledProcessError(1, "upload")]
        with self.assertRaises(subprocess.CalledProcessError):
            publish("1", self.pack)
        create, upload = write.call_args_list
        self.assertIn("--draft", create.args[0])
        self.assertIn(self.sums, create.args[0])
        self.assertEqual(upload, call(["gh", "release", "upload", "data-1", *self.parts], check=True))

        write.reset_mock(side_effect=True)
        publish("1", self.pack)
        self.assertEqual(write.call_args_list, [
            call(["gh", "release", "upload", "data-1", self.parts[1]], check=True),
            call(["gh", "release", "edit", "data-1", "--draft=false", "--latest=false"], check=True),
        ])

    def test_lookup_error_is_not_a_new_release(self, api, write):
        api.side_effect = subprocess.CalledProcessError(1, "api")
        with self.assertRaises(subprocess.CalledProcessError):
            publish("1", self.pack)
        write.assert_not_called()


if __name__ == "__main__":
    unittest.main()
