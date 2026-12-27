"""Offline safeguards for the opt-in standalone corpus."""

from importlib import import_module
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
runner = import_module("check-standalone")


class StandaloneTests(unittest.TestCase):
    def test_bad_digest_stops_before_extraction(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            archive = root / "download"
            archive.write_bytes(b"wrong content")
            with patch.dict(runner.PINS, {"test": (archive.as_uri(), "0" * 64)}):
                with self.assertRaisesRegex(SystemExit, "has sha256"):
                    runner.unpack(root, "test")
            self.assertFalse((root / "test").exists())

    @patch("subprocess.check_output")
    @patch("subprocess.run")
    def test_failed_audit_prevents_execution(self, audit, qemu):
        audit.side_effect = subprocess.CalledProcessError(1, "audit")
        with self.assertRaises(subprocess.CalledProcessError):
            runner.smoke("portable", Path("build"), "example", "ok")
        audit.assert_called_once_with(
            ["portable", "audit", "--target", "aarch64-unknown-linux-gnu.2.17", Path("build/example")],
            check=True,
        )
        qemu.assert_not_called()

    @patch("subprocess.run")
    @patch("subprocess.check_output", return_value="not ok\n")
    def test_wrong_output_fails_even_on_success(self, qemu, audit):
        with self.assertRaisesRegex(SystemExit, "expected line"):
            runner.smoke("portable", Path("build"), "example", "ok")
