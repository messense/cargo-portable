"""Read pinned BSD release sets without extracting files to disk."""

from collections import defaultdict
from dataclasses import replace
import gzip
import io
import lzma
import tarfile

from elftools.elf.elffile import ELFFile

from . import fetch, pins
from .codec import Export


def generate(family, source, snapshot):
    cells = {}
    for path, digest in pins(family).items():
        mirrors, port, key = source(path)
        if key in cells:
            raise ValueError(f'duplicate {family} set: {path}')
        cells[key] = snapshot(fetch(mirrors, path, digest), port)
    return {family: cells}


def tar_files(data):
    decompress = gzip.open if data.startswith(b'\x1f\x8b') else lzma.open
    with decompress(io.BytesIO(data)) as stream, \
            tarfile.open(fileobj=stream, mode='r|', bufsize=256 * 1024) as archive:
        for member in archive:
            if member.isfile():
                yield member.name.removeprefix('./'), lambda m=member: archive.extractfile(m).read()


def select_libraries(files, pattern, required, port):
    """Group 1 captures library names; loaders use a named group or default to ld."""
    libs = {}
    for name, read in files:
        match = pattern.fullmatch(name)
        if not match or match[1] == 'ld':
            continue
        lib = match.lastgroup or match[1] or 'ld'
        if lib not in required:
            continue
        if lib in libs:
            raise ValueError(f'{port}: duplicate library {name}')
        libs[lib] = read()
    if libs.keys() != required:
        raise ValueError(f'{port}: missing libraries {sorted(required - libs.keys())}')
    return libs


def elf_file(data, port, lib, machine):
    elf = ELFFile(io.BytesIO(data))
    if elf['e_type'] != 'ET_DYN' or elf['e_machine'] != machine:
        raise ValueError(f'{port}/{lib}: unexpected ELF type or machine')
    return elf


def libraries(data, pattern, required, port, machine):
    files = select_libraries(tar_files(data), pattern, required, port)
    return {lib: elf_file(raw, port, lib, machine) for lib, raw in files.items()}


def soname(elf, port, lib, loader):
    dynamic = elf.get_section_by_name('.dynamic')
    names = [tag.soname for tag in dynamic.iter_tags('DT_SONAME')] if dynamic else []
    if lib == 'ld':
        if names and names not in ([loader], [f'{loader}-o32']):
            raise ValueError(f'{port}/ld: unexpected DT_SONAME {names}')
        return loader
    if len(names) != 1:
        raise ValueError(f'{port}/{lib}: expected one DT_SONAME, found {names}')
    return names[0]


def exports(elf, port, lib, untyped, *, versioned=False, metadata=True):
    # NetBSD libexecinfo imports versioned libgcc symbols, but defines none.
    definitions = elf.get_section_by_name('.gnu.version_d')
    if definitions is not None and not versioned:
        raise ValueError(f'{port}/{lib}: review versioned exports')
    versions = elf.get_section_by_name('.gnu.version') if versioned else None
    labels = {}
    if definitions is not None:
        if versions is None:
            raise ValueError(f'{port}/{lib}: missing version indices')
        labels = {v['vd_ndx']: next(aux).name for v, aux in definitions.iter_versions()}
    result = []
    co_located = defaultdict(list)
    for i, sym in enumerate(elf.get_section_by_name('.dynsym').iter_symbols()):
        shndx = sym['st_shndx']
        bind = sym['st_info']['bind']
        if shndx == 'SHN_UNDEF' or bind not in ('STB_GLOBAL', 'STB_WEAK'):
            continue
        vis = sym['st_other']['visibility']
        if vis not in ('STV_DEFAULT', 'STV_PROTECTED'):
            continue
        kind = sym['st_info']['type']
        if kind == 'STT_NOTYPE':
            kind = untyped(port, lib, sym.name)
            if kind is None:
                continue
        label, default = None, False
        if versions is not None:
            index = versions.get_symbol(i)['ndx']
            if index != 'VER_NDX_GLOBAL':
                if not isinstance(index, int) or (index & 0x7fff) not in labels:
                    raise ValueError(f'{port}/{lib}: unknown version {index} for {sym.name}')
                label = labels[index & 0x7fff]
                default = not (index & 0x8000)  # VERSYM_HIDDEN marks a compatibility definition.
        # pyelftools calls FreeBSD's STT_GNU_IFUNC (10) STT_LOOS.
        if kind == 'STT_FUNC' or (versioned and kind in ('STT_GNU_IFUNC', 'STT_LOOS')):
            code, size = 'F', 0
        elif kind in ('STT_OBJECT', 'STT_TLS'):
            code, size = ('D' if kind == 'STT_OBJECT' else 'T'), sym['st_size']
        else:
            raise ValueError(f'{port}/{lib}: review {kind} export {sym.name}')
        export = Export(
            sym.name,
            label,
            code,
            size,
            weak=bind == 'STB_WEAK',
            default=default,
            protected=metadata and vis == 'STV_PROTECTED',
        )
        if metadata and code != 'F' and size > 0 and isinstance(shndx, int):
            co_located[shndx, sym['st_value'], code, size].append(len(result))
        result.append(export)
    for bucket in co_located.values():
        if len(bucket) < 2:
            continue
        canonical = min(
            bucket,
            key=lambda idx: (
                (result[idx].version or '').startswith('FBSDprivate_'),
                result[idx].weak,
                not result[idx].default,
                result[idx].name,
                result[idx].version or '',
            ),
        )
        target_name = result[canonical].name
        for idx in bucket:
            if result[idx].name != target_name:
                result[idx] = replace(result[idx], alias=target_name)
    if not result:
        raise ValueError(f'{port}/{lib}: no exports')
    return result
