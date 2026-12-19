//! Symbol listings for build scripts, including jemalloc's `nm -a` probes.

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use object::read::SymbolSection;
use object::read::archive::ArchiveFile;
use object::read::coff::{ImageSymbol as _, ImportFile, ImportType};
use object::{
    Architecture, BinaryFormat, FileKind, Object, ObjectSection, ObjectSymbol, SectionKind,
    SymbolFlags, SymbolKind, elf,
};

const USAGE: &str = "usage: cargo portable nm [-agunpAP] [--defined-only] <file>...
  -a  include debug and section symbols     -g  external symbols only
  -u  undefined symbols only                -A  prefix each line with its file
  -n  sort by address                       -p  keep symbol table order
  -P  print name, type, value and size";

#[derive(Default)]
struct Options {
    all: bool,
    external: bool,
    undefined: bool,
    defined: bool,
    numeric: bool,
    no_sort: bool,
    prefix: bool,
    posix: bool,
}

pub fn run(args: Vec<OsString>) -> Result<ExitCode> {
    let mut opts = Options::default();
    let mut files = Vec::new();
    let mut args = crate::link::expand_response_files(args)?.into_iter();
    while let Some(arg) = args.next() {
        let flags = match arg.as_str() {
            "--" => {
                files.extend(args);
                break;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            "--version" | "-V" => {
                println!("cargo-portable nm {}", env!("CARGO_PKG_VERSION"));
                return Ok(ExitCode::SUCCESS);
            }
            "--defined-only" => {
                opts.defined = true;
                continue;
            }
            "--undefined-only" => "u",
            "--extern-only" => "g",
            "--debug-syms" => "a",
            "--numeric-sort" => "n",
            "--no-sort" => "p",
            "--print-file-name" => "A",
            s if s.starts_with("--") => bail!("nm: unsupported option {s}"),
            s if s.starts_with('-') && s.len() > 1 => &s[1..],
            _ => {
                files.push(arg);
                continue;
            }
        };
        for flag in flags.chars() {
            match flag {
                'a' => opts.all = true,
                'g' => opts.external = true,
                'u' => opts.undefined = true,
                'n' | 'v' => opts.numeric = true,
                'p' => opts.no_sort = true,
                'A' | 'o' => opts.prefix = true,
                'P' => opts.posix = true,
                'B' => opts.posix = false,
                _ => bail!("nm: unsupported option -{flag}"),
            }
        }
    }
    if files.is_empty() {
        bail!("{USAGE}");
    }
    let mut out = io::BufWriter::new(io::stdout().lock());
    for path in &files {
        let data = std::fs::read(path).with_context(|| format!("nm: {path}"))?;
        if data.starts_with(&object::archive::MAGIC) {
            let archive =
                ArchiveFile::parse(data.as_slice()).with_context(|| format!("nm: {path}"))?;
            if files.len() > 1 && !opts.prefix {
                writeln!(out, "\n{path}:")?;
            }
            for member in archive.members() {
                let member = member?;
                let bytes = member.data(data.as_slice())?;
                let name = String::from_utf8_lossy(member.name());
                let full = if opts.posix {
                    format!("{path}[{name}]")
                } else {
                    format!("{path}:{name}")
                };
                // Archives can contain metadata, but bitcode also carries symbols.
                if crate::archive::is_bitcode(bytes) {
                    bail!("nm: {full}: unsupported LLVM bitcode; use llvm-nm");
                }
                let Ok(kind) = FileKind::parse(bytes) else {
                    continue;
                };
                let label: &str = if opts.prefix { &full } else { &name };
                opts.list(bytes, kind, label, true, &mut out)
                    .with_context(|| format!("nm: {full}"))?;
            }
        } else {
            if crate::archive::is_bitcode(&data) {
                bail!("nm: {path}: unsupported LLVM bitcode; use llvm-nm");
            }
            let kind = FileKind::parse(data.as_slice()).with_context(|| format!("nm: {path}"))?;
            opts.list(&data, kind, path, files.len() > 1, &mut out)
                .with_context(|| format!("nm: {path}"))?;
        }
    }
    out.flush()?;
    Ok(ExitCode::SUCCESS)
}

type Row<'a> = (&'a [u8], char, Option<u64>, u64);

