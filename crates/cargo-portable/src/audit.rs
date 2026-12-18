//! `cargo portable audit`: read an ELF binary's architecture, interpreter,
//! direct dependencies, search paths and symbol versions, without
//! loading it or looking at the host's libraries.

use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Context, Result, bail};
use goblin::elf::{
    Elf,
    dynamic::{DT_VERNEED, DT_VERNEEDNUM, DT_VERSYM},
    header,
    program_header::{PT_DYNAMIC, PT_INTERP, PT_LOAD},
    section_header::{SHT_GNU_VERNEED, SHT_GNU_VERSYM},
    sym::STB_WEAK,
    symver::VER_FLG_WEAK,
};
use serde_json::{Value, json};

use crate::{GlibcVersion, Libc, Target, cross_sysroot::Bsd};

/// What `audit` reads from one ELF file.
#[derive(Debug)]
pub struct Audit {
    /// Rust's `target_arch` name for `e_machine`, such as `x86_64` or `arm`.
    pub arch: &'static str,
    pub is_64: bool,
    pub little_endian: bool,
    pub interpreter: Option<String>,
    requires_interpreter: bool,
    /// `DT_NEEDED` entries in order.
    pub needed: Vec<String>,
    /// Colon-separated search paths split into entries, in loader order.
    pub rpath: Vec<String>,
    pub runpath: Vec<String>,
    /// Every `GLIBC_*` version the file requires, oldest first.
    pub glibc: Vec<GlibcRequirement>,
    /// GLIBCXX, CXXABI, GCC and FreeBSD's FBSD_1.x requirements,
    /// independent of the glibc pin.
    pub runtime: Vec<RuntimeRequirement>,
}

#[derive(Debug)]
pub struct RuntimeRequirement {
    pub library: String,
    pub name: String,
    pub symbols: Vec<String>,
}

/// A `GLIBC_*` entry in `.gnu.version_r` and the symbols bound to it.
#[derive(Debug, PartialEq, Eq)]
pub struct GlibcRequirement {
    /// The library the version comes from, such as `libc.so.6`.
    pub library: String,
    /// The version name, such as `GLIBC_2.34` or `GLIBC_ABI_DT_RELR`.
    pub name: String,
    /// The oldest glibc that defines the version.
    pub glibc: GlibcVersion,
    /// The loader can leave these imports unresolved. Call sites may still need them.
    pub optional: bool,
    /// Imported symbols bound to the version, sorted.
    pub symbols: Vec<String>,
}

impl Audit {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if !bytes.starts_with(b"\x7fELF") {
            bail!("not an ELF file; audit reads Linux ELF binaries and shared libraries");
        }
        let elf = Elf::parse(bytes).context("failed to parse ELF")?;
        let mut interpreter = None;
        for ph in elf
            .program_headers
            .iter()
            .filter(|ph| ph.p_type == PT_INTERP)
        {
            if interpreter.is_some() {
                bail!("multiple ELF interpreter segments (PT_INTERP)");
            }
            let path = bytes.get(ph.file_range()).and_then(|data| {
                let path = std::ffi::CStr::from_bytes_until_nul(data).ok()?;
                path.to_str().ok().filter(|s| !s.is_empty())
            });
            interpreter = Some(
                path.context("invalid ELF interpreter (PT_INTERP)")?
                    .to_owned(),
            );
        }
        let str_at = |offset| elf.dynstrtab.get_at(offset).unwrap_or("").to_string();

