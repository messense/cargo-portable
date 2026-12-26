//! Wrapper targets pin the writer. Standalone tools instead preserve the
//! archive index format and inspect member bytes, never host or file names.
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::ar::{self, Kind};
use object::read::archive::{ArchiveFile, ArchiveKind};
use object::{BinaryFormat, FileKind, Object, ObjectSymbol};

#[derive(Clone, Copy)]
pub(super) enum Format {
    Pinned(Kind),
    Standalone(Option<Kind>),
}

impl Format {
    // ar::parse returns lossy UTF-8 names. Don't silently rename members
    // when rebuilding a standalone archive or merging libraries.
    pub(super) fn parse(self, data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
        if matches!(self, Self::Standalone(_)) {
            let archive = ArchiveFile::parse(data)?;
            ensure!(!archive.is_thin(), "thin archives are unsupported");
            for member in archive.members() {
                std::str::from_utf8(member?.name()).context("non-UTF-8 archive member name")?;
            }
        }
        ar::parse(data)
    }

    pub(super) fn read(&mut self, path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
        let Self::Standalone(requested) = self else {
            return ar::read(path);
        };
        let data = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let archive = ArchiveFile::parse(data.as_slice())?;
        let existing = match archive.kind() {
            ArchiveKind::Gnu | ArchiveKind::Gnu64 => Some(Kind::Gnu),
            ArchiveKind::Bsd | ArchiveKind::Bsd64 => Some(Kind::Darwin),
            ArchiveKind::Coff => Some(Kind::Coff),
            ArchiveKind::Unknown => None,
            other => bail!("unsupported archive format {other:?}"),
        };
        if let Some(kind) = existing {
            ensure!(
                requested.is_none_or(|k| k == kind),
                "--format conflicts with existing {kind:?} archive"
            );
            *requested = Some(kind);
        }
        self.parse(&data)
    }

    pub(super) fn write(self, path: &Path, members: &[(String, Vec<u8>)]) -> Result<()> {
        let requested = match self {
            Self::Pinned(kind) => return ar::write(path, members, kind),
            Self::Standalone(requested) => requested,
        };
        ensure!(
            requested != Some(Kind::Coff) || members.len() <= 0xfffe,
            "COFF archives support at most 65534 members"
        );
        // A bare archive signature has no index to rebuild. Keep it intact
        // on ranlib and when deleting the last member of an unindexed file.
        if members.is_empty() && requested.is_none() && path.try_exists()? {
            return ar::write(path, members, Kind::Gnu);
        }
        let mut format = None;
        for (name, bytes) in members {
            let bytes = bytes.as_slice();
            let current = if super::is_bitcode(bytes) {
                bail!("{name}: use llvm-ar for LLVM bitcode")
            } else if bytes.starts_with(b"\0asm") {
                bail!("{name}: use llvm-ar for WebAssembly")
            } else if FileKind::parse(bytes) == Ok(FileKind::CoffImport) {
                let import = object::read::coff::ImportFile::parse(bytes)?;
                if import.sub_architecture() == Some(object::SubArchitecture::Arm64EC) {
                    ensure!(
                        !import.symbol().is_empty() && std::str::from_utf8(import.symbol()).is_ok(),
                        "{name}: invalid ARM64EC import symbol"
                    );
                }
                BinaryFormat::Coff
            } else {
                let object = object::File::parse(bytes)
                    .with_context(|| format!("{name}: unsupported object format"))?;
                ensure!(
                    object.kind() == object::ObjectKind::Relocatable,
                    "{name}: expected a relocatable object"
                );
                // The writer assumes that indexed symbols have valid names.
                // Parsing the object alone does not resolve string offsets.
                for symbol in object
                    .symbols()
                    .filter(|s| s.is_global() && !s.is_undefined())
                {
                    symbol
                        .name_bytes()
                        .with_context(|| format!("{name}: invalid symbol name"))?;
                }
                object.format()
            };
            ensure!(
                format.replace(current).is_none_or(|old| old == current),
                "{name}: mixed object formats"
            );
        }
        let kind = match (format, requested) {
            (None, Some(kind)) => kind,
            (None, None) => bail!("empty archive: specify --format=gnu, darwin or coff"),
            (Some(BinaryFormat::Elf), None | Some(Kind::Gnu)) => Kind::Gnu,
            (Some(BinaryFormat::MachO), None | Some(Kind::Darwin)) => Kind::Darwin,
            (Some(BinaryFormat::Coff), Some(kind @ (Kind::Gnu | Kind::Coff))) => kind,
            (Some(BinaryFormat::Coff), None) => {
                bail!("COFF object: use --format=gnu for MinGW or --format=coff for MSVC")
            }
            (Some(other), _) => {
                bail!("{other:?} objects are incompatible with this archive format")
            }
        };
        if kind != Kind::Darwin {
            for (name, _) in members {
                // ar_archive_writer 0.5.5 pads inline names to 16 characters
                // instead of bytes. Longer names use a separate string table.
                ensure!(
                    name.is_ascii() || name.len() >= 16 || name.contains('/'),
                    "{name}: short non-ASCII archive names are unsupported; rename the file or use llvm-ar"
                );
            }
        }
        // The writer falls back to GNU64 when COFF member offsets overflow.
        let data = ar::encode(members, kind)?;
        if kind == Kind::Coff {
            ensure!(
                ArchiveFile::parse(data.as_slice())?.kind() == ArchiveKind::Coff,
                "archive exceeds COFF format limits"
            );
        }
        fs::write(path, data).with_context(|| format!("failed to write {}", path.display()))
    }
}
