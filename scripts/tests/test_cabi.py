"""Check the CABI v2 wire contract shared with cross-sysroot's Rust tests."""

from contextlib import redirect_stdout
from dataclasses import replace
from io import StringIO
from pathlib import Path
import runpy
import sys
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS))
from cabi.codec import Export, Library, MAGIC, encode, leb, unpack
from cabi.glibc_comparison import binding_note
from cabi.gnu import symbols

FIXTURE = SCRIPTS.parent / 'crates/cross-sysroot/src/cabi/tests/snapshot.cabi'
OLD, NEW, PATCH = (14, 0, 0), (15, 0, 0), (15, 0, 1)
LATE = (15, 0, 8)  # Release index 8 exercises a second target-major bitmap byte.


def snapshots():
    # Nine releases (14.0.0, 15.0.0..15.0.7? -> index 8 is LATE) exercise a two-byte
    # target-major row per target while keeping the fixture compact.
    releases = [OLD, NEW, PATCH, *((15, 0, i) for i in range(2, 7)), LATE]
    cells = {('t01', r): {} for r in releases}
    old_tz = Export('timezone', 'FBSD_1.0', default=True)
    gap = Export('gap', weak=True, protected=True)
    cells['t00', OLD] = {
        'c': Library('libc.so.7', [old_tz, gap]),
        'empty': Library('libempty.so.0'),
        'util': Library('libutil.so.9', [Export('openpty')]),
    }
    cells['t02', OLD] = {'c': Library('libc.so.7', [old_tz])}
    cells['t00', NEW] = {
        'c': Library('libc.so.7', [
            Export('___brk_addr', 'FBSD_1.0', 'D', 8, weak=True, default=True, storage=('brk', '')),
            Export('__curbrk', 'FBSD_1.0', 'D', 8, default=True, storage=('brk', '')),
            Export('timezone', 'FBSD_1.8', 'D', 8, default=True),
            Export('timezone', 'FBSD_1.0'),
            Export('legacy', 'FBSD_1.0'),
        ]),
        'util': Library('libutil.so.10', [Export('openpty', 'FBSD_1.8', default=True)]),
    }
    cells['t02', LATE] = {
        'c': Library('libc.so.7', [gap]),
        'sys': Library('libsys.so.7', [Export('slot', kind='T', size=16384, weak=True)]),
    }
    cells['t00', PATCH] = {
        'c': Library('libc.so.7', [gap, Export('zero', kind='D')]),
    }
    return cells


def vectors():
    shared = ('token', '')
    yield 'minimal', {('x', (1, 0, 0)): {'c': Library('libc.so', [
        Export('aa', kind='D', size=4, storage=shared),
        Export('ab', kind='D', size=4, storage=shared), Export('ac')])}}
    cells = {}
    for release, size, names in [(OLD, 4, 'ab'), (NEW, 8, 'ab'), (PATCH, 8, 'bc')]:
        cells['x', release] = {
            'c': Library('libc.so', [Export(n, 'V', 'D', size, storage=shared) for n in names]),
            'm': Library('libm.so', [Export('slot', v, 'T', 4, storage=shared) for v in 'AB']),
        }
    yield 'storage', cells
    # 257 distinct function masks, including coverage IDs 255 and 256.
    yield 'wide', {('x', (1, 0, i)): {'c': Library('libc.so', [
        Export(f'f{m:03}') for m in range(1, 258) if m & (1 << i)])} for i in range(9)}


