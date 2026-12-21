//! Static archives with a symbol index, for any object format, so neither
//! `ar`, `llvm-ar`, nor `lib.exe` is needed.

use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result};
use ar_archive_writer::{ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember, ObjectReader};
use object::read::archive::ArchiveFile;
use object::{LittleEndian, Object, ObjectSymbol, pe};

// The default reader indexes weak EC anti-dependencies as definitions. They
// are fallback thunks: advertising them hides the actual CRT import from LLD.
const EC_READER: ObjectReader = ObjectReader {
    get_symbols: |data, emit| {
        let file =
            object::read::coff::CoffFile::<&[u8]>::parse(data).map_err(std::io::Error::other)?;
        for symbol in file
            .symbols()
            .filter(|s| s.is_global() && !s.is_undefined())
        {
            if symbol.is_weak() {
                let aux = file
                    .coff_symbol_table()
                    .aux_weak_external(symbol.index())
                    .map_err(std::io::Error::other)?;
                if aux.weak_search_type.get(LittleEndian) == pe::IMAGE_WEAK_EXTERN_ANTI_DEPENDENCY {
                    continue;
                }
            }
            emit(symbol.name_bytes().map_err(std::io::Error::other)?)?;
        }
        Ok(true)
    },
    ..DEFAULT_OBJECT_READER
};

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
    archive
        .members()
        .map(|m| {
            let m = m?;
            let name = String::from_utf8_lossy(m.name()).into_owned();
            Ok((name, m.data(data)?.to_vec()))
        })
        .collect()
}
