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
use implib::def::ModuleDef;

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
    let machine = match machine.as_deref() {
        Some("i386:x86-64") => MachineTypes::AMD64,
        Some("i386") => MachineTypes::I386,
        Some("arm64" | "aarch64") => MachineTypes::ARM64,
        Some("arm") => MachineTypes::ARMNT,
        Some(m) => bail!("dlltool: unsupported machine `{m}`"),
        None => bail!("dlltool: missing -m <machine>"),
    };
    let text = std::fs::read_to_string(&def).with_context(|| format!("dlltool: {def}"))?;
    // implib's parser adds the C `_` prefix to undecorated names only for
    // i386, so parse as i386 only when that prefix is wanted. rustc passes
    // --no-leading-underscore and expects its names unchanged.
    let parse_as = if machine == MachineTypes::I386 && underscores {
        MachineType::I386
    } else {
        MachineType::AMD64
    };
    let module = ModuleDef::parse(&text, parse_as)
        .with_context(|| format!("dlltool: cannot parse {def}"))?;
    let exports: Vec<COFFShortExport> = module
        .exports
        .into_iter()
        .map(|e| COFFShortExport {
            name: e.name,
            ext_name: e.ext_name,
            symbol_name: Some(e.symbol_name).filter(|s| !s.is_empty()),
            import_name: Some(e.alias_target).filter(|s| !s.is_empty()),
            export_as: None,
            ordinal: e.ordinal,
            noname: e.no_name,
            data: e.data,
            private: e.private,
            constant: e.constant,
        })
        .collect();
    let dll = dll
        .or(Some(module.import_name).filter(|n| !n.is_empty()))
        .context("dlltool: missing -D <dll name>")?;
    let mut out = Cursor::new(Vec::new());
    ar_archive_writer::write_import_library(&mut out, &dll, &exports, machine, true, false, &[])
        .with_context(|| format!("dlltool: cannot write {lib}"))?;
    std::fs::write(&lib, out.into_inner()).with_context(|| format!("dlltool: {lib}"))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object::read::archive::ArchiveFile;

    fn symbols(machine: &str, extra: &[&str]) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("cp-dlltool-{}-{machine}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (def, lib) = (dir.join("k.def"), dir.join("k.lib"));
        std::fs::write(
            &def,
            "EXPORTS\nGetCurrentProcessId\nGetVersion @12 NONAME\n",
        )
        .unwrap();
        // What rustc passes for raw-dylib on *-windows-gnu.
        let mut args: Vec<OsString> = ["-d", def.to_str().unwrap(), "-D", "kernel32.dll"]
            .into_iter()
            .chain(["-l", lib.to_str().unwrap(), "-m", machine, "-f", "--32"])
            .chain(extra.iter().copied())
            .map(OsString::from)
            .collect();
        args.extend(["--temp-prefix", "kernel32.dll"].map(OsString::from));
        let _code = run(args).unwrap();
        let data = std::fs::read(&lib).unwrap();
        let archive = ArchiveFile::parse(&*data).unwrap();
        let mut out: Vec<String> = archive
            .symbols()
            .unwrap()
            .unwrap()
            .map(|s| String::from_utf8(s.unwrap().name().to_vec()).unwrap())
            .collect();
        out.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        out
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
