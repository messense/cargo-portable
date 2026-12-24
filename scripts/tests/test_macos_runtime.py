"""Exercise stub parsing, runtime checks and probe profiles without a Mac."""

import gzip
import hashlib
import io
import json
import sys
import tarfile
import tempfile
import unittest
from importlib import import_module
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
runtime = import_module("macos-runtime")

FRAMEWORK = "/System/Library/Frameworks/Example.framework/Versions/A/Example"
UMBRELLA = "/usr/lib/libExample.B.dylib"
PART = "/usr/lib/system/libexample_c.dylib"
# Mixes the curated layout with the Open SDK's padded keys and Zig's multi-document libSystem.
TBD = f"""--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos, x86_64-maccatalyst, arm64e-macos,
                   arm64e-maccatalyst ]
install-name:    '{UMBRELLA}'
reexported-libraries:
  - targets:         [ x86_64-macos, arm64e-macos ]
    libraries:       [ '{PART}' ]
exports:
  - targets:         [ x86_64-macos, x86_64-maccatalyst, arm64e-macos ]
    symbols:         [ _both, '$ld$previous$/old$$1$10.0$11.0$_both$',
                       _wrapped ]
  - targets:         [ x86_64-maccatalyst ]
    symbols:         [ _catalyst_only ]
reexports:
  - targets:         [ x86_64-macos ]
    symbols:         [ _memcpy ]
--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos, arm64e-macos ]
install-name:    '{PART}'
parent-umbrella:
  - targets:         [ x86_64-macos, arm64e-macos ]
    umbrella:        Example
exports:
  - targets:         [ arm64e-macos ]
    weak-symbols:    [ _arm_weak ]
...
"""
CURATED = f"""--- !tapi-tbd
tbd-version: 4
targets: [ x86_64-macos, arm64-macos ]
install-name: '{FRAMEWORK}'
exports:
  - targets: [ x86_64-macos, arm64-macos ]
    symbols: [ _ExampleCreate,
               _ExampleRelease ]
    objc-classes: [ EXView, EXWindow ]
  - targets: [ arm64-macos ]
    symbols: [ _ExampleArmOnly ]
...
"""


class StubTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = Path(tmp.name)
        (self.dir / "libExample.tbd").write_text(TBD)
        (self.dir / "Example.tbd").write_text(CURATED)

    def test_parses_exports_reexports_and_macos_targets_only(self):
        entries = runtime.stubs(self.dir)
        self.assertEqual(list(entries), [FRAMEWORK, UMBRELLA, PART])
        self.assertEqual(entries[UMBRELLA], {
            "arm64": {"_both", "_wrapped"},
            "x86_64": {"_both", "_wrapped", "_memcpy"},
        })
        self.assertEqual(entries[PART], {"arm64": {"_arm_weak"}, "x86_64": set()})
        self.assertEqual(entries[FRAMEWORK]["arm64"], {
            "_ExampleCreate", "_ExampleRelease", "_ExampleArmOnly", "@EXView", "@EXWindow"})
        self.assertNotIn("_ExampleArmOnly", entries[FRAMEWORK]["x86_64"])

    def test_merges_gated_declarations_by_framework_or_install_name(self):
        (self.dir / "macos-additions.json").write_text(json.dumps({
            "Example": {"_ExampleNew": "14.2"},
            "/usr/lib/libNew.dylib": {"_new": "13.0"},
        }))
        entries = runtime.stubs(self.dir)
        self.assertIn("_ExampleNew", entries[FRAMEWORK]["x86_64"])
        self.assertEqual(entries["/usr/lib/libNew.dylib"]["arm64"], {"_new"})
        (self.dir / "macos-additions.json").write_text('{"Missing": {"_x": "12.0"}}')
        with self.assertRaises(SystemExit):
            runtime.stubs(self.dir)

    def test_plan_order_matches_profile_hash(self):
        # The Rust probe hashes (path, entry) pairs in plan order.
        entries = runtime.stubs(self.dir)
        plan = json.loads(gzip.decompress(runtime.probe_plan(entries)))
        for arch in runtime.ARCHES:
            pairs = [[path, entry] for path, group in plan[arch] for entry in group]
            digest = hashlib.sha256(json.dumps(pairs, separators=(",", ":")).encode()).hexdigest()
            self.assertEqual(digest, runtime.candidate_hash(runtime.candidates(entries, arch)))
        self.assertNotIn(PART, [path for path, _ in plan["x86_64"]])


