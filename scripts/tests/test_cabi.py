"""Check the CABI wire contract shared with cross-sysroot's Rust tests."""

from contextlib import redirect_stdout
from dataclasses import replace
from io import StringIO
import runpy
import sys
import unittest
from unittest.mock import patch
import zlib
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS))
from cabi.codec import Export, encode, leb
from cabi.glibc_comparison import binding_note
from cabi.gnu import symbols

FIXTURE = SCRIPTS.parent / 'crates/cross-sysroot/src/cabi/tests/snapshot.cabi'
OLD, NEW, PATCH = (14, 0, 0), (15, 0, 0), (15, 0, 1)


def snapshots():
    # Synthetic FreeBSD-style matrix. Target 64 exercises a ninth bitmap byte.
    cells = {(f't{i:02}', OLD): {} for i in range(65)}
    old = Export('timezone', 'FBSD_1.0', default=True)
    gap = Export('gap', weak=True)
    cells['t00', OLD] = {'c': [old, gap], 'empty': []}
    cells['t64', OLD] = {'c': [old]}
    cells['t00', NEW] = {'c': [
        Export('timezone', 'FBSD_1.8', 'D', 8, default=True),
        Export('timezone', 'FBSD_1.0'),
        Export('legacy', 'FBSD_1.0'),
    ]}
    cells['t64', NEW] = {'c': [gap], 'sys': [Export('slot', kind='T', size=16384, weak=True)]}
    cells['t00', PATCH] = {'c': [gap, Export('zero', kind='D')]}
    return cells


