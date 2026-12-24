"""Encode exact target/release snapshots for cross-sysroot's private CABI v2 reader."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass, replace
import re
import zlib

MAGIC = b'CABI\x02'
MAX_HEADER = 64 * 1024
MAX_BODY = 16 * 1024 * 1024

_FAMILY_RE = re.compile(r'^[a-z0-9][a-z0-9_-]*\Z', re.ASCII)
_TARGET_RE = re.compile(r'^[A-Za-z0-9][A-Za-z0-9_.-]*\Z', re.ASCII)
_SONAME_RE = re.compile(r'^[A-Za-z0-9_+-][A-Za-z0-9_.+-]*\Z', re.ASCII)
_IDENT_RE = re.compile(r'^[A-Za-z_.$][A-Za-z0-9_.$]*\Z', re.ASCII)
_LIBRARY_RE = re.compile(r'^[A-Za-z_][A-Za-z0-9_]*\Z', re.ASCII)


def leb(value: int) -> bytes:
    if type(value) is not int or not 0 <= value < 1 << 64:
        raise ValueError(f"invalid unsigned integer: {value!r}")
    out = bytearray()
    while True:
        b, value = value & 0x7F, value >> 7
        out.append(b | (0x80 if value else 0))
        if not value:
            return bytes(out)


def _read_leb(data: bytes | memoryview, pos: int) -> tuple[int, int]:
    start = pos
    value = 0
    shift = 0
    while True:
        if pos >= len(data) or shift > 63:
            raise ValueError('invalid CABI integer')
        b = data[pos]
        pos += 1
        if shift == 63 and b > 1:
            raise ValueError('overflowing CABI integer')
        value |= (b & 0x7F) << shift
        if not (b & 0x80):
            bits = max(1, value.bit_length())
            if pos - start != (bits + 6) // 7:
                raise ValueError('noncanonical CABI integer')
            return value, pos
        shift += 7


def _check(text: str, pattern: re.Pattern[str], kind: str, *, forbid_cabi: bool = False) -> bytes:
    if not isinstance(text, str) or not pattern.match(text) or (forbid_cabi and text.startswith('__cabi_')):
        raise ValueError(f"invalid CABI {kind}: {text!r}")
    return text.encode('ascii')


def _string(text: str, pattern: re.Pattern[str], kind: str) -> bytes:
    raw = _check(text, pattern, kind)
    return leb(len(raw)) + raw


def _check_asm_token(token: str):
    if token == '.' or token.startswith(('.L', '$')):
        raise ValueError(f'unsupported CABI assembler token: {token!r}')


def _prefix(prev: bytes, cur: bytes) -> int:
    lcp = 0
    limit = min(len(prev), len(cur))
    while lcp < limit and prev[lcp] == cur[lcp]:
        lcp += 1
    return lcp


def _front_step(prev: bytes, cur: bytes) -> bytes:
    lcp = _prefix(prev, cur)
    suffix = cur[lcp:]
    return leb(lcp) + leb(len(suffix)) + suffix


@dataclass(frozen=True)
class Export:
    name: str
    version: str | None = None
    kind: str = 'F'
    size: int = 0
    weak: bool = False
    default: bool = False
    protected: bool = False
    # Local equivalence token, replaced by the minimum definition key before merging.
    storage: tuple[str, str] | None = None

    def __post_init__(self):
        _check(self.name, _IDENT_RE, 'symbol', forbid_cabi=True)
        if self.version is not None:
            _check(self.version, _IDENT_RE, 'version', forbid_cabi=True)
        if self.kind not in ('F', 'D', 'T') or (self.kind == 'F' and self.size != 0):
            raise ValueError(f"invalid kind or size: {self}")
        leb(self.size)
        if type(self.weak) is not bool or type(self.default) is not bool or type(self.protected) is not bool:
            raise ValueError(f"invalid binding or visibility: {self}")
        if self.default and self.version is None:
            raise ValueError(f"default requires a version: {self.name}")
        if self.storage is not None and not self.size:
            raise ValueError(f"invalid shared storage on {self}")

    @property
    def base_flags(self) -> int:
        return (
            'FDT'.index(self.kind)
            | (self.weak << 2)
            | (self.default << 3)
            | (self.protected << 4)
            | ((self.storage is not None) << 5)
            | ((self.version is not None) << 6)
        )


@dataclass
class Library:
    soname: str
    exports: list[Export] | tuple[Export, ...] = ()

    def __post_init__(self):
        _check(self.soname, _SONAME_RE, 'soname')


def unpack(data: bytes) -> tuple[bytes, bytes]:
    """Split a CABI v2 image into its uncompressed header and inflated body."""
    if not data.startswith(MAGIC):
        raise ValueError('unsupported CABI format')
    header_len, pos = _read_leb(data, len(MAGIC))
    end = pos + header_len
    if end > MAX_HEADER or end > len(data):
        raise ValueError('invalid CABI header length')
    inflater = zlib.decompressobj()
    body = inflater.decompress(data[end:], MAX_BODY + 1)
    if len(body) > MAX_BODY or not inflater.eof or inflater.unused_data:
        raise ValueError('invalid CABI compressed stream')
    return data[:end], body


def encode(family: str, snapshots: dict) -> bytes:
    """Map (ABI key, (major, minor, patch)) to {library: Library}.

    An absent key means unsupported; an empty mapping or empty Library is present.
    Bitmaps are target-major: each target starts a byte row of ceil(releases / 8)
    bytes, with the oldest release in bit zero.
    """
    if not snapshots:
        raise ValueError('expected at least one CABI snapshot')
    family_bytes = _string(family, _FAMILY_RE, 'family')
    normalized = {}
    for (target, release), libs in snapshots.items():
        _check(target, _TARGET_RE, 'target')
        if not isinstance(release, tuple) or len(release) != 3:
            raise ValueError(f"invalid release: {release!r}")
        for part in release:
            leb(part)
        if (target, release) in normalized:
            raise ValueError(f"duplicate snapshot cell: {target} {release}")
        normalized[target, release] = libs

    targets = sorted({t for t, _ in normalized})
    releases = sorted({r for _, r in normalized})
    target_ids = {t: i for i, t in enumerate(targets)}
    release_ids = {r: i for i, r in enumerate(releases)}
    r_width = (len(releases) + 7) // 8
    map_len = len(targets) * r_width

    payload = bytearray(family_bytes + leb(len(targets)))
    for target in targets:
        payload += _string(target, _TARGET_RE, 'target')
    payload += leb(len(releases))
    for release in releases:
        for part in release:
            payload += leb(part)

    support = 0
    sonames: dict[str, dict[str, int]] = defaultdict(lambda: defaultdict(int))
    groups: dict[str, dict[str, dict[Export, int]]] = defaultdict(
        lambda: defaultdict(lambda: defaultdict(int))
    )
    labels = set()
    for (target, release), libs in normalized.items():
        bit = 1 << (8 * r_width * target_ids[target] + release_ids[release])
        support |= bit
        for lib, entry in libs.items():
            _check(lib, _LIBRARY_RE, 'library', forbid_cabi=True)
            if not isinstance(entry, Library):
                raise ValueError(f"expected Library for {target} {release} {lib}, got {type(entry)!r}")
            sonames[lib][entry.soname] |= bit
            exports = list(entry.exports)
            definitions, plain = set(), set()
            members = defaultdict(list)
            for export in exports:
                key = export.name, export.version
                if key in definitions:
                    raise ValueError(f"duplicate export in {target} {release} {lib}: {key}")
                definitions.add(key)
                if export.default or export.version is None:
                    if export.name in plain:
                        raise ValueError(f"multiple default definitions in {lib}: {export.name}")
                    plain.add(export.name)
                if export.storage is not None:
                    members[export.storage].append(export)
                if export.version is not None:
                    labels.add(export.version)
                if export.storage is None:
                    groups[lib][export.name][export] |= bit
            for peers in members.values():
                if len(peers) < 2 or len({(e.kind, e.size) for e in peers}) != 1:
                    raise ValueError(f'invalid storage group in {target} {release} {lib}: {peers}')
                minimum = min((e.name, e.version or '') for e in peers)
                for export in peers:
                    groups[lib][export.name][replace(export, storage=minimum)] |= bit

    payload += support.to_bytes(map_len, 'little')
    header = MAGIC + leb(len(payload)) + bytes(payload)
    if len(header) > MAX_HEADER:
        raise ValueError('CABI header exceeds 64 KiB')

    sorted_labels = sorted(labels)
    version_ids = {name: i for i, name in enumerate(sorted_labels)}
    body = bytearray(leb(len(sorted_labels)))
    prev = b''
    for name in sorted_labels:
        _check_asm_token(name)
        cur = name.encode('ascii')
        body += _front_step(prev, cur)
        prev = cur

    masks = {mask for names in sonames.values() for mask in names.values()}
    for symbols in groups.values():
        for variants in symbols.values():
            masks.update(variants.values())
    raw = {m: m.to_bytes(map_len, 'little') for m in masks}

    def mask_order(m):
        presence = sum(1 << t for t in range(len(targets))
                       if any(raw[m][t * r_width:(t + 1) * r_width]))
        return presence, raw[m]

    sorted_masks = sorted(masks, key=mask_order)
    coverage = {mask: i for i, mask in enumerate(sorted_masks)}
    body += leb(len(sorted_masks))
    for start in range(0, map_len, r_width):
        for mask in sorted_masks:
            body += raw[mask][start:start + r_width]

    sorted_libs = sorted(sonames)
    body += leb(len(sorted_libs))
    prev_lib = b''
    assignments = []
    for lib in sorted_libs:
        cur_lib = lib.encode('ascii')
        body += _front_step(prev_lib, cur_lib)
        prev_lib = cur_lib

        sorted_sn = sorted(sonames[lib])
        body += leb(len(sorted_sn))
        prev_sn = b''
        for sn in sorted_sn:
            cur_sn = sn.encode('ascii')
            body += _front_step(prev_sn, cur_sn) + leb(coverage[sonames[lib][sn]])
            prev_sn = cur_sn

        sorted_names = sorted(groups[lib])
        minima = sorted({e.storage for variants in groups[lib].values()
                         for e in variants if e.storage is not None})
        storage_ids = {key: i for i, key in enumerate(minima)}

        def order(export: Export) -> tuple[int, int, int, int]:
            return (
                -1 if export.version is None else version_ids[export.version],
                export.base_flags,
                export.size,
                -1 if export.storage is None else storage_ids[export.storage],
            )

        body += leb(len(sorted_names))
        prev_sym = b''
        suffixes = bytearray()
        for name in sorted_names:
            # FreeBSD keeps private definitions in the database. The only
            # exposed exceptions are two ordinary __sys_* names.
            if family != 'freebsd' or any(e.version != 'FBSDprivate_1.0' for e in groups[lib][name]):
                _check_asm_token(name)
            cur_sym = name.encode('ascii')
            prefix = _prefix(prev_sym, cur_sym)
            body += leb(prefix)
            suffixes += cur_sym[prefix:] + b'\0'
            prev_sym = cur_sym
        body += suffixes
        for name in sorted_names:
            chain = bytearray()
            variants = groups[lib][name]
            ordered = sorted(variants, key=order)
            for idx, export in enumerate(ordered):
                more = 0x80 if idx + 1 < len(ordered) else 0
                chain.append(export.base_flags | more)
                chain += leb(coverage[variants[export]])
                if export.version is not None:
                    chain += leb(version_ids[export.version])
                if export.kind != 'F':
                    chain += leb(export.size)
                if export.storage is not None:
                    chain += leb(storage_ids[export.storage])
            assignments.append(bytes(chain))

    chains = sorted(set(assignments))
    chain_ids = {chain: i for i, chain in enumerate(chains)}
    body += leb(len(chains)) + b''.join(chains)
    for chain in assignments:
        body += leb(chain_ids[chain])

    if len(body) > MAX_BODY:
        raise ValueError('CABI body exceeds 16 MiB')
    return header + zlib.compress(body, level=9)
