//! Linux fallback for Darwin's static librarian, shared by xcrun and libtool.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::ar;
use fat_macho::FatWriter;
use goblin::mach::constants::cputype::{get_arch_from_flag, get_arch_name_from_types};
use object::read::macho::{FatArch, MachHeader, MachOFatFile};
use object::{FileKind, Object, ObjectKind, macho};

pub fn run(args: Vec<OsString>) -> Result<ExitCode> {
    let args = crate::link::expand_response_files(args)?;
    let mut args = args.iter().map(String::as_str);
    let mut static_mode = false;
    let mut out = None;
    let mut inputs = Vec::new();
    let mut dirs = Vec::new();
    let mut libs = Vec::new();
    let mut list = None;
    let mut builder = Builder::default();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("libtool: missing argument to {arg}"))
        };
        match arg {
            "-static" => static_mode = true,
            "-D" => {} // Darwin archives are deterministic by default.
            "-o" => {
                ensure!(out.is_none(), "libtool: multiple outputs");
                out = Some(value()?);
            }
            "-filelist" => list = Some(value()?),
            "-arch_only" => {
                let name = value()?;
                let (cpu, subtype) = get_arch_from_flag(match name {
                    "armv5e" => "armv5",
                    "arm64_32" => "arm64_32_v8",
                    _ => name,
                })
                .with_context(|| format!("libtool: invalid architecture '{name}'"))?;
                builder.only = Some(architecture(cpu, subtype));
            }
            "-no_warning_for_no_symbols" => builder.quiet_symbols = true,
            "-warnings_as_errors" => builder.fatal_warnings = true,
            "-L" => dirs.push(value()?),
            "-l" => libs.push(value()?),
            s if s.starts_with("-L") => dirs.push(&s[2..]),
            s if s.starts_with("-l") => libs.push(&s[2..]),
            s if s.starts_with('-') => bail!("libtool: install llvm-libtool-darwin for `{s}`"),
            _ => inputs.push(PathBuf::from(arg)),
        }
    }
    ensure!(static_mode, "libtool: -static is required");
    let out = out.context("libtool: missing -o output")?;

    // LLVM appends libraries after positional inputs, then the file list.
    dirs.extend(["/lib", "/usr/lib", "/usr/local/lib"]);
    for lib in libs {
        let name = if lib.ends_with(".o") {
            lib.to_owned()
        } else {
            format!("lib{lib}.a")
        };
        let path = dirs
            .iter()
            .map(|dir| Path::new(dir).join(&name))
            .find(|path| path.is_file())
            .with_context(|| format!("libtool: cannot locate file '{name}'"))?;
        inputs.push(path);
    }
    if let Some(list) = list {
        read_file_list(list, &mut inputs)?;
    }
    ensure!(!inputs.is_empty(), "libtool: no inputs");
    for path in inputs {
        builder
            .add(&path)
            .with_context(|| format!("libtool: {}", path.display()))?;
    }
    builder.write(Path::new(out))?;
    Ok(ExitCode::SUCCESS)
}

fn read_file_list(spec: &str, inputs: &mut Vec<PathBuf>) -> Result<()> {
    // cc-rs writes literal Unix paths, and uses a trailing comma for no prefix.
    let (file, dir) = spec.rsplit_once(',').unwrap_or((spec, ""));
    let mut bytes = Vec::new();
    if file == "-" {
        io::stdin().read_to_end(&mut bytes)?;
    } else {
        bytes = fs::read(file).with_context(|| format!("libtool: file list '{file}'"))?;
    }
    ensure!(!bytes.is_empty(), "libtool: file list '{file}' is empty");
    for line in bytes
        .strip_suffix(b"\n")
        .unwrap_or(&bytes)
        .split(|&c| c == b'\n')
    {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        ensure!(!line.is_empty(), "libtool: empty filename in '{file}'");
        inputs.push(Path::new(dir).join(OsStr::from_bytes(line)));
    }
    Ok(())
}

// Match Darwin's architecture identity, not object::Architecture, which
// collapses arm64e into arm64 and x86_64h into x86_64.
type Arch = (u32, u32);