class Contract(unittest.TestCase):
    def test_glibc_comparison_distinguishes_compat_only_and_changed_default(self):
        differences = runpy.run_path(str(SCRIPTS / 'check-glibc-abi.py'))['differences']
        old, new = ('f', 'GLIBC_2.2'), ('f', 'GLIBC_2.19')
        stub = {old: Export(*old), new: Export(*new, default=True)}
        runtime = {old: Export(*old, default=True), new: Export(*new)}
        self.assertCountEqual(differences(stub, runtime), [('default', old), ('default', new)])
        runtime[old] = Export(*old)
        self.assertEqual(list(differences(stub, runtime)), [('compat-only', new)])
        self.assertEqual(list(differences(stub, stub)), [])
        data = {old: Export(*old, 'D', 4, weak=True)}
        self.assertCountEqual(differences(stub, data),
                              [('type/size', old), ('binding', old), ('stub-only', new)])
        self.assertEqual(list(differences({}, data)), [('runtime-only', old)])

    def test_pinned_comparison_requires_exact_differences(self):
        compare = runpy.run_path(str(SCRIPTS / 'check-glibc-abi.py'))['compare']
        key = 'ffs', 'GLIBC_2.4'
        strong = Export(*key, default=True)
        weak = replace(strong, weak=True)
        expected = {('build', 'binding', strong, weak)}
        stub, real = Path('stub/libc.so.6'), Path('real/libc.so.6')

        def check(export, baseline=expected):
            files = {stub: ('libc', {key: export}, None), real: ('libc', {key: weak}, 'build')}
            with patch.dict(compare.__globals__, read=files.__getitem__), redirect_stdout(StringIO()):
                return compare([(stub, real)], False, baseline)

        self.assertEqual(check(strong), 0)
        self.assertEqual(check(strong, None), 1)  # ordinary mode remains strict
        self.assertEqual(check(strong, set()), 1)  # new difference
        self.assertEqual(check(weak), 1)  # stale expectation
        self.assertEqual(check(replace(strong, default=False)), 1)
        self.assertEqual(check(strong, {('other', 'binding', strong, weak)}), 1)

    def test_known_binding_requires_exact_build_and_export(self):
        build = 'ba681dc222d01269c96736ba8bb79ac5bd421a32'
        stub = Export('ffs', 'GLIBC_2.4', default=True)
        runtime = replace(stub, weak=True)
        self.assertIn('ARMv7', binding_note(build, stub, runtime))
        self.assertIsNone(binding_note('bffc073a9e076da2ab76e687bf4762e7f8e26835', stub, runtime))
        self.assertIsNone(binding_note(None, stub, runtime))
        self.assertIsNone(binding_note(build, runtime, stub))
        self.assertIsNone(binding_note(build, stub, replace(runtime, default=False)))
        for change in (dict(version='GLIBC_2.5'), dict(name='ffsl'), dict(kind='D', size=4)):
            self.assertIsNone(binding_note(build, replace(stub, **change), replace(runtime, **change)))

    def test_glibc_release_formats(self):
        grouped = ('GLIBC_2.10\n GLIBC_2.10 A\n f F\n obj D 0x10\n'
                   'GLIBC_2.2.5\n f F\nGCC_3.0\n unwind F\n')
        flat = 'GLIBC_2.10 f F\nGLIBC_2.10 obj D 0x10\nGLIBC_2.2.5 f F\n'
        expected = [Export('f', 'GLIBC_2.10', default=True),
                    Export('obj', 'GLIBC_2.10', 'D', 16, default=True),
                    Export('f', 'GLIBC_2.2.5')]
        for text in (grouped, flat):
            self.assertEqual(symbols(text, (2, 17, 0)), expected)
            self.assertEqual(symbols(text, (2, 9, 0)), [Export('f', 'GLIBC_2.2.5', default=True)])
        for text in (' f F', 'GLIBC_2.17 f X', 'GLIBC_2.17 obj D', 'UNKNOWN_1.0 f F'):
            with self.assertRaises(ValueError):
                symbols(text, (2, 17, 0))

    def test_gnu_pthread_compatibility_aliases(self):
        text = ('GLIBC_2.2 open64 F\nGLIBC_2.1 open64 F\nGLIBC_2.2 pread F\n'
                'GLIBC_2.0 pthread_atfork F\n')
        release = (2, 34, 0)
        self.assertEqual([e.default for e in symbols(text, release, linux_target='x86-linux-gnu')],
                         [False, True, True, False])
        self.assertEqual([e.default for e in symbols(text, release)],
                         [True, False, True, False])

    def test_fixture(self):
        cells = snapshots()
        data = encode('freebsd', cells)
        shuffled = {key: {lib: reversed(exports) for lib, exports in reversed(libs.items())}
                    for key, libs in reversed(cells.items())}
        self.assertEqual(data, encode('freebsd', shuffled))
        # Compare the wire bytes independently of the host's zlib version.
        header = (b'CABI\x01\x07freebsd\x41' + b''.join(b'\x03t%02d' % i for i in range(65))
                  + b'\x03\x0e\0\0\x0f\0\0\x0f\0\x01'
                  + b'\xff' * 8 + b'\x01' + b'\x01' + bytes(7) + b'\x01' + b'\x01' + bytes(8))
        fixture = FIXTURE.read_bytes()
        for source in (data, fixture):
            self.assertTrue(source.startswith(header))
        self.assertEqual(zlib.decompress(data[len(header):]), zlib.decompress(fixture[len(header):]))

    def test_conflicting_definitions(self):
        default = Export('f', 'A', default=True)
        for other in (Export('f'), Export('f', 'B', default=True), Export('f', 'A', weak=True)):
            with self.subTest(other=other), self.assertRaises(ValueError):
                encode('linux-gnu', {('x', OLD): {'c': [default, other]}})

    def test_invalid_fields(self):
        for fields in (dict(kind='X'), dict(size=1), dict(default=True), dict(version=''),
                       dict(kind='D', size=-1), dict(kind='T', size=1 << 64)):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                Export('f', **fields)
        for cells in ({}, {('x', (1, 2)): {}}, {('x', OLD): {'bad\0name': []}}):
            with self.assertRaises(ValueError):
                encode('freebsd', cells)
        with self.assertRaises(ValueError):
            encode('other', snapshots())

    def test_unsigned_boundaries(self):
        self.assertEqual(leb(127), b'\x7f')
        self.assertEqual(leb(128), b'\x80\x01')
        self.assertEqual(leb((1 << 64) - 1), b'\xff' * 9 + b'\x01')


if __name__ == '__main__':
    if sys.argv[1:] == ['--write-fixture']:
        FIXTURE.write_bytes(encode('freebsd', snapshots()))
    else:
        unittest.main()