        // Join version needs to imported symbols by version index (vna_other).
        let mut by_index = BTreeMap::new();
        let complete = loader_version_tables_match(&elf);
        if let Some(verneed) = &elf.verneed {
            // Goblin ends both iterators silently on truncated data. Check the
            // advertised counts and the terminating links before trusting them.
            let count = elf
                .section_headers
                .iter()
                .find(|s| s.sh_type == SHT_GNU_VERNEED)
                .context("missing ELF version need section")?
                .sh_info;
            if count == 0
                || elf
                    .dynamic
                    .iter()
                    .flat_map(|d| &d.dyns)
                    .any(|d| d.d_tag == DT_VERNEEDNUM && d.d_val != u64::from(count))
            {
                bail!("invalid ELF version need count");
            }
            let mut needs = verneed.iter();
            for i in 0..count {
                let need = needs.next().context("truncated ELF version need chain")?;
                if (need.vn_next == 0) != (i + 1 == count) || need.vn_cnt == 0 {
                    bail!("invalid ELF version need chain");
                }
                let mut auxiliaries = need.iter();
                for j in 0..need.vn_cnt {
                    let aux = auxiliaries
                        .next()
                        .context("truncated ELF version need auxiliary chain")?;
                    if (aux.vna_next == 0) != (j + 1 == need.vn_cnt) {
                        bail!("invalid ELF version need auxiliary chain");
                    }
                    let name = str_at(aux.vna_name);
                    let glibc = glibc_version(&name);
                    if glibc.is_some()
                        || name.starts_with("GLIBCXX_")
                        || name.starts_with("CXXABI_")
                        || name.starts_with("GCC_")
                        || freebsd_release(&name).is_some()
                    {
                        let req = RuntimeRequirement {
                            library: str_at(need.vn_file),
                            name,
                            symbols: Vec::new(),
                        };
                        // The loader checks version availability before resolving symbols.
                        // Weak symbols alone cannot relax a mandatory version check.
                        let index = aux.vna_other & 0x7fff;
                        let weak = complete
                            && index > 1
                            && aux.vna_flags & VER_FLG_WEAK != 0
                            && !req.name.starts_with("GLIBC_ABI_");
                        if by_index.insert(index, (glibc, req, weak)).is_some() {
                            bail!("ambiguous ELF version need index {index}");
                        }
                    }
                }
            }
        }
        if let Some(versym) = &elf.versym {
            for (i, sym) in elf.dynsyms.iter().enumerate() {
                let Some(v) = versym.get_at(i) else { continue };
                if let Some((_, req, weak)) = by_index.get_mut(&v.version()) {
                    // A copy relocation defines storage in the executable, but
                    // the loader still needs the provider's versioned symbol.
                    let name = str_at(sym.st_name);
                    *weak &= sym.st_shndx == 0 && sym.st_bind() == STB_WEAK && !name.is_empty();
                    req.symbols.push(name);
                }
            }
        }
        let mut glibc = Vec::new();
        let mut runtime = Vec::new();
        for (version, mut req, weak) in by_index.into_values() {
            req.symbols.sort();
            req.symbols.dedup();
            if let Some(version) = version {
                glibc.push(GlibcRequirement {
                    library: req.library,
                    name: req.name,
                    glibc: version,
                    optional: weak && !req.symbols.is_empty(),
                    symbols: req.symbols,
                });
            } else {
                runtime.push(req);
            }
        }
        glibc.sort_by(|a, b| (a.glibc, &a.name).cmp(&(b.glibc, &b.name)));
        runtime.sort_by(|a, b| (&a.name, &a.library).cmp(&(&b.name, &b.library)));

        let paths = |tags: &[&str]| {
            tags.iter()
                .flat_map(|s| s.split(':'))
                .map(str::to_owned)
                .collect()
        };

