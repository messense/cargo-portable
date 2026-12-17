//! Static archives with a symbol index, for any object format, so neither
//! `ar`, `llvm-ar`, nor `lib.exe` is needed.

use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result};
use ar_archive_writer::{ArchiveKind, DEFAULT_OBJECT_READER, NewArchiveMember};
use object::read::archive::ArchiveFile;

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
            NewArchiveMember::new(data.as_slice(), &DEFAULT_OBJECT_READER, name.clone())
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