fn architecture(cpu: u32, subtype: u32) -> Arch {
    let subtype = subtype & !macho::CPU_SUBTYPE_MASK;
    match cpu {
        macho::CPU_TYPE_ARM64 if subtype == macho::CPU_SUBTYPE_ARM64_V8 => (cpu, 0),
        macho::CPU_TYPE_ARM
        | macho::CPU_TYPE_ARM64
        | macho::CPU_TYPE_ARM64_32
        | macho::CPU_TYPE_X86_64 => (cpu, subtype),
        macho::CPU_TYPE_X86 => (cpu, macho::CPU_SUBTYPE_I386_ALL),
        _ => (cpu, 0),
    }
}

#[derive(Default)]
struct Builder {
    only: Option<Arch>,
    quiet_symbols: bool,
    fatal_warnings: bool,
    groups: BTreeMap<Arch, Vec<(String, Vec<u8>)>>,
}

impl Builder {
    fn add(&mut self, path: &Path) -> Result<()> {
        let name = path
            .file_name()
            .context("missing file name")?
            .to_string_lossy();
        let data = fs::read(path)?;
        match FileKind::parse(data.as_slice()) {
            Ok(FileKind::MachOFat32) => self.fat::<macho::FatArch32>(&name, &data),
            Ok(FileKind::MachOFat64) => self.fat::<macho::FatArch64>(&name, &data),
            _ => self.slice(&name, Cow::Owned(data)),
        }
    }

    fn fat<F: FatArch>(&mut self, name: &str, data: &[u8]) -> Result<()> {
        let fat = MachOFatFile::<F>::parse(data)?;
        ensure!(!fat.arches().is_empty(), "empty universal binary");
        for arch in fat.arches() {
            self.slice(name, Cow::Borrowed(arch.data(data)?))?;
        }
        Ok(())
    }

    fn slice(&mut self, name: &str, data: Cow<'_, [u8]>) -> Result<()> {
        if data.starts_with(&object::archive::MAGIC) {
            for (name, bytes) in ar::parse(&data)? {
                self.member(name, bytes)?;
            }
            Ok(())
        } else {
            self.member(name.to_owned(), data.into_owned())
        }
    }

    fn member(&mut self, name: String, data: Vec<u8>) -> Result<()> {
        if data.starts_with(b"BC\xc0\xde") || data.starts_with(b"\xde\xc0\x17\x0b") {
            bail!("{name}: install llvm-libtool-darwin for LLVM bitcode");
        }
        let file = object::File::parse(data.as_slice())
            .with_context(|| format!("expected a Mach-O object: {name}"))?;
        ensure!(
            file.kind() == ObjectKind::Relocatable,
            "expected a Mach-O object: {name}"
        );
        let arch = match &file {
            object::File::MachO32(f) => architecture(
                f.macho_header().cputype(f.endian()),
                f.macho_header().cpusubtype(f.endian()),
            ),
            object::File::MachO64(f) => architecture(
                f.macho_header().cputype(f.endian()),
                f.macho_header().cpusubtype(f.endian()),
            ),
            _ => bail!("expected a Mach-O object: {name}"),
        };
        if self.only.is_some_and(|wanted| wanted != arch) {
            return Ok(());
        }
        if !self.quiet_symbols && file.symbols().next().is_none() {
            let cpu = get_arch_name_from_types(arch.0, arch.1).unwrap_or("unknown");
            self.warn(format!("{name} has no symbols for architecture {cpu}"))?;
        }
        self.groups.entry(arch).or_default().push((name, data));
        Ok(())
    }

    fn warn(&self, message: String) -> Result<()> {
        ensure!(!self.fatal_warnings, "libtool: {message}");
        eprintln!("libtool: warning: {message}");
        Ok(())
    }

    fn write(self, out: &Path) -> Result<()> {
        ensure!(
            self.only.is_none() || !self.groups.is_empty(),
            "libtool: no objects matching -arch_only"
        );
        for members in self.groups.values() {
            let mut names = HashSet::new();
            for (name, _) in members {
                if !names.insert(name) {
                    self.warn(format!("file '{name}' was specified multiple times"))?;
                }
            }
        }
        if self.groups.len() <= 1 {
            let members = self.groups.into_values().next().unwrap_or_default();
            return ar::write(out, &members, ar::Kind::Darwin);
        }
        let mut fat = FatWriter::new();
        for members in self.groups.into_values() {
            fat.add(ar::encode(&members, ar::Kind::Darwin)?)?;
        }
        // FatWriter::write_to_file marks binaries executable, unlike archives.
        fat.write_to(&mut fs::File::create(out)?)
            .with_context(|| format!("failed to write {}", out.display()))
    }
}