        Ok(Self {
            arch: elf_arch(elf.header.e_machine, elf.is_64),
            is_64: elf.is_64,
            little_endian: elf.little_endian,
            interpreter,
            // Goblin distinguishes PIE from shared objects using DF_1_PIE.
            // Static PIE can have a dynamic section without needing a loader.
            requires_interpreter: !elf.is_lib && !elf.libraries.is_empty(),
            needed: elf.libraries.iter().map(|s| s.to_string()).collect(),
            rpath: paths(&elf.rpaths),
            runpath: paths(&elf.runpaths),
            glibc,
            runtime,
        })
    }

    pub fn json(&self) -> Value {
        let requirements: Vec<_> = self.glibc.iter().map(|r| json!({
            "library": r.library, "name": r.name, "symbols": r.symbols, "optional": r.optional
        }))
            .chain(self.runtime.iter().map(|r| json!({"library": r.library, "name": r.name, "symbols": r.symbols})))
            .collect();
        json!({
            "format": "elf", "arch": self.arch, "bits": if self.is_64 {64} else {32},
            "endian": if self.little_endian {"little"} else {"big"},
            "interpreter": self.interpreter, "needed": self.needed,
            "rpath": self.rpath, "runpath": self.runpath,
            "min_glibc": self.min_glibc().map(|r| r.glibc.to_string()),
            "requirements": requirements,
        })
    }

    pub fn search_paths(&self) -> [(&'static str, &[String]); 2] {
        [("RPATH", &self.rpath), ("RUNPATH", &self.runpath)]
    }

    /// The oldest glibc that has every mandatory version in this file.
    pub fn min_glibc(&self) -> Option<&GlibcRequirement> {
        self.glibc.iter().rfind(|r| !r.optional)
    }

    pub fn warnings(&self, pin: GlibcVersion) -> impl Iterator<Item = String> + '_ {
        self.glibc.iter().filter(move |r| r.optional && r.glibc > pin).map(move |r| {
            format!("optional {} from {} exceeds glibc {pin} ({}); missing symbols may resolve to NULL, fallback safety is unknown", r.name, r.library, r.symbols.join(", "))
        })
    }

    /// Check the file against a Linux or BSD target: the architecture and
    /// interpreter must match, no FreeBSD symbol version may be newer than
    /// the release, and no mandatory glibc requirement may exceed the pin.
    /// Returns the glibc requirements that exceed it.
    pub fn check(&self, target: &Target) -> Result<Vec<&GlibcRequirement>> {
        if !target.is_elf() {
            bail!("ELF audit requires a Linux or BSD target, not `{target}`");
        }
        self.check_arch(target)?;
        if self.requires_interpreter || self.interpreter.is_some() {
            let expected = match target.libc {
                Libc::Glibc(_) => cross_sysroot::glibc::ldso(target)?.to_owned(),
                Libc::Bsd(os, ..) => cross_sysroot::bsd::ldso(os).to_owned(),
                _ => cross_sysroot::musl::ldso(target)?,
            };
            if self.interpreter.as_deref() != Some(&*expected) {
                bail!(
                    "ELF interpreter is {}, expected {expected} for `{target}`",
                    self.interpreter.as_deref().unwrap_or("missing")
                );
            }
        }
        if let Libc::Bsd(Bsd::FreeBsd, major, minor) = target.libc {
            let newer: Vec<_> = self
                .runtime
                .iter()
                .filter(|r| freebsd_release(&r.name).is_some_and(|release| release > major))
                .collect();
            if let Some(need) = newer.iter().filter_map(|r| freebsd_release(&r.name)).max() {
                let details: Vec<_> = newer
                    .iter()
                    .flat_map(|r| {
                        if r.symbols.is_empty() {
                            vec![format!("{} ({})", r.name, r.library)]
                        } else {
                            r.symbols
                                .iter()
                                .map(|sym| format!("{sym}@{} ({})", r.name, r.library))
                                .collect()
                        }
                    })
                    .collect();
                bail!(
                    "needs FreeBSD {need}.0, newer than {major}.{minor}, for\n{}",
                    details.join("\n")
                );
            }
        }
        let Libc::Glibc(pin) = target.libc else {
            return Ok(Vec::new());
        };
        Ok(self
            .glibc
            .iter()
            .filter(|r| !r.optional && r.glibc > pin)
            .collect())
    }

    /// Check an ELF object independently of its libc version requirements.
    pub fn check_arch(&self, target: &Target) -> Result<()> {
        let want = target_arch(target.arch());
        let big_endian = matches!(
            target.arch(),
            "s390x"
                | "powerpc"
                | "powerpc64"
                | "aarch64_be"
                | "mips"
                | "mips64"
                | "mipsisa32r6"
                | "mipsisa64r6"
        );
        let bits32 = matches!(want, "arm" | "x86" | "riscv32" | "mips" | "powerpc")
            || target.triple.ends_with("gnux32");
        if !target.is_elf()
            || self.arch != want
            || self.little_endian == big_endian
            || self.is_64 == bits32
        {
            bail!(
                "the file is {}, but `{target}` is {want}",
                self.arch_description()
            );
        }
        Ok(())
    }

    fn arch_description(&self) -> String {
        format!(
            "{} (ELF{}, {}-endian)",
            self.arch,
            if self.is_64 { 64 } else { 32 },
            if self.little_endian { "little" } else { "big" }
        )
    }
}