class Contract(unittest.TestCase):
    def test_vectors(self):
        for name, cells in vectors():
            expected = unpack(FIXTURE.with_name(name + '.cabi').read_bytes())
            self.assertEqual(unpack(encode('test', cells)), expected)
            reversed_cells = {key: {k: Library(v.soname, list(reversed(v.exports)))
                                    for k, v in reversed(libs.items())}
                              for key, libs in reversed(cells.items())}
            self.assertEqual(unpack(encode('test', reversed_cells)), expected)
            if name == 'minimal':
                self.assertEqual(expected, (
                    bytes.fromhex('43414249020d04746573740101780101000001'),
                    bytes.fromhex('000101010001630100076c6962632e736f00030001016161006200630002000021000400010100')))
            if name == 'wide':
                self.assertIn(b'\x00\x80\x01\x00\x80\x02\x00\x81\x01', expected[1])

    def test_ambiguous_storage(self):
        text = 'GLIBC_2.2 _sys_nerr D 4\nGLIBC_2.3 _sys_nerr D 4\nGLIBC_2.4 sys_nerr D 4\n'
        with self.assertRaisesRegex(ValueError, 'ambiguous storage'):
            symbols(text, (2, 17, 0), lib='c')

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
        v1_pub, v1_priv = ('sys_nerr', 'GLIBC_2.2.5'), ('_sys_nerr', 'GLIBC_2.2.5')
        v2_pub, v2_priv = ('sys_nerr', 'GLIBC_2.12'), ('_sys_nerr', 'GLIBC_2.12')
        nerr = {k: Export(*k, 'D', 4) for k in (v1_pub, v1_priv, v2_pub, v2_priv)}
        real_addrs = {v1_pub: (1, 10), v1_priv: (1, 10), v2_pub: (1, 14), v2_priv: (1, 14)}
        self.assertEqual(list(differences(nerr, nerr, real_addrs, real_addrs)), [])
        collapsed = {v1_pub: (1, 14), v1_priv: (1, 10), v2_pub: (1, 14), v2_priv: (1, 14)}
        self.assertCountEqual(differences(nerr, nerr, collapsed, real_addrs),
                              [('alias', v1_pub), ('alias', v2_pub), ('alias', v2_priv)])

    def test_pinned_comparison_requires_exact_differences(self):
        compare = runpy.run_path(str(SCRIPTS / 'check-glibc-abi.py'))['compare']
        key = 'ffs', 'GLIBC_2.4'
        strong = Export(*key, default=True)
        weak = replace(strong, weak=True)
        expected = {('build', 'binding', strong, weak)}
        stub, real = Path('stub/libc.so.6'), Path('real/libc.so.6')

        def check(export, baseline=expected):
            files = {stub: ('libc', {key: export}, {}, None), real: ('libc', {key: weak}, {}, 'build')}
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

    def test_glibc_release_formats_and_data_aliases(self):
        grouped = ('GLIBC_2.10\n GLIBC_2.10 A\n f F\n obj D 0x10\n'
                   'GLIBC_2.2.5\n f F\nGCC_3.0\n unwind F\n')
        flat = 'GLIBC_2.10 f F\nGLIBC_2.10 obj D 0x10\nGLIBC_2.2.5 f F\n'
        expected = [Export('f', 'GLIBC_2.10', default=True),
                    Export('obj', 'GLIBC_2.10', 'D', 16, default=True),
                    Export('f', 'GLIBC_2.2.5')]
        for text in (grouped, flat):
            self.assertEqual(symbols(text, (2, 17, 0)), expected)
            self.assertEqual(symbols(text, (2, 9, 0)), [Export('f', 'GLIBC_2.2.5', default=True)])
        aliased = 'GLIBC_2.2.5 environ D 0x8\nGLIBC_2.2.5 __environ D 0x8\n'
        self.assertEqual(
            symbols(aliased, (2, 17, 0), linux_target='x86_64-linux-gnu', lib='c'),
            [
                Export('environ', 'GLIBC_2.2.5', 'D', 8, weak=True, default=True, storage=('__environ', 'GLIBC_2.2.5')),
                Export('__environ', 'GLIBC_2.2.5', 'D', 8, default=True, storage=('__environ', 'GLIBC_2.2.5')),
            ],
        )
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
        shuffled = {
            key: {lib: Library(entry.soname, list(reversed(entry.exports)))
                  for lib, entry in reversed(libs.items())}
            for key, libs in reversed(cells.items())
        }
        self.assertEqual(data, encode('freebsd', shuffled))
        # Custom family names work without hardcoding an allowlist in the wire codec.
        custom_hdr, custom_body = unpack(encode('custom-family', cells))
        data_hdr, data_body = unpack(data)
        self.assertEqual(custom_body, data_body)
        self.assertNotEqual(custom_hdr, data_hdr)

        # Target-major support bitmap: 3 targets x 9 releases -> 2 bytes per target.
        payload = (
            b'\x07freebsd'
            + b'\x03\x03t00\x03t01\x03t02'
            + b'\x09\x0e\0\0\x0f\0\0\x0f\0\x01\x0f\0\x02\x0f\0\x03\x0f\0\x04\x0f\0\x05\x0f\0\x06\x0f\0\x08'
            + bytes([0b0000_0111, 0, 0xff, 0x01, 0b0000_0001, 0x01])
        )
        expected_header = MAGIC + leb(len(payload)) + payload
        self.assertEqual(data_hdr, expected_header)
        fix_hdr, fix_body = unpack(FIXTURE.read_bytes())
        self.assertEqual((data_hdr, data_body), (fix_hdr, fix_body))

    def test_conflicting_definitions_and_aliases(self):
        default = Export('f', 'A', default=True)
        for other in (Export('f'), Export('f', 'B', default=True), Export('f', 'A', weak=True)):
            with self.subTest(other=other), self.assertRaises(ValueError):
                encode('linux-gnu', {('x', OLD): {'c': Library('libc.so.6', [default, other])}})
        alias = Export('environ', kind='D', size=8, weak=True, storage=('env', ''))
        for peers in (
            [],
            [replace(alias, name='__environ', size=4)],
            [replace(alias, name='__environ', kind='T')],
        ):
            with self.subTest(peers=peers), self.assertRaises(ValueError):
                encode('netbsd', {('x', OLD): {'c': Library('libc.so.12', [alias, *peers])}})

    def test_invalid_fields(self):
        for fields in (
            dict(kind='X'),
            dict(size=1),
            dict(default=True),
            dict(version=''),
            dict(kind='D', size=-1),
            dict(kind='T', size=1 << 64),
            dict(storage=('target', '')),
            dict(kind='D', size=0, storage=('f', '')),
            dict(name='__cabi_0'),
            dict(version='__cabi_1'),
            dict(name='bad name'),
        ):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                Export(**({'name': 'f'} | fields))
        for bad_soname in ('', '.', '..', '.hidden', '../libc.so.6', 'lib/c.so', 'libc.so\n'):
            with self.subTest(soname=bad_soname), self.assertRaises(ValueError):
                Library(bad_soname)
        for cells in ({}, {('x', (1, 2)): {}}, {('x', OLD): {'bad\0name': Library('libc.so')}}):
            with self.assertRaises(ValueError):
                encode('freebsd', cells)
        with self.assertRaises(ValueError):
            encode('Bad_Upper', snapshots())

    def test_stub_names(self):
        def image(lib, *exports):
            return encode('freebsd', {('x', OLD): {lib: Library('libc.so', exports)}})

        for lib in ('..', 'a.b', 'a$b'):
            with self.assertRaisesRegex(ValueError, 'library'):
                image(lib)
        for token in ('.', '.Llocal', '$0'):
            with self.assertRaisesRegex(ValueError, 'assembler token'):
                image('c', Export('foo', token))
            private = Export(token, 'FBSDprivate_1.0')
            image('c', private)
            with self.assertRaisesRegex(ValueError, 'assembler token'):
                image('c', private, Export(token, 'FBSD_1.0'))
        image('c', Export('.div'), Export('.mcount'))

    def test_unsigned_boundaries(self):
        self.assertEqual(leb(127), b'\x7f')
        self.assertEqual(leb(128), b'\x80\x01')
        self.assertEqual(leb((1 << 64) - 1), b'\xff' * 9 + b'\x01')


if __name__ == '__main__':
    if sys.argv[1:] == ['--write-fixture']:
        FIXTURE.write_bytes(encode('freebsd', snapshots()))
        for name, cells in vectors():
            FIXTURE.with_name(name + '.cabi').write_bytes(encode('test', cells))
    else:
        unittest.main()
