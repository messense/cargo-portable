//! Inspect Mach-O headers and load commands without resolving dependencies.

use std::fmt;

use anyhow::{Context, Result, bail};
use cross_sysroot::target::MacosVersion;
use object::read::macho::{FatArch, LoadCommandVariant, MachHeader, MachOFatFile, Nlist};
use object::{Endianness, FileKind, ReadRef, macho};
use serde_json::{Value, json};

use crate::UNIVERSAL2;
use cross_sysroot::{Libc, Target};

mod deployment;
pub(super) mod diff;

#[derive(Debug)]
pub struct Audit {
    pub slices: Vec<Slice>,
}

#[derive(Debug)]
pub struct Slice {
    pub arch: &'static str,
    pub min_macos: Option<MacosVersion>,
    pub dylibs: Vec<String>,
    pub rpaths: Vec<String>,
}

/// Import information alongside the original, independently constructible headers.
#[derive(Debug)]
pub struct DeploymentAudit {
    headers: Audit,
    imports: Vec<Imports>,
}

#[derive(Debug)]
struct Imports {
    imports: Vec<Requirement>,
    examined: Option<usize>,
}

#[derive(Debug)]
struct Requirement {
    library: usize,
    symbol: Option<&'static str>,
    since: MacosVersion,
    weak: bool,
}

#[derive(serde::Serialize)]
struct SliceReport<'a> {
    arch: &'static str,
    min_macos: Option<String>,
    dylibs: &'a [String],
    rpaths: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    import_audit: Option<ImportReport>,
}

#[derive(serde::Serialize)]
struct ImportReport {
    target: Option<String>,
    examined: Option<usize>,
    findings: Vec<Value>,
}

impl Slice {
    fn report(&self, import_audit: Option<ImportReport>) -> SliceReport<'_> {
        SliceReport {
            arch: self.arch,
            min_macos: self.min_macos.map(|v| v.to_string()),
            dylibs: &self.dylibs,
            rpaths: &self.rpaths,
            import_audit,
        }
    }

    fn baseline(&self, target: Option<&Target>) -> Option<MacosVersion> {
        let min = self.min_macos?;
        if let Some(t) = target {
            if t.libc != Libc::Darwin || (t.triple != UNIVERSAL2 && t.arch() != self.arch) {
                return None;
            }
            return Some(t.macos_version.unwrap_or(min));
        }
        Some(min)
    }
}

impl Audit {
    pub fn recognizes(bytes: &[u8]) -> bool {
        matches!(
            FileKind::parse(bytes),
            Ok(FileKind::MachO32 | FileKind::MachO64 | FileKind::MachOFat32 | FileKind::MachOFat64)
        )
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Ok(DeploymentAudit::read(bytes, false)?.headers)
    }

    pub fn errors(&self, target: Option<&Target>, deny_absolute_rpath: bool) -> Vec<String> {
        let mut errors = Vec::new();
        if deny_absolute_rpath {
            for slice in &self.slices {
                for path in &slice.rpaths {
                    if path.starts_with('/') {
                        errors.push(format!("{}: absolute rpath `{path}`", slice.arch));
                    }
                }
            }
        }
        let Some(target) = target else { return errors };
        if target.libc != Libc::Darwin {
            errors.push(format!(
                "Mach-O requires an *-apple-darwin target, not `{target}`"
            ));
            return errors;
        }
        let wanted: &[&str] = if target.triple == UNIVERSAL2 {
            &["aarch64", "x86_64"]
        } else {
            &[target.arch()]
        };
        for &arch in wanted {
            let mut matching = self.slices.iter().filter(|s| s.arch == arch).peekable();
            if matching.peek().is_none() {
                errors.push(format!("missing {arch} slice for `{target}`"));
            }
            if let Some(pin) = target.macos_version {
                for slice in matching {
                    match slice.min_macos {
                        Some(min) if min > pin => {
                            errors.push(format!("{arch} requires macOS {min}, newer than {pin}"))
                        }
                        None => errors.push(format!(
                            "{arch}: no macOS deployment version for `{target}`"
                        )),
                        _ => {}
                    }
                }
            }
        }
        errors
    }