impl Options {
    fn list(
        &self,
        data: &[u8],
        kind: FileKind,
        label: &str,
        header: bool,
        out: &mut impl Write,
    ) -> Result<()> {
        if header && !self.prefix {
            writeln!(out, "\n{label}:")?;
        }
        if kind == FileKind::CoffImport {
            let import = ImportFile::parse(data)?;
            if self.undefined {
                return Ok(());
            }
            let kind = match import.import_type() {
                ImportType::Code => 'T',
                ImportType::Data => 'D',
                ImportType::Const => 'R',
            };
            let pointer = [b"__imp_".as_slice(), import.symbol()].concat();
            let mut rows = vec![(pointer.as_slice(), kind, Some(0), 0)];
            if import.import_type() != ImportType::Data {
                rows.push((import.symbol(), kind, Some(0), 0));
            }
            return self.print(rows, label, 8, false, out);
        }
        let file = object::File::parse(data)?;
        let width = if file.is_64() { 16 } else { 8 };
        let format = file.format();
        let macho = format == BinaryFormat::MachO;
        let mut rows = Vec::new();
        for sym in file.symbols() {
            if (self.external && sym.is_local())
                || (!self.all
                    && !macho
                    && matches!(sym.kind(), SymbolKind::File | SymbolKind::Section))
            {
                continue;
            }
            let section = sym
                .section_index()
                .map(|i| file.section_by_index(i))
                .transpose()?;
            let mut name = sym.name_bytes()?;
            if format == BinaryFormat::Coff && sym.kind() == SymbolKind::File {
                name = b".file";
            } else if name.is_empty()
                && sym.kind() == SymbolKind::Section
                && let Some(s) = &section
            {
                name = s.name_bytes()?;
            }
            if name.is_empty() {
                continue;
            }
            // Hide ELF mapping symbols and RISC-V's temporary relocation labels.
            if !self.all && format == BinaryFormat::Elf && sym.is_local() {
                let special = match file.architecture() {
                    Architecture::Arm | Architecture::Aarch64 => matches!(
                        name.split(|&b| b == b'.').next(),
                        Some(b"$a" | b"$t" | b"$d" | b"$x")
                    ),
                    Architecture::Riscv32 | Architecture::Riscv64 => {
                        name.starts_with(b"$x") || name.starts_with(b"$d") || name == b".L0 "
                    }
                    _ => false,
                };
                if special {
                    continue;
                }
            }
            // Mach-O represents tentative definitions as N_UNDF with a nonzero size.
            let common = sym.is_common() || (macho && sym.is_undefined() && sym.address() != 0);
            let undefined = sym.is_undefined() && !common;
            if (self.undefined && !undefined) || (self.defined && undefined) {
                continue;
            }
            let kind = if common {
                'C'
            } else {
                let section_kind = match section {
                    Some(s) if matches!(format, BinaryFormat::Elf | BinaryFormat::Coff) => {
                        let name = s.name_bytes()?;
                        if name.starts_with(b".debug_") || name.starts_with(b".debug$") {
                            Some(SectionKind::Debug)
                        } else if format == BinaryFormat::Coff && name.starts_with(b".idata") {
                            Some(SectionKind::Linker)
                        } else {
                            Some(s.kind())
                        }
                    }
                    other => other.map(|s| s.kind()),
                };
                symbol_type(format, &sym, section_kind)
            };
            // COFF absolute values are not section addresses in `object`.
            let value = if sym.section() == SymbolSection::Absolute {
                match &file {
                    object::File::Coff(f) => {
                        f.coff_symbol_table().symbol(sym.index())?.value().into()
                    }
                    object::File::CoffBig(f) => {
                        f.coff_symbol_table().symbol(sym.index())?.value().into()
                    }
                    _ => sym.address(),
                }
            } else if sym.is_common() {
                sym.size()
            } else if format == BinaryFormat::Elf
                && file.architecture() == Architecture::Arm
                && sym.kind() == SymbolKind::Text
            {
                // ARM ELF marks Thumb functions with bit zero of st_value.
                sym.address() & !1
            } else {
                sym.address()
            };
            let size = if format == BinaryFormat::Elf {
                sym.size()
            } else {
                0
            };
            rows.push((name, kind, (!undefined).then_some(value), size));
        }
        self.print(rows, label, width, macho, out)
    }

    fn print(
        &self,
        mut rows: Vec<Row<'_>>,
        label: &str,
        width: usize,
        macho: bool,
        out: &mut impl Write,
    ) -> Result<()> {
        if !self.no_sort {
            rows.sort_by_key(|&(name, _, value, _)| {
                (if self.numeric { value } else { None }, name)
            });
        }
        for (name, kind, value, size) in rows {
            if self.prefix {
                write!(out, "{label}: ")?;
            }
            if self.posix {
                out.write_all(name)?;
                writeln!(out, " {kind} {:x} {size:x}", value.unwrap_or(0))?;
            } else {
                if !(self.undefined && macho) {
                    match value {
                        Some(v) => write!(out, "{v:0width$x} ")?,
                        None => write!(out, "{:width$} ", "")?,
                    }
                    write!(out, "{kind} ")?;
                }
                out.write_all(name)?;
                writeln!(out)?;
            }
        }
        Ok(())
    }
}

fn symbol_type<'data>(
    format: BinaryFormat,
    sym: &impl ObjectSymbol<'data>,
    section: Option<SectionKind>,
) -> char {
    if let SymbolFlags::Elf { st_info, .. } = sym.flags()
        && st_info & 0xf == elf::STT_GNU_IFUNC
    {
        return 'i';
    }
    // Mach-O reports the section letter even for weak definitions.
    if sym.is_weak() && format != BinaryFormat::MachO {
        let data = format == BinaryFormat::Elf && sym.kind() == SymbolKind::Data;
        return match (data, sym.is_undefined()) {
            (true, true) => 'v',
            (true, false) => 'V',
            (false, true) => 'w',
            (false, false) => 'W',
        };
    }
    let kind = match section {
        None if sym.is_undefined() => 'U',
        None if sym.section() == SymbolSection::Absolute => 'A',
        None if sym.kind() == SymbolKind::File => {
            if format == BinaryFormat::Elf {
                'A'
            } else {
                'N'
            }
        }
        None => '?',
        Some(SectionKind::Text) => 'T',
        Some(SectionKind::Data) => 'D',
        Some(SectionKind::UninitializedData) => 'B',
        Some(_) if format == BinaryFormat::MachO => 'S',
        Some(SectionKind::Tls) => 'D',
        Some(SectionKind::UninitializedTls) => 'B',
        Some(SectionKind::ReadOnlyData | SectionKind::ReadOnlyString) => 'R',
        Some(SectionKind::Linker) => 'I',
        Some(SectionKind::Debug) => return 'N',
        Some(SectionKind::OtherString) => 'N',
        Some(_) => 'S',
    };
    if sym.is_local() {
        kind.to_ascii_lowercase()
    } else {
        kind
    }
}
