//! Static archives with a symbol index, for any object format, so neither
//! `ar`, `llvm-ar`, nor `lib.exe` is needed.

use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result};
use ar_archive_writer::{ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember, ObjectReader};
use object::read::archive::ArchiveFile;
use object::read::coff::{CoffFile, CoffHeader};
use object::{LittleEndian, Object, ObjectSymbol, pe};

// The default reader indexes weak EC anti-dependencies as definitions. They
// are fallback thunks: advertising them hides the actual CRT import from LLD.
const fn ec_reader<H: CoffHeader>() -> ObjectReader {
    ObjectReader {
        get_symbols: |data, emit| {
            let file = CoffFile::<_, H>::parse(data).map_err(std::io::Error::other)?;
            for symbol in file
                .symbols()
                .filter(|s| s.is_global() && !s.is_undefined())
            {
                if symbol.is_weak() {
                    let aux = file
                        .coff_symbol_table()
                        .aux_weak_external(symbol.index())
                        .map_err(std::io::Error::other)?;
                    if aux.weak_search_type.get(LittleEndian)
                        == pe::IMAGE_WEAK_EXTERN_ANTI_DEPENDENCY
                    {
                        continue;
                    }
                }
                emit(symbol.name_bytes().map_err(std::io::Error::other)?)?;
            }
            Ok(true)
        },
        // ar_archive_writer's default classifiers don't recognize BigObj.
        is_ec_object_file: |_| true,
        is_any_arm64_coff: |_| true,
        ..DEFAULT_OBJECT_READER
    }
}

const EC_READER: ObjectReader = ec_reader::<pe::ImageFileHeader>();
const EC_BIG_READER: ObjectReader = ec_reader::<pe::AnonObjectHeaderBigobj>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// ELF and COFF (mingw) archives.
    Gnu,
    /// Mach-O archives.
    Darwin,
    /// MSVC archives, as `lib.exe` and `llvm-lib` write them.
    Coff,
}

impl Kind {
    fn writer_kind(self) -> ArchiveKind {
        match self {
            Kind::Gnu => ArchiveKind::Gnu,
            Kind::Darwin => ArchiveKind::Darwin,
            Kind::Coff => ArchiveKind::Coff,
        }
    }
}

/// Write an archive of `(member name, contents)` pairs.
pub fn write(path: &Path, members: &[(String, Vec<u8>)], kind: Kind) -> Result<()> {
    std::fs::write(path, encode(members, kind)?)
        .with_context(|| format!("failed to write {}", path.display()))
}

/// Build an indexed archive, including for a slice of a universal library.
pub fn encode(members: &[(String, Vec<u8>)], kind: Kind) -> Result<Vec<u8>> {
    let new: Vec<_> = members
        .iter()
        .map(|(name, data)| {
            let reader = if kind == Kind::Coff
                && data.starts_with(&pe::IMAGE_FILE_MACHINE_ARM64EC.to_le_bytes())
            {
                &EC_READER
            } else if kind == Kind::Coff
                && pe::AnonObjectHeaderBigobj::parse(data.as_slice(), &mut 0)
                    .is_ok_and(|h| h.machine() == pe::IMAGE_FILE_MACHINE_ARM64EC)
            {
                &EC_BIG_READER
            } else {
                &DEFAULT_OBJECT_READER
            };
            NewArchiveMember::new(data.as_slice(), reader, name.clone())
        })
        .collect();
    let mut buf = Cursor::new(Vec::new());
    ar_archive_writer::write_archive_to_stream(&mut buf, &new, kind.writer_kind(), false, None)?;
    Ok(buf.into_inner())
}

/// Read the members of an existing archive.
pub fn read(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    parse(&std::fs::read(path)?).with_context(|| format!("{} is not an archive", path.display()))
}

/// Read members from an archive or a universal file's archive slice.
pub fn parse(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let archive = ArchiveFile::parse(data)?;
    let mut members = Vec::new();
    for (i, m) in archive.members().enumerate() {
        let m = m?;
        // Without a long-name table, object 0.39 exposes the EC index
        // as the first ordinary member. Never re-archive it as an object.
        if i == 0
            && archive.kind() == object::read::archive::ArchiveKind::Coff
            && m.name() == b"/<ECSYMBOLS>/"
        {
            continue;
        }
        let name = String::from_utf8_lossy(m.name()).into_owned();
        members.push((name, m.data(data)?.to_vec()));
    }
    Ok(members)
}

#[test]
fn arm64ec_bigobj_round_trips_without_indexing_anti_dependencies() {
    use object::pod::from_bytes_mut;
    let mut obj =
        vec![0u8; size_of::<pe::AnonObjectHeaderBigobj>() + 3 * pe::IMAGE_SIZEOF_SYMBOL_EX + 4];
    let (header, tail) = from_bytes_mut::<pe::AnonObjectHeaderBigobj>(&mut obj).unwrap();
    header.sig2.set(LittleEndian, 0xffff);
    header.version.set(LittleEndian, 2);
    header
        .machine
        .set(LittleEndian, pe::IMAGE_FILE_MACHINE_ARM64EC);
    header.class_id = pe::ANON_OBJECT_HEADER_BIGOBJ_CLASS_ID;
    header
        .pointer_to_symbol_table
        .set(LittleEndian, size_of::<pe::AnonObjectHeaderBigobj>() as u32);
    header.number_of_symbols.set(LittleEndian, 3);
    let (symbol, tail) = from_bytes_mut::<pe::ImageSymbolEx>(tail).unwrap();
    symbol.name = *b"defined\0";
    symbol.storage_class = pe::IMAGE_SYM_CLASS_EXTERNAL;
    symbol
        .section_number
        .set(LittleEndian, pe::IMAGE_SYM_ABSOLUTE);
    let (weak, tail) = from_bytes_mut::<pe::ImageSymbolEx>(tail).unwrap();
    weak.name = *b"omitted\0";
    weak.storage_class = pe::IMAGE_SYM_CLASS_WEAK_EXTERNAL;
    weak.number_of_aux_symbols = 1;
    let (aux, _) = from_bytes_mut::<pe::ImageAuxSymbolWeak>(tail).unwrap();
    aux.weak_search_type
        .set(LittleEndian, pe::IMAGE_WEAK_EXTERN_ANTI_DEPENDENCY);
    tail[pe::IMAGE_SIZEOF_SYMBOL_EX..].copy_from_slice(&4u32.to_le_bytes());
    for name in ["a.o", "a-long-member-name.obj"] {
        let members = [(name.to_owned(), obj.clone())];
        let bytes = encode(&members, Kind::Coff).unwrap();
        let index = &bytes[..bytes.len() - obj.len()];
        let has = |s: &[u8]| index.windows(s.len()).any(|w| w == s);
        assert!(has(b"/<ECSYMBOLS>/"));
        assert!(has(b"defined\0"));
        assert!(!has(b"omitted\0"));
        assert_eq!(parse(&bytes).unwrap(), members);
    }
}