    pub fn json(&self) -> Value {
        let slices: Vec<_> = self.slices.iter().map(|s| s.report(None)).collect();
        json!({"format": "macho", "slices": slices})
    }
}

pub fn hint_triple(target: &Target) -> &str {
    if std::env::var_os(cross_sysroot::env_vars::CARGO_PORTABLE_UNIVERSAL2).is_some() {
        UNIVERSAL2
    } else {
        &target.triple
    }
}

// ld64 links one architecture at a time. Read only the load commands and
// symbol data, not potentially large code and debug sections.
pub fn check_link(file: std::fs::File, target: &Target) -> Result<()> {
    let data = object::read::ReadCache::new(file);
    // --lto-emit-llvm can produce raw or wrapped bitcode instead of Mach-O.
    if matches!(
        data.read_bytes_at(0, 4),
        Ok(b"BC\xc0\xde" | b"\xde\xc0\x17\x0b")
    ) {
        return Ok(());
    }
    let (slice, imports) = thin(&data, None, true)?;
    anyhow::ensure!(
        slice.arch == target.arch(),
        "linker produced {} for `{target}`",
        slice.arch
    );
    let Some(min) = slice.baseline(Some(target)) else {
        return Ok(());
    };
    if let Some((since, symbol, provider)) = imports
        .strong_after(min)
        .filter_map(|i| Some((i.since, i.symbol?, &slice.dylibs[i.library])))
        .filter(|(_, _, path)| path.starts_with("/usr/lib/"))
        .max()
    {
        bail!(
            "{}: strong import {symbol} from {provider} has a deployment floor of macOS {since}, newer than {min}. Use `--target {}.{since}` or avoid the strong import.",
            slice.arch,
            hint_triple(target)
        );
    }
    Ok(())
}

impl DeploymentAudit {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::read(bytes, true)
    }

    fn read(bytes: &[u8], inspect_imports: bool) -> Result<Self> {
        let parsed = match FileKind::parse(bytes)? {
            FileKind::MachOFat32 => fat::<macho::FatArch32>(bytes, inspect_imports)?,
            FileKind::MachOFat64 => fat::<macho::FatArch64>(bytes, inspect_imports)?,
            _ => vec![thin(bytes, None, inspect_imports)?],
        };
        let (slices, imports) = parsed.into_iter().unzip();
        Ok(Self {
            headers: Audit { slices },
            imports,
        })
    }

    pub fn headers(&self) -> &Audit {
        &self.headers
    }

    pub fn warnings(&self, target: Option<&Target>) -> Vec<String> {
        let mut warnings = Vec::new();
        for (s, info) in self.headers.slices.iter().zip(&self.imports) {
            let Some(min) = s.baseline(target) else {
                continue;
            };
            for import in info.strong_after(min) {
                let provider = &s.dylibs[import.library];
                let name = import
                    .symbol
                    .unwrap_or_else(|| provider.rsplit('/').next().unwrap());
                warnings.push(format!(
                    "{}: {name} from {provider} may be unavailable on macOS {min} (deployment floor {})",
                    s.arch, import.since
                ));
            }
        }
        warnings
    }

    pub fn json_for_target(&self, target: Option<&Target>) -> Value {
        let mut slices = Vec::with_capacity(self.headers.slices.len());
        for (s, info) in self.headers.slices.iter().zip(&self.imports) {
            let baseline = s.baseline(target);
            let findings: Vec<_> = info
                .imports
                .iter()
                .filter(|i| baseline.is_some_and(|min| min < i.since))
                .map(|i| {
                    json!({"provider": s.dylibs[i.library], "symbol": i.symbol,
                        "since": i.since.to_string(), "weak": i.weak})
                })
                .collect();
            slices.push(s.report(Some(ImportReport {
                target: baseline.map(|v| v.to_string()),
                examined: info.examined,
                findings,
            })));
        }
        json!({"format":"macho", "slices":slices, "warnings":self.warnings(target)})
    }
}

