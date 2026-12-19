"""Exercise runtime filtering and auditing without downloading bindings."""

import gzip
import hashlib
from importlib import import_module
import io
import json
import lzma
from pathlib import Path
import sys
import signal
import subprocess
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import objc2_runtime as runtime

builder = import_module("build-objc2-stubs")
collector = import_module("observe-objc2-runtime")
consumers = import_module("collect-macos-imports")
facts_builder = import_module("build-objc2-facts")


class RuntimeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.original = builder.install_name("Example")
        self.alternate = self.original.replace("/Versions/A", "")

    def index(self, arch, symbols, *, release="11.0.1", build="test", path=None, aliases=None):
        image = {"exports": symbols, "reexports": [],
                 "forwards": {"_Unknown": ["/Unscanned", "_Unknown"]}}
        file = self.root / f"{release}-{arch}.json.gz"
        with gzip.open(file, "wt") as stream:
            json.dump({"version": release, "build": build, "arch": arch,
                       "aliases": aliases or {}, "images": {path or self.alternate: image}}, stream)
        return file

    def filtered(self, entries, indexes, forward=(), target="11.0"):
        stubs = {"Example": builder.stub("Example", entries)}
        builder.filter_stubs(stubs, stubs.keys(), indexes, builder.version(target), forward)
        return stubs["Example"].decode()

    def test_consumer_imports_keep_exact_path_and_slice(self):
        facts = {"15.8.4": {"Example": dict(path=self.original, common=["@View"],
                                            arm64=["_Arm"], x86_64=["_Intel"])}}
        allowed = consumers.observed(facts)
        client = dict(arch="arm64", minimum=[11, 0, 1], frameworks={
            self.original: ["_OBJC_CLASS_$_View", "_Arm", "_Intel", "_Unknown"],
            self.alternate: ["_Arm"],
        })
        self.assertEqual(consumers.evidence(client, allowed),
                         {self.original: ["_Arm", "_OBJC_CLASS_$_View"]})
        client["frameworks"][self.original] = []
        self.assertEqual(consumers.evidence(client, allowed), {self.original: []})

    def test_report_limit_does_not_truncate_bundle(self):
        (self.root / "client").write_bytes(b"")
        corpus = self.root / "corpus"
        corpus.write_text(f"{hashlib.sha256(b'').hexdigest()} https://example.com/client\n")
        args = SimpleNamespace(directory=self.root, output=self.root / "report.xz", download=False,
                               collector="collector", deployment_target=(11, 0, 0), bundle=self.root)
        path = runtime.install_name("Metal")
        clients = [dict(arch=a, minimum=[11, 0, patch], frameworks={path: ["_MTLCopyAllDevices"]})
                   for patch, a in enumerate(("arm64", "x86_64"))]
        with patch.object(consumers, "CORPUS", corpus), patch("subprocess.check_output", return_value=json.dumps(clients)):
            consumers.collect(args)
        report = json.loads(lzma.decompress(args.output.read_bytes()))
        self.assertEqual([c["arch"] for c in report["sources"][0]["slices"]], ["arm64"])
        releases = json.loads(lzma.decompress((self.root / "macos-consumers.json.xz").read_bytes()))
        self.assertNotIn("Metal", releases["11.0"])
        self.assertIn("_MTLCopyAllDevices", releases["11.0.1"]["Metal"]["common"])

    def test_declared_minimum_overrides_early_import(self):
        path = runtime.install_name("CoreAudio")
        symbol = "_AudioHardwareDestroyProcessTap"
        clients = [dict(arch="arm64", minimum=[11, 0, 0], frameworks={path: [symbol]})]
        curated = {"CoreAudio": (runtime.DATA / "CoreAudio.tbd").read_text()}
        releases = consumers.snapshots(clients, {"CoreAudio": {"path": path}}, curated)
        self.assertNotIn(symbol, json.dumps(releases["11.0"]))
        self.assertIn(symbol, releases["14.2"]["CoreAudio"]["common"])

    def test_shipped_snapshots(self):
        data = runtime.DATA
        live = json.loads(lzma.decompress(consumers.FACTS.read_bytes()))
        older = json.loads(lzma.decompress((data / "macos-consumers.json.xz").read_bytes()))
        index = json.loads((data / "macos-consumers.json").read_text())
        profiles = json.loads((data / "objc2-profiles.json").read_text())
        self.assertEqual(live.keys(), profiles.keys())
        self.assertEqual(older.keys(), index.keys())
        self.assertLess(max(map(runtime.version, older)), min(map(runtime.version, live)))
        for release, snapshot in live.items():
            self.assertEqual(profiles[release]["generator_sha256"], facts_builder.generator_hash())
            self.assertEqual(profiles[release]["snapshot_sha256"], runtime.snapshot_hash(snapshot))
        manifest = consumers.provenance()
        for release, snapshot in older.items():
            self.assertEqual(index[release], dict(frameworks=len(snapshot),
                                                  snapshot_sha256=runtime.snapshot_hash(snapshot), **manifest))
        for name, additions in runtime.ADDITIONS.items():
            baseline = runtime.exports((data / f"{name}.tbd").read_text())
            for symbols in baseline.values():
                self.assertTrue(symbols.isdisjoint(additions))
        previous = set()
        for release, frameworks in sorted((older | live).items(), key=lambda item: runtime.version(item[0])):
            current = set()
            for name, framework in frameworks.items():
                common, arm, intel = (set(framework[k]) for k in ("common", "arm64", "x86_64"))
                self.assertFalse((common & (arm | intel)) | (arm & intel), (release, name))
                for symbol, floor in runtime.ADDITIONS.get(name, {}).items():
                    self.assertEqual(symbol in common, runtime.version(release) >= runtime.version(floor))
                    self.assertNotIn(symbol, arm | intel)
                for arch, extra in (("arm64", arm), ("x86_64", intel)):
                    current.add((name, framework["path"], arch, ""))
                    current.update((name, framework["path"], arch, ref)
                                   for entry in common | extra for ref in runtime.references(entry))
            self.assertFalse(previous - current, release)
            previous = current

    def test_consumer_snapshots_require_both_loads_but_keep_slice_specific_symbols(self):
        clients = [
            dict(arch="arm64", minimum=[11, 0, 0], frameworks={self.original: ["_OBJC_CLASS_$_View"]}),
            dict(arch="x86_64", minimum=[11, 3, 0], frameworks={self.original: []}),
            dict(arch="x86_64", minimum=[12, 0, 0], frameworks={self.original: ["_Intel"]}),
        ]
        snapshots = consumers.snapshots(clients, {"Example": {"path": self.original}}, {})
        self.assertNotIn("Example", snapshots["11.0"])
        self.assertEqual(snapshots["11.3"]["Example"], dict(
            path=self.original, common=[], arm64=["_OBJC_CLASS_$_View"], x86_64=[]))
        self.assertEqual(snapshots["12.0"]["Example"]["x86_64"], ["_Intel"])

    def test_distribution_requires_positive_live_evidence(self):
        build = facts_builder.build
        overlay = self.root / "input.tar.xz"
        name = "AVFAudio"
        default = builder.install_name(name)
        old = runtime.historical_path(name)
        symbols = ["@Class", "_Arm", "_Gone", "_Unknown"]
        builder.write_archive(overlay, {
            f"System/Library/Frameworks/{name}.framework/{name}.tbd": builder.stub(name, set(symbols)),
        })
        digest = runtime.candidate_hash([(p, s) for p in (default, old) for s in symbols])

        def profile(v, arch, states, build="same"):
            file = self.root / f"{v}-{arch}-{build}.gz"
            file.write_bytes(gzip.compress(json.dumps(dict(schema=1, version=v, arch=arch,
                build=build, candidates=digest, states=states)).encode()))
            return file

        arm = profile("12.0.1", "arm64", "????++++")
        intel = profile("12.0.1", "x86_64", "????+-++")
        for inputs, message in [([self.index("arm64e", ["_Arm"])], "live"),
                                ([arm], "both architectures"), ([arm, arm], "duplicate"),
                                ([arm, profile("12.0.1", "x86_64", "++++++++", "other")], "different builds")]:
            with self.subTest(message=message), self.assertRaisesRegex(SystemExit, message):
                build(overlay, inputs, self.root)
        # The newer default path resolves all names, but clients of the old path
        # can only use names still observed there, separately for each slice.
        newer = [profile("13.0", a, "++++++-?") for a in ("arm64", "x86_64")]
        build(overlay, [arm, intel, *newer], self.root)
        facts = self.root / "objc2-facts.json.xz"
        raw = facts.read_bytes()
        data = json.loads(lzma.decompress(raw))
        self.assertEqual(data["12.0.1"][name], dict(path=old, common=["@Class"], arm64=["_Arm"], x86_64=[]))
        self.assertEqual(data["13.0"][name]["common"], symbols)
        build(overlay, [*newer, intel, arm], self.root)
        self.assertEqual(facts.read_bytes(), raw)

    def test_runtime_filtering(self):
        entries = {"_Arm", "_Intel", "_Unknown", "@Thing"}
        arm = self.index("arm64e", ["_Arm", "_OBJC_CLASS_$_Thing"])
        intel = self.index("x86_64", ["_Intel", "_OBJC_CLASS_$_Thing", "_OBJC_METACLASS_$_Thing"])
        partial = self.filtered(entries, [arm])
        self.assertIn(self.original, partial)
        self.assertEqual(runtime.exports(partial)["x86_64"], entries)
        both = self.filtered(entries, [arm, intel])
        self.assertIn(self.alternate, both)
        self.assertEqual(runtime.exports(both), {
            "arm64": {"_Arm", "_Unknown"}, "x86_64": {"_Intel", "_Unknown", "@Thing"},
        })
        haswell = self.index("x86_64h", ["_Intel"])
        all_caches = self.filtered(entries, [arm, intel, haswell])
        self.assertEqual(all_caches, self.filtered(entries, [haswell, intel, arm]))
        self.assertNotIn("@Thing", runtime.exports(all_caches)["x86_64"])
        with self.assertRaisesRegex(SystemExit, "duplicate runtime"):
            self.filtered(entries, [arm, arm])
        with self.assertRaisesRegex(SystemExit, "deployment target"):
            self.filtered(entries, [arm], target="11.1")
        with self.assertRaisesRegex(SystemExit, "conflicting runtime"):
            self.filtered(entries, [arm, self.index("x86_64", [], path=self.original)])
        with self.assertRaisesRegex(SystemExit, "same macOS build"):
            self.filtered(entries, [arm, self.index("x86_64", [], build="other")])

    def test_forward_runtime_uses_target_install_name(self):
        entries = {"_Kept", "@Thing", "_TargetMissing"}
        refs = ["_Kept", "_OBJC_CLASS_$_Thing", "_OBJC_METACLASS_$_Thing"]
        arm = self.index("arm64e", refs)
        intel = self.index("x86_64", refs)
        aliases = {self.alternate: self.original}
        moved = self.index("arm64e", refs[:-1], release="12.0", path=self.original, aliases=aliases)
        restored = self.index("arm64e", refs + ["_TargetMissing"], release="13.0",
                              path=self.original, aliases=aliases)
        unknown = self.index("x86_64h", [], release="12.0", path=self.original)
        result = self.filtered(entries, [arm, intel], [moved, restored, unknown])
        self.assertIn(self.alternate, result)
        self.assertEqual(runtime.exports(result), {"arm64": {"_Kept"}, "x86_64": {"_Kept", "@Thing"}})
        self.assertEqual(result, self.filtered(entries, [arm, intel], [unknown, restored, moved]))
        with self.assertRaisesRegex(SystemExit, "newer"):
            self.filtered(entries, [arm], [arm])
        with self.assertRaisesRegex(SystemExit, "matching target architecture"):
            self.filtered(entries, [arm], [unknown])
        with self.assertRaisesRegex(SystemExit, "duplicate forward"):
            self.filtered(entries, [arm], [moved, moved])

    def test_profile_filtering(self):
        entries = {"@Thing", "_LaterRemoved", "_Unknown"}
        candidates = runtime.candidate_hash([(self.original, e) for e in sorted(entries)])

        def profile(release, states):
            file = self.root / f"{release}.observed.gz"
            with gzip.open(file, "wt") as stream:
                json.dump(dict(version=release, build="test", arch="arm64",
                               candidates=candidates, states=states), stream)
            return file

        target = profile("11.0.1", "-+?")
        newer = profile("12.0", "+-?")
        result = self.filtered(entries, [target], [newer])
        self.assertEqual(runtime.exports(result), {"arm64": {"_Unknown"}, "x86_64": entries})
        with self.assertRaisesRegex(SystemExit, "different overlay candidates"):
            self.filtered(entries | {"_Added"}, [target])

        # The newer profile tested the default path, not the historical one.
        indexes = [self.index(a, ["_LaterRemoved"]) for a in ("arm64e", "x86_64")]
        historical = self.filtered(entries, indexes, [newer])
        self.assertIn(self.alternate, historical)
        self.assertIn("_LaterRemoved", runtime.exports(historical)["arm64"])

    def test_observed_historical_install_name(self):
        name = "AVFAudio"
        original = builder.install_name(name)
        historical = "/System/Library/Frameworks/AVFoundation.framework/Versions/A/Frameworks/AVFAudio.framework/Versions/A/AVFAudio"
        digest = runtime.candidate_hash([(original, "_Sound"), (historical, "_Sound")])

        def profile(arch, release, states):
            file = self.root / f"{release}-{arch}.gz"
            with gzip.open(file, "wt") as stream:
                json.dump(dict(schema=1, version=release, build="test", arch=arch,
                               translated=arch == "x86_64", candidates=digest, states=states), stream)
            return file

        targets = [profile(a, "11.0", "?+") for a in ("arm64", "x86_64")]
        forward = [profile("arm64", "12.0", "+-"), profile("x86_64", "12.0", "-+")]
        stubs = {name: builder.stub(name, {"_Sound"})}
        _, manifest = builder.filter_stubs(stubs, {name}, targets, (11, 0, 0), forward)
        self.assertEqual(manifest["architectures"], ["arm64", "x86_64"])
        for record in manifest["runtimes"]:
            self.assertEqual(record["translated"], record["arch"] == "x86_64")
        self.assertIn(historical, stubs[name].decode())
        self.assertEqual(runtime.exports(stubs[name].decode()), {"arm64": set(), "x86_64": {"_Sound"}})

    def test_observations(self):
        overlay = self.root / "overlay.tar.xz"
        data = builder.stub("Example", {"@Thing", "__Symbol"})
        with tarfile.open(overlay, "w:xz") as archive:
            info = tarfile.TarInfo("System/Library/Frameworks/Example.framework/Example.tbd")
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        plan = json.loads(gzip.decompress(collector.probe_plan(sorted(runtime.frameworks(overlay)))))
        self.assertEqual(plan["arm64"], [[self.original, ["@Thing", "__Symbol"]]])
        profile = dict(version="11.0.1", build="test", arch="arm64", states="-+",
                       candidates=runtime.candidate_hash([(self.original, "@Thing"), (self.original, "__Symbol")]))
        index = runtime.read_index(self.index("arm64e", ["__Symbol"]))
        rows = list(runtime.compare(index, overlay, profile))
        self.assertEqual([(r[8], r[10]) for r in rows], [("unknown", "absent"), ("unknown", "present")])
        for change in [dict(build="other"), dict(arch="x86_64"), dict(candidates="stale"),
                       dict(states="+"), dict(states="!+")]:
            with self.subTest(change=change), self.assertRaises(SystemExit):
                list(runtime.compare(index, overlay, profile | change))

    def test_tart_collection(self):
        overlay = self.root / "overlay.tar.xz"
        builder.write_archive(overlay, {
            "System/Library/Frameworks/Example.framework/Example.tbd": builder.stub("Example", {"_A", "_B"}),
        })
        digest = runtime.candidate_hash([(self.original, "_A"), (self.original, "_B")])

        def reply(**change):
            data = io.BytesIO()
            with tarfile.open(fileobj=data, mode="w") as archive:
                for arch in ("arm64", "x86_64"):
                    profile = dict(schema=1, version="12.0.1", build="21A559", arch=arch,
                                   translated=arch == "x86_64", states="+?", candidates=digest)
                    if arch == "x86_64":
                        profile.update(change)
                    raw = gzip.compress(json.dumps(profile).encode())
                    member = tarfile.TarInfo(f"{arch}.gz")
                    member.size = len(raw)
                    archive.addfile(member, io.BytesIO(raw))
            return data.getvalue()

        argv = ["observe", "collect", str(overlay), str(self.root), __file__, "probe", "12"]
        with patch("sys.argv", argv), patch("subprocess.Popen") as boot, patch("subprocess.check_output") as run:
            vm = boot.return_value.__enter__.return_value
            vm.poll.return_value = None
            for change in [dict(build="other"), dict(translated=False), dict(candidates="stale"), dict(states="??")]:
                run.side_effect = ["192.0.2.1", reply(**change)]
                with self.subTest(change=change), self.assertRaises(SystemExit):
                    collector.main()
                self.assertFalse((self.root / "12").exists())
            vm.reset_mock()
            run.side_effect = ["192.0.2.1", subprocess.CalledProcessError(1, "ssh")]
            with self.assertRaises(subprocess.CalledProcessError):
                collector.main()
            vm.send_signal.assert_called_once_with(signal.SIGINT)
            run.side_effect = ["192.0.2.1", reply()]
            collector.main()
            boot.assert_called_with(["tart", "run", "--no-graphics", "objc2-21A559"])
            for arch in ("arm64", "x86_64"):
                with gzip.open(self.root / "12" / f"{arch}.observed.gz") as stream:
                    self.assertEqual(json.load(stream)["arch"], arch)
            with self.assertRaisesRegex(SystemExit, "overwrite"):
                collector.main()

    def test_runtime_paths_and_forwarded_classes(self):
        compare = runtime.compare
        data = builder.stub("Example", {"@Thing", "_Alias", "_Missing"})
        index = {
            "version": "11.0.1", "build": "test", "arch": "arm64e",
            "aliases": {"/Alias": "/Library"},
            "images": {
                self.original: {"exports": [], "reexports": ["/Alias"],
                                "forwards": {"_Alias": ["/Library", "_Actual"]}},
                "/Library": {"exports": ["_Actual", "_OBJC_CLASS_$_Thing"],
                             "reexports": [self.original], "forwards": {}},
            },
        }
        overlay = self.root / "overlay.tar.xz"
        with tarfile.open(overlay, "w:xz") as archive:
            info = tarfile.TarInfo("System/Library/Frameworks/Example.framework/Example.tbd")
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        rows = {row[4]: row[7:] for row in compare(index, overlay)}
        self.assertEqual(rows["@Thing"], ["matched", "absent", "_OBJC_METACLASS_$_Thing"])
        self.assertEqual(rows["_Alias"], ["matched", "present", ""])
        self.assertEqual(rows["_Missing"], ["matched", "absent", "_Missing"])
        del index["images"]["/Library"]
        self.assertTrue(all(row[8] == "unknown" for row in compare(index, overlay)))
        index["images"][self.alternate] = index["images"].pop(self.original)
        self.assertTrue(all(row[6:8] == [self.alternate, "alternate"] for row in compare(index, overlay)))


if __name__ == "__main__":
    unittest.main()