impl fmt::Display for Audit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "  architecture: {}", self.arch_description())?;
        writeln!(
            f,
            "  interpreter:  {}",
            self.interpreter.as_deref().unwrap_or("none")
        )?;
        let needed = if self.needed.is_empty() {
            "none".to_string()
        } else {
            self.needed.join(", ")
        };
        writeln!(f, "  needed:       {needed}")?;
        for (tag, paths) in self.search_paths() {
            if !paths.is_empty() {
                writeln!(f, "  {tag}: {}", paths.join(":"))?;
            }
        }
        for req in &self.runtime {
            writeln!(f, "  requires:     {} from {}", req.name, req.library)?;
        }
        for req in self.glibc.iter().filter(|r| r.optional) {
            writeln!(
                f,
                "  optional:     {} from {}: {}",
                req.name,
                req.library,
                req.symbols.join(", ")
            )?;
        }
        match self.min_glibc() {
            Some(r) => writeln!(
                f,
                "  min glibc:    {} ({} from {})",
                r.glibc, r.name, r.library
            ),
            None => writeln!(
                f,
                "  min glibc:    none (no mandatory GLIBC_* version requirements)"
            ),
        }
    }
}

/// One line per symbol, `pthread_create@GLIBC_2.34 (libc.so.6)`, or one line
/// for the version itself when no symbol uses it.
impl fmt::Display for GlibcRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.symbols.is_empty() {
            write!(f, "{} ({}", self.name, self.library)?;
            if !self.name.ends_with(&self.glibc.to_string()) {
                write!(f, ", glibc {}", self.glibc)?;
            }
            return f.write_str(")");
        }
        for (i, sym) in self.symbols.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{sym}@{} ({})", self.name, self.library)?;
        }
        Ok(())
    }
}

fn matches_load(elf: &Elf<'_>, addr: u64, offset: u64, size: u64) -> bool {
    let Some(end) = addr.checked_add(size) else {
        return false;
    };
    let mut loads = elf.program_headers.iter().filter(|p| {
        p.p_type == PT_LOAD && p.p_vaddr < end && addr < p.p_vaddr.saturating_add(p.p_memsz)
    });
    let Some(load) = loads.next() else {
        return false;
    };
    let Some(delta) = addr.checked_sub(load.p_vaddr) else {
        return false;
    };
    loads.next().is_none()
        && load.p_offset.checked_add(delta) == Some(offset)
        && end - load.p_vaddr <= load.p_filesz.min(load.p_memsz)
}

// Goblin reads PT_DYNAMIC and the version sections at file offsets. Only
// relax requirements if the loader maps those same bytes at their addresses.
fn loader_version_tables_match(elf: &Elf<'_>) -> bool {
    let Some(dynamic) = &elf.dynamic else {
        return false;
    };
    let mut segments = elf
        .program_headers
        .iter()
        .filter(|p| p.p_type == PT_DYNAMIC);
    let Some(segment) = segments.next() else {
        return false;
    };
    if segments.next().is_some()
        || segment.p_filesz > segment.p_memsz
        || !matches_load(elf, segment.p_vaddr, segment.p_offset, segment.p_filesz)
    {
        return false;
    }
    let tag = |kind| {
        let mut entries = dynamic.dyns.iter().filter(|d| d.d_tag == kind);
        let value = entries.next()?.d_val;
        entries.next().is_none().then_some(value)
    };
    for (kind, pointer) in [(SHT_GNU_VERSYM, DT_VERSYM), (SHT_GNU_VERNEED, DT_VERNEED)] {
        let mut sections = elf.section_headers.iter().filter(|s| s.sh_type == kind);
        let (Some(section), Some(addr)) = (sections.next(), tag(pointer)) else {
            return false;
        };
        if sections.next().is_some()
            || section.sh_addr != addr
            || !matches_load(elf, addr, section.sh_offset, section.sh_size)
        {
            return false;
        }
        if kind == SHT_GNU_VERSYM && section.sh_size != elf.dynsyms.len() as u64 * 2 {
            return false;
        }
        if kind == SHT_GNU_VERNEED && tag(DT_VERNEEDNUM) != Some(section.sh_info.into()) {
            return false;
        }
    }
    true
}