impl fmt::Display for Audit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for s in &self.slices {
            writeln!(f, "  architecture: {} (Mach-O)", s.arch)?;
            match s.min_macos {
                Some(v) => writeln!(f, "  min macOS:    {v}")?,
                None => writeln!(f, "  min macOS:    unknown")?,
            }
            for (label, paths) in [("dylibs", &s.dylibs), ("rpaths", &s.rpaths)] {
                let list = if paths.is_empty() {
                    "none".into()
                } else {
                    paths.join(", ")
                };
                writeln!(f, "  {label}:       {list}")?;
            }
        }
        Ok(())
    }
}

fn fat<F: FatArch>(bytes: &[u8], inspect_imports: bool) -> Result<Vec<(Slice, Imports)>> {
    let file = MachOFatFile::<F>::parse(bytes)?;
    if file.arches().is_empty() {
        bail!("Mach-O fat header has no slices");
    }
    file.arches()
        .iter()
        .enumerate()
        .map(|(i, arch)| {
            thin(arch.data(bytes)?, Some(arch.cputype()), inspect_imports)
                .with_context(|| format!("invalid Mach-O slice {i}"))
        })
        .collect()
}

fn thin<'a>(
    bytes: impl ReadRef<'a>,
    cpu: Option<u32>,
    inspect_imports: bool,
) -> Result<(Slice, Imports)> {
    match FileKind::parse(bytes)? {
        FileKind::MachO32 => {
            read_slice::<macho::MachHeader32<Endianness>>(bytes, cpu, inspect_imports)
        }
        FileKind::MachO64 => {
            read_slice::<macho::MachHeader64<Endianness>>(bytes, cpu, inspect_imports)
        }
        _ => bail!("expected a thin Mach-O file"),
    }
}

