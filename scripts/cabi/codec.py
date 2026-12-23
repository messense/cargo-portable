"""Encode exact target/release snapshots for cross-sysroot's private CABI v1 reader."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
import zlib


def leb(value):
    if type(value) is not int or not 0 <= value < 1 << 64:
        raise ValueError(f"invalid unsigned integer: {value!r}")
    out = bytearray()
    while True:
        b, value = value & 0x7F, value >> 7
        out.append(b | (0x80 if value else 0))
        if not value:
            return bytes(out)


def _string(text):
    if not isinstance(text, str) or not text or '\0' in text:
        raise ValueError(f"invalid CABI string: {text!r}")
    data = text.encode('utf-8')
    return leb(len(data)) + data


@dataclass(frozen=True)
class Export:
    name: str
    version: str | None = None
    kind: str = 'F'
    size: int = 0
    weak: bool = False
    default: bool = False

    def __post_init__(self):
        _string(self.name)
        if self.version is not None:
            _string(self.version)
        if self.kind not in ('F', 'D', 'T') or (self.kind == 'F' and self.size != 0):
            raise ValueError(f"invalid kind or size: {self}")
        leb(self.size)
        if type(self.weak) is not bool or type(self.default) is not bool:
            raise ValueError(f"invalid binding: {self}")
        if self.default and self.version is None:
            raise ValueError(f"default requires a version: {self.name}")

    @property
    def flags(self):
        return 'FDT'.index(self.kind) | (self.weak << 2) | (self.default << 3)


def encode(family, snapshots):
    """Map (ABI key, (major, minor, patch)) to {library: iterable of Export}.

    An absent key means unsupported; an empty mapping or empty library is present.
    Each release starts on a byte boundary, with the first target in bit zero.
    """
    if family not in ('linux-gnu', 'hurd-gnu', 'freebsd', 'netbsd', 'openbsd') or not snapshots:
        raise ValueError('expected a CABI family and at least one snapshot')
    targets = sorted({t for t, _ in snapshots})
    releases = sorted({r for _, r in snapshots})
    width = (len(targets) + 7) // 8
    length = width * len(releases)
    header = bytearray(b'CABI\x01' + _string(family) + leb(len(targets)))
    for target in targets:
        header += _string(target)
    header += leb(len(releases))
    for release in releases:
        if len(release) != 3:
            raise ValueError(f"invalid release: {release}")
        for part in release:
            header += leb(part)
    if len(header) + length > 65536:
        raise ValueError('CABI header exceeds 64 KiB')

    support = 0
    present = defaultdict(int)
    groups = defaultdict(lambda: defaultdict(lambda: defaultdict(int)))
    labels = set()
    for (target, release), libs in snapshots.items():
        bit = 1 << (8 * width * releases.index(release) + targets.index(target))
        support |= bit
        for lib, exports in libs.items():
            present[lib] |= bit
            definitions, plain = set(), set()
            for export in exports:
                key = export.name, export.version
                if key in definitions:
                    raise ValueError(f"duplicate export in {target} {release} {lib}: {key}")
                definitions.add(key)
                if export.default or export.version is None:
                    if export.name in plain:
                        raise ValueError(f"multiple default definitions in {lib}: {export.name}")
                    plain.add(export.name)
                if export.version is not None:
                    labels.add(export.version)
                groups[lib][export.name][export] |= bit
    header += support.to_bytes(length, 'little')

    versions = {name: i for i, name in enumerate(sorted(labels), 1)}
    body = bytearray(leb(len(versions)))
    for name in versions:
        body += _string(name)
    masks = set(present.values())
    for symbols in groups.values():
        for variants in symbols.values():
            masks.update(variants.values())
    coverage = {mask: i for i, mask in enumerate(sorted(masks))}
    body += leb(len(coverage))
    for mask in coverage:
        body += mask.to_bytes(length, 'little')

    def order(export):
        return versions.get(export.version, 0), export.flags, export.size

    body += leb(len(present))
    for lib in sorted(present):
        body += _string(lib) + leb(coverage[present[lib]]) + leb(len(groups[lib]))
        for name, variants in sorted(groups[lib].items()):
            body += _string(name) + leb(len(variants))
            for export in sorted(variants, key=order):
                body += leb(coverage[variants[export]]) + leb(versions.get(export.version, 0))
                body.append(export.flags)
                if export.kind != 'F':
                    body += leb(export.size)
    if len(body) > 16 * 1024 * 1024:
        raise ValueError('CABI body exceeds 16 MiB')
    return bytes(header) + zlib.compress(body, level=9)
