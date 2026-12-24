//! `dlltool` driver for `*-windows-gnu`. rustc runs `<arch>-w64-mingw32-dlltool`
//! (found on `PATH`) to make import libraries for `#[link(kind = "raw-dylib")]`,
//! which `windows-sys` 0.60 and later use. `implib` parses the module
//! definition and `ar_archive_writer` writes the import library the way
//! `llvm-dlltool` does, so no MinGW toolchain is needed.

use std::ffi::OsString;
use std::io::Cursor;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use ar_archive_writer::{COFFShortExport, MachineTypes};
use implib::MachineType;
use implib::def::{ModuleDef, ParseOptions};

pub fn run(args: Vec<OsString>) -> Result<ExitCode> {
    let args = crate::link::expand_response_files(args)?;
    let (mut def, mut dll, mut lib, mut machine) = (None, None, None, None);
    let mut underscores = true;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .with_context(|| format!("dlltool: {a} needs a value"))
        };
        match a.as_str() {
            "-d" | "--input-def" => def = Some(value()?),
            "-D" | "--dllname" => dll = Some(value()?),
            "-l" | "--output-lib" => lib = Some(value()?),
            "-m" | "--machine" => machine = Some(value()?),
            "--no-leading-underscore" => underscores = false,
            // rustc passes these for binutils' assembler and temporary files.
            "-f" | "--as-flags" | "--temp-prefix" => {
                value()?;
            }
            "--32" | "--64" => {}
            _ => bail!("dlltool: unsupported argument `{a}`"),
        }
    }
    let def = def.context("dlltool: missing -d <file.def>")?;
    let lib = lib.context("dlltool: missing -l <output.lib>")?;
    let (machine, coff_machine) = match machine.as_deref() {
        Some("i386:x86-64") => (MachineType::AMD64, MachineTypes::AMD64),
        Some("i386") => (MachineType::I386, MachineTypes::I386),
        Some("arm64" | "aarch64") => (MachineType::ARM64, MachineTypes::ARM64),
        Some("arm") => (MachineType::ARMNT, MachineTypes::ARMNT),
        Some(m) => bail!("dlltool: unsupported machine `{m}`"),
        None => bail!("dlltool: missing -m <machine>"),
    };
    let text = std::fs::read_to_string(&def).with_context(|| format!("dlltool: {def}"))?;
    let options = ParseOptions::new().add_underscores(underscores);
    let module = ModuleDef::parse_with_options(&text, machine, options)
        .with_context(|| format!("dlltool: cannot parse {def}"))?;
    let exports: Vec<_> = module
        .exports
        .into_iter()
        .map(COFFShortExport::from)
        .collect();
    let dll = dll
        .or(Some(module.import_name).filter(|n| !n.is_empty()))
        .context("dlltool: missing -D <dll name>")?;
    let mut out = Cursor::new(Vec::new());
    // Use the short COFF writer in MinGW mode so `_foo@4` imports `foo@4`.
    ar_archive_writer::write_import_library(
        &mut out,
        &dll,
        &exports,
        coff_machine,
        true,
        false,
        &[],
    )
    .with_context(|| format!("dlltool: cannot write {lib}"))?;
    std::fs::write(&lib, out.into_inner()).with_context(|| format!("dlltool: {lib}"))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::read::archive::ArchiveFile;
    use object::read::coff::{ImportFile, ImportName};

    fn import_library(machine: &str, extra: &[&str], text: &str) -> Result<Vec<u8>> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let (def, lib) = (dir.join("k.def"), dir.join("k.lib"));
        std::fs::write(&def, text)?;
        // What rustc passes for raw-dylib on *-windows-gnu.
        let mut args: Vec<OsString> = ["-d", def.to_str().unwrap(), "-D", "kernel32.dll"]
            .into_iter()
            .chain(["-l", lib.to_str().unwrap(), "-m", machine, "-f", "--32"])
            .chain(extra.iter().copied())
            .map(OsString::from)
            .collect();
        args.extend(["--temp-prefix", "kernel32.dll"].map(OsString::from));
        let _code = run(args)?;
        Ok(std::fs::read(lib)?)
    }

    fn symbols(machine: &str, extra: &[&str]) -> Vec<String> {
        let data = import_library(
            machine,
            extra,
            "EXPORTS\nGetCurrentProcessId\nGetVersion @12 NONAME\n",
        )
        .unwrap();
        let archive = ArchiveFile::parse(&*data).unwrap();
        let mut out: Vec<String> = archive
            .symbols()
            .unwrap()
            .unwrap()
            .map(|s| String::from_utf8(s.unwrap().name().to_vec()).unwrap())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn exportas_uses_the_exact_name_even_when_an_ordinal_export_matches() {
        let text = "EXPORTS\nrenamed EXPORTAS ExactDllName\nExactDllName @7 NONAME\n";
        for (machine, prefix) in [("i386:x86-64", ""), ("i386", "_")] {
            let data = import_library(machine, &[], text).unwrap();
            let archive = ArchiveFile::parse(&*data).unwrap();
            let imports: Vec<_> = archive
                .members()
                .filter_map(|m| ImportFile::parse(m.unwrap().data(&*data).unwrap()).ok())
                .map(|i| (i.symbol(), i.import()))
                .collect();
            assert_eq!(imports.len(), 2, "{imports:?}");
            assert!(imports.contains(&(
                format!("{prefix}renamed").as_bytes(),
                ImportName::Name(b"ExactDllName"),
            )));
            assert!(imports.contains(&(
                format!("{prefix}ExactDllName").as_bytes(),
                ImportName::Ordinal(7),
            )));
        }
    }

    #[test]
    fn reports_unterminated_quotes_in_export_targets() {
        for operator in ["==", "EXPORTAS"] {
            let text = format!("EXPORTS\nrenamed {operator} \"unfinished\nnext\n");
            let err = import_library("i386:x86-64", &[], &text).unwrap_err();
            assert_eq!(err.root_cause().to_string(), "unterminated quoted string");
        }
    }

    #[test]
    fn writes_the_symbols_rustc_links_against() {
        let has = |syms: &[String], name: &str| syms.iter().any(|s| s == name);
        let x64 = symbols("i386:x86-64", &["--no-leading-underscore"]);
        for name in [
            "GetCurrentProcessId",
            "__imp_GetCurrentProcessId",
            "GetVersion",
        ] {
            assert!(has(&x64, name), "{name} missing from {x64:?}");
        }
        // rustc's i686 names are already final: no C underscore is added.
        let x86 = symbols("i386", &["--no-leading-underscore"]);
        assert!(has(&x86, "__imp_GetCurrentProcessId"), "{x86:?}");
        assert!(!has(&x86, "_GetCurrentProcessId"), "{x86:?}");
        // Without the flag, i386 names get it, as with binutils.
        let x86 = symbols("i386", &[]);
        assert!(has(&x86, "__imp__GetCurrentProcessId"), "{x86:?}");
    }
}