fn read_slice<'a, H: MachHeader>(
    bytes: impl ReadRef<'a>,
    cpu: Option<u32>,
    inspect_imports: bool,
) -> Result<(Slice, Imports)> {
    let header = H::parse(bytes, 0)?;
    let endian = header.endian()?;
    let actual = header.cputype(endian);
    if cpu.is_some_and(|expected| expected != actual) {
        bail!("Mach-O architecture differs from fat header");
    }
    let arch = match actual {
        macho::CPU_TYPE_ARM64 => "aarch64",
        macho::CPU_TYPE_X86_64 => "x86_64",
        macho::CPU_TYPE_X86 => "x86",
        macho::CPU_TYPE_ARM => "arm",
        macho::CPU_TYPE_POWERPC => "powerpc",
        macho::CPU_TYPE_POWERPC64 => "powerpc64",
        _ => bail!("unsupported Mach-O CPU type {actual:#x}"),
    };
    let mut commands = header.load_commands(endian, bytes, 0)?;
    let mut min_macos = None;
    let mut dylibs = Vec::new();
    let mut weak_loads = Vec::new();
    let mut symtab = None;
    let mut dysymtab = None;
    let mut rpaths = Vec::new();
    while let Some(cmd) = commands.next()? {
        let path = |s| -> Result<String> {
            Ok(String::from_utf8_lossy(cmd.string(endian, s)?).into_owned())
        };
        let version = match cmd.variant()? {
            LoadCommandVariant::BuildVersion(b)
                if b.platform.get(endian) == macho::PLATFORM_MACOS =>
            {
                b.minos.get(endian)
            }
            LoadCommandVariant::VersionMin(v)
                if v.cmd.get(endian) == macho::LC_VERSION_MIN_MACOSX =>
            {
                v.version.get(endian)
            }
            LoadCommandVariant::Dylib(d) => {
                dylibs.push(path(d.dylib.name)?);
                if !inspect_imports {
                    continue;
                }
                let flags = cmd.dylib_use_flags(endian, d)?.unwrap_or(0);
                weak_loads.push(
                    cmd.cmd() == macho::LC_LOAD_WEAK_DYLIB
                        || flags & macho::DYLIB_USE_WEAK_LINK != 0,
                );
                continue;
            }
            LoadCommandVariant::Symtab(t) => {
                symtab = Some(t);
                continue;
            }
            LoadCommandVariant::Dysymtab(t) => {
                dysymtab = Some(t);
                continue;
            }
            LoadCommandVariant::Rpath(r) => {
                rpaths.push(path(r.path)?);
                continue;
            }
            _ => continue,
        };
        min_macos = min_macos.max(Some(MacosVersion(
            (version >> 16) as u16,
            (version >> 8) as u8,
            version as u8,
        )));
    }
    let mut imports = Vec::new();
    let mut examined = None;
    if inspect_imports && min_macos.is_some() {
        for (library, path) in dylibs.iter().enumerate() {
            imports.extend(Requirement::framework(library, path, weak_loads[library]));
        }
    }
    // Only two-level imports identify a provider. Every dependent dylib (including
    // weak loads) consumes an ordinal; LC_ID_DYLIB does not.
    if inspect_imports
        && min_macos.is_some()
        && header.flags(endian) & (macho::MH_TWOLEVEL | macho::MH_FORCE_FLAT) == macho::MH_TWOLEVEL
        && let (Some(symtab), Some(dynamic)) = (symtab, dysymtab)
    {
        let table = symtab.symbols::<H, _>(endian, bytes)?;
        let start = dynamic.iundefsym.get(endian) as usize;
        let count = dynamic.nundefsym.get(endian) as usize;
        anyhow::ensure!(
            start <= table.len() && count <= table.len() - start,
            "invalid Mach-O undefined symbol range"
        );
        let mut checked = 0;
        for sym in table.iter().skip(start).take(count) {
            let ordinal = sym.library_ordinal(endian);
            if sym.n_type() != macho::N_EXT | macho::N_UNDF
                // References to weak definitions use flat lookup even in a
                // two-level image. The recorded ordinal isn't authoritative.
                || sym.n_desc(endian) & macho::N_REF_TO_WEAK != 0
                || !(1..=macho::MAX_LIBRARY_ORDINAL).contains(&ordinal)
            {
                continue;
            }
            let library = usize::from(ordinal - 1);
            let path = dylibs
                .get(library)
                .context("invalid Mach-O library ordinal")?;
            checked += 1;
            let weak = weak_loads[library] || sym.n_desc(endian) & macho::N_WEAK_REF != 0;
            imports.extend(Requirement::symbol(library, path, weak, || {
                Ok(sym.name(endian, table.strings())?)
            })?);
        }
        examined = Some(checked);
    }
    Ok((
        Slice {
            arch,
            min_macos,
            dylibs,
            rpaths,
        },
        Imports { imports, examined },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal Mach-O executables so the audit tests also run without rustup targets.
    fn executable(cpu: u32, subtype: u32, commands: &[u32], count: u32) -> Vec<u8> {
        [
            macho::MH_MAGIC_64,
            cpu,
            subtype,
            macho::MH_EXECUTE,
            count,
            commands.len() as u32 * 4,
            0,
            0,
        ]
        .into_iter()
        .chain(commands.iter().copied())
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    fn load_dylib(commands: &mut Vec<u32>, path: &str) {
        let size = (path.len() + 1).next_multiple_of(8);
        commands.extend([macho::LC_LOAD_DYLIB, 24 + size as u32, 24, 0, 0, 0]);
        let mut name = path.as_bytes().to_vec();
        name.resize(size, 0);
        commands.extend(
            name.as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_le_bytes),
        );
    }

    fn sqlite_executable() -> Vec<u8> {
        let strings = b"\0_sqlite3_error_offset\0";
        let mut commands = vec![macho::LC_VERSION_MIN_MACOSX, 16, 0x0c0000, 0x0f0000];
        load_dylib(&mut commands, "/other");
        load_dylib(&mut commands, "/usr/lib/libsqlite3.dylib");
        let offset = 32 + commands.len() as u32 * 4 + 24 + 80;
        commands.extend([
            macho::LC_SYMTAB,
            24,
            offset,
            4,
            offset + 64,
            strings.len() as u32,
        ]);
        let mut dynamic = [0; 20];
        dynamic[0] = macho::LC_DYSYMTAB;
        dynamic[1] = 80;
        dynamic[7] = 4;
        commands.extend(dynamic);
        let mut bytes = executable(macho::CPU_TYPE_ARM64, 0, &commands, 5);
        bytes[24..28].copy_from_slice(&macho::MH_TWOLEVEL.to_le_bytes());
        let header = Audit::parse(&bytes).unwrap();
        assert_eq!(
            header.slices[0].dylibs,
            ["/other", "/usr/lib/libsqlite3.dylib"]
        );
        assert!(DeploymentAudit::parse(&bytes).is_err());
        for desc in [
            0x100,
            0x200,
            0x200 | macho::N_WEAK_REF,
            0x200 | macho::N_REF_TO_WEAK,
        ] {
            bytes.extend(1u32.to_le_bytes());
            bytes.extend([macho::N_EXT, 0]);
            bytes.extend(desc.to_le_bytes());
            bytes.extend(0u64.to_le_bytes());
        }
        bytes.extend(strings);
        bytes
    }

    #[test]
    fn import_floor_depends_on_provider_strength_and_pin() {
        let mut bytes = sqlite_executable();
        let audit = DeploymentAudit::parse(&bytes).unwrap();
        let warnings = audit.warnings(None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("_sqlite3_error_offset"));
        let report = audit.json_for_target(None);
        let imports = &report["slices"][0]["import_audit"];
        assert_eq!(imports["examined"], 3);
        assert_eq!(imports["findings"].as_array().unwrap().len(), 2);
        assert_eq!(imports["findings"][1]["weak"], true);
        let pin = Target::parse("aarch64-apple-darwin.13.0").unwrap();
        assert!(audit.warnings(Some(&pin)).is_empty());
        bytes[80..84].copy_from_slice(&macho::LC_LOAD_WEAK_DYLIB.to_le_bytes());
        let weak = DeploymentAudit::parse(&bytes).unwrap();
        assert!(weak.warnings(None).is_empty());
        let changes = diff::macho(&weak, &audit).unwrap();
        assert_eq!(changes.len(), 1);
        assert!(changes[0].regression);
        assert_eq!(changes[0].to["symbol"], "_sqlite3_error_offset");
        assert!(!diff::macho(&audit, &weak).unwrap()[0].regression);
    }

    #[test]
    fn diff_reports_a_higher_declaration_even_at_the_known_import_floor() {
        let mut bytes = sqlite_executable();
        let old = DeploymentAudit::parse(&bytes).unwrap();
        bytes[40..44].copy_from_slice(&0x0d0000u32.to_le_bytes());
        let new = DeploymentAudit::parse(&bytes).unwrap();
        let changes = diff::macho(&old, &new).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].field, "min_macos");
        assert!(changes[0].regression);
    }

    #[test]
    fn diff_checks_framework_loads_without_symbol_tables() {
        let mut commands = vec![macho::LC_VERSION_MIN_MACOSX, 16, 0x0a0f00, 0x0f0000];
        let parse = |commands: &[u32], count| {
            DeploymentAudit::parse(&executable(macho::CPU_TYPE_X86_64, 3, commands, count)).unwrap()
        };
        let old = parse(&commands, 1);
        load_dylib(
            &mut commands,
            "/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers",
        );
        let new = parse(&commands, 2);
        let changes = diff::macho(&old, &new).unwrap();
        let framework = changes.iter().find(|c| c.field == "system_import").unwrap();
        assert_eq!(framework.to["since"], "11.0");
        assert!(framework.regression);

        load_dylib(
            &mut commands,
            "/System/Library/Frameworks/ScreenCaptureKit.framework/Versions/A/ScreenCaptureKit",
        );
        let warnings = parse(&commands, 3).warnings(None);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("ScreenCaptureKit from") && w.contains("12.3"))
        );
    }

    #[test]
    fn diff_distinguishes_unknown_symbol_coverage_from_no_imports() {
        let mut bytes = sqlite_executable();
        let known = DeploymentAudit::parse(&bytes).unwrap();
        bytes[24..28].fill(0); // Flat namespace: the provider is unknown.
        let flat = DeploymentAudit::parse(&bytes).unwrap();
        for (old, new, available) in [(&known, &flat, false), (&flat, &known, true)] {
            let changes = diff::macho(old, new).unwrap();
            assert_eq!(changes.len(), 1, "{changes:?}");
            assert_eq!(changes[0].field, "symbol_imports_examined");
            assert_eq!(changes[0].from, !available);
            assert_eq!(changes[0].to, available);
            assert!(!changes[0].regression);
        }
    }

    #[test]
    fn checks_each_requested_slice_and_preserves_paths() {
        let x86 = executable(
            macho::CPU_TYPE_X86_64,
            3,
            &[macho::LC_VERSION_MIN_MACOSX, 16, 0x0a0f00, 0x0f0000],
            1,
        );
        let arm = executable(
            macho::CPU_TYPE_ARM64,
            0,
            &[
                macho::LC_BUILD_VERSION,
                24,
                macho::PLATFORM_MACOS,
                0x0d0001,
                0x0f0000,
                0,
                macho::LC_RPATH,
                16,
                12,
                u32::from_le_bytes(*b"/a\0\0"),
                macho::LC_LOAD_WEAK_DYLIB,
                32,
                24,
                0,
                0,
                0,
                u32::from_le_bytes(*b"/lib"),
                0,
            ],
            3,
        );
        let mut fat = fat_macho::FatWriter::new();
        fat.add(x86).unwrap();
        fat.add(arm).unwrap();
        let mut bytes = Vec::new();
        fat.write_to(&mut bytes).unwrap();
        let audit = Audit::parse(&bytes).unwrap();
        let target = Target::parse("universal2-apple-darwin.13.0").unwrap();
        assert_eq!(
            audit.errors(Some(&target), false),
            ["aarch64 requires macOS 13.0.1, newer than 13.0"]
        );
        assert_eq!(audit.errors(None, true), ["aarch64: absolute rpath `/a`"]);
        let intel = Target::parse("x86_64-apple-darwin.10.15").unwrap();
        assert!(audit.errors(Some(&intel), false).is_empty());
        assert_eq!(
            audit.json(),
            json!({"format":"macho", "slices":[
                {"arch":"x86_64", "min_macos":"10.15", "dylibs":[], "rpaths":[]},
                {"arch":"aarch64", "min_macos":"13.0.1", "dylibs":["/lib"], "rpaths":["/a"]}
            ]})
        );
        assert_eq!(
            DeploymentAudit::parse(&bytes)
                .unwrap()
                .json_for_target(Some(&intel)),
            json!({"format":"macho", "warnings":[], "slices":[
                {"arch":"x86_64", "min_macos":"10.15", "dylibs":[], "rpaths":[],
                 "import_audit":{"target":"10.15","examined":null,"findings":[]}},
                {"arch":"aarch64", "min_macos":"13.0.1", "dylibs":["/lib"], "rpaths":["/a"],
                 "import_audit":{"target":null,"examined":null,"findings":[]}}
            ]})
        );
        assert!(Audit::parse(&bytes[..32]).is_err());
    }

    #[test]
    fn ios_version_is_not_a_macos_minimum() {
        let bytes = executable(
            macho::CPU_TYPE_ARM64,
            0,
            &[
                macho::LC_BUILD_VERSION,
                24,
                macho::PLATFORM_IOS,
                0x0b0000,
                0x100000,
                0,
            ],
            1,
        );
        let audit = Audit::parse(&bytes).unwrap();
        let target = Target::parse("aarch64-apple-darwin.13.0").unwrap();
        assert!(audit.slices[0].min_macos.is_none());
        assert!(!audit.errors(Some(&target), false).is_empty());
    }
}