/// The glibc release a version name implies: `GLIBC_2.17` is 2.17, and
/// `GLIBC_ABI_DT_RELR` (linked with `-z pack-relative-relocs`) is 2.36.
/// `GLIBC_PRIVATE` and other names imply no release.
fn glibc_version(name: &str) -> Option<GlibcVersion> {
    if name == "GLIBC_ABI_DT_RELR" {
        return Some(GlibcVersion::new(2, 36, 0));
    }
    name.strip_prefix("GLIBC_")?.parse().ok()
}

/// The FreeBSD release that introduced a symbol version: `FBSD_1.x`
/// first appeared in FreeBSD x+7.
fn freebsd_release(name: &str) -> Option<u8> {
    name.strip_prefix("FBSD_1.")?
        .parse::<u8>()
        .ok()?
        .checked_add(7)
}

/// Rust's `target_arch` for an ELF `e_machine`.
fn elf_arch(machine: u16, is_64: bool) -> &'static str {
    match machine {
        header::EM_X86_64 => "x86_64",
        header::EM_386 => "x86",
        header::EM_AARCH64 => "aarch64",
        header::EM_MIPS if is_64 => "mips64",
        header::EM_MIPS => "mips",
        header::EM_ARM => "arm",
        header::EM_PPC => "powerpc",
        header::EM_PPC64 => "powerpc64",
        header::EM_S390 => "s390x",
        header::EM_RISCV if is_64 => "riscv64",
        header::EM_RISCV => "riscv32",
        header::EM_LOONGARCH => "loongarch64",
        other => header::machine_to_str(other),
    }
}

/// Rust's `target_arch` for the architecture part of a glibc target triple.
fn target_arch(arch: &str) -> &str {
    match arch {
        "i586" | "i686" => "x86",
        "armv5te" | "armv7" | "thumbv7neon" => "arm",
        "powerpc64le" => "powerpc64",
        "aarch64_be" => "aarch64",
        "mipsel" | "mipsisa32r6" | "mipsisa32r6el" => "mips",
        "mips64el" | "mipsisa64r6" | "mipsisa64r6el" => "mips64",
        "riscv32gc" => "riscv32",
        "riscv64gc" | "riscv64a23" => "riscv64",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glibc_version_names() {
        assert_eq!(
            glibc_version("GLIBC_2.2.5"),
            Some(GlibcVersion::new(2, 2, 5))
        );
        assert_eq!(
            glibc_version("GLIBC_2.34"),
            Some(GlibcVersion::new(2, 34, 0))
        );
        assert_eq!(
            glibc_version("GLIBC_ABI_DT_RELR"),
            Some(GlibcVersion::new(2, 36, 0))
        );
        assert_eq!(glibc_version("GLIBC_PRIVATE"), None);
        assert_eq!(glibc_version("GCC_3.0"), None);
    }

    #[test]
    fn freebsd_version_names() {
        assert_eq!(freebsd_release("FBSD_1.0"), Some(7));
        assert_eq!(freebsd_release("FBSD_1.8"), Some(15));
        assert_eq!(freebsd_release("FBSD_PRIVATE_1.0"), None);
        assert_eq!(freebsd_release("GLIBC_2.17"), None);
    }
}