class RuntimeTests(unittest.TestCase):
    def setUp(self):
        self.entries = {
            FRAMEWORK: {"arm64": {"_ExampleCreate", "@EXView", "@EXWindow"}, "x86_64": set()},
            UMBRELLA: {"arm64": {"_forwarded", "_missing", "_unscanned"}, "x86_64": set()},
        }
        self.index = {
            "version": "13.0", "build": "22A380", "arch": "arm64e",
            "aliases": {"/System/Library/Frameworks/Example.framework/Example": FRAMEWORK},
            "images": {
                FRAMEWORK: {"exports": {"_ExampleCreate", "_OBJC_CLASS_$_EXView",
                                        "_OBJC_METACLASS_$_EXView", "_OBJC_CLASS_$_EXWindow"},
                            "reexports": [], "forwards": {}},
                UMBRELLA: {"exports": set(), "reexports": [PART, "/usr/lib/libUnscanned.dylib"],
                           "forwards": {}},
                PART: {"exports": {"_impl"}, "reexports": [UMBRELLA],
                       "forwards": {"_forwarded": [PART, "_impl"]}},
            },
        }

    def profile(self, states, **overrides):
        pairs = runtime.candidates(self.entries, "arm64")
        profile = {"schema": 1, "version": "13.0", "build": "22A380", "arch": "arm64",
                   "translated": False, "candidates": runtime.candidate_hash(pairs),
                   "states": states}
        return profile | overrides

    def test_resolution_follows_aliases_reexports_and_forwards(self):
        resolve = runtime.resolve
        self.assertEqual(resolve(self.index, "/System/Library/Frameworks/Example.framework/Example",
                                 "_ExampleCreate"), "present")
        self.assertEqual(resolve(self.index, UMBRELLA, "_forwarded"), "present")
        # A re-export cycle ends, and an unscanned dependency leaves the result open.
        self.assertEqual(resolve(self.index, UMBRELLA, "_missing"), "unknown")
        del self.index["images"][UMBRELLA]["reexports"][1]
        self.assertEqual(resolve(self.index, UMBRELLA, "_missing"), "absent")
        self.assertEqual(resolve(self.index, "/usr/lib/libNone.dylib", "_x"), "unknown")

    def test_classes_need_their_metaclass(self):
        self.assertEqual(runtime.check_entry(self.index, FRAMEWORK, "@EXView"), ("present", ""))
        self.assertEqual(runtime.check_entry(self.index, FRAMEWORK, "@EXWindow"),
                         ("absent", "_OBJC_METACLASS_$_EXWindow"))

    def test_compare_with_observations(self):
        rows = list(runtime.compare(self.index, self.entries, self.profile("+-+++-")))
        self.assertEqual([(r[4], r[5], r[7]) for r in rows], [
            ("@EXView", "present", "present"),
            ("@EXWindow", "absent", "absent"),
            ("_ExampleCreate", "present", "present"),
            ("_forwarded", "present", "present"),
            ("_missing", "unknown", "present"),
            ("_unscanned", "unknown", "absent"),
        ])
        for bad in (self.profile("+-+++"), self.profile("+-++x-"),
                    self.profile("+-+++-", candidates="0" * 64), self.profile("+-+++-", schema=0)):
            with self.assertRaises(SystemExit):
                list(runtime.compare(self.index, self.entries, bad))
        with self.assertRaises(SystemExit):
            list(runtime.compare(self.index, self.entries, self.profile("+-+++-", build="22A400")))

    def test_guest_profiles_check_rosetta(self):
        self.entries[FRAMEWORK]["x86_64"] = {"_ExampleCreate"}
        x86 = self.profile("+", arch="x86_64", translated=True,
                           candidates=runtime.candidate_hash([(FRAMEWORK, "_ExampleCreate")]))

        def archive(x86_profile):
            data = io.BytesIO()
            with tarfile.open(fileobj=data, mode="w") as tar:
                for name, profile in [("arm64.gz", self.profile("++++++")), ("x86_64.gz", x86_profile)]:
                    raw = gzip.compress(json.dumps(profile).encode())
                    info = tarfile.TarInfo(name)
                    info.size = len(raw)
                    tar.addfile(info, io.BytesIO(raw))
            return data.getvalue()

        result = runtime.guest_profiles(archive(x86), self.entries, "13.0", "22A380")
        self.assertEqual(sorted(result), ["arm64", "x86_64"])
        with self.assertRaises(SystemExit):
            runtime.guest_profiles(archive(x86 | {"translated": False}), self.entries, "13.0", "22A380")


if __name__ == "__main__":
    unittest.main()
