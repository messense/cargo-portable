//! A .lib may contain static code, even alongside genuine imports.
use anyhow::{Context, Result, ensure};
use object::{
    Architecture, Object, ObjectSection,
    read::coff::{CoffFile, ImportFile},
};

// Only pass known Windows SDK names through. Missing package libraries must
// still fail during projection, before the linker searches the host.
pub(super) fn system_library(lib: &str) -> bool {
    matches!(
        lib.to_ascii_lowercase().as_str(),
        "kernel32"
            | "user32"
            | "gdi32"
            | "advapi32"
            | "crypt32"
            | "bcrypt"
            | "psapi"
            | "iphlpapi"
            | "userenv"
            | "ws2_32"
            | "dbghelp"
            | "ole32"
            | "shell32"
    )
}

pub(super) fn check(bytes: &[u8], machine: Architecture) -> Result<()> {
    let mut dll = None;
    let mut descriptor = None;
    for (_, data) in crate::ar::parse(bytes)? {
        if let Ok(import) = ImportFile::parse(data.as_slice()) {
            ensure!(
                import.architecture() == machine && import.sub_architecture().is_none(),
                "expected {machine:?} imports"
            );
            let name = std::str::from_utf8(import.dll())?;
            ensure!(
                super::archive::safe(name)
                    && !name.contains('/')
                    && name.to_ascii_lowercase().ends_with(".dll"),
                "invalid DLL name {name}"
            );
            ensure!(
                dll.get_or_insert_with(|| name.to_owned())
                    .eq_ignore_ascii_case(name),
                "mixed DLL imports"
            );
            continue;
        }
        // MSVC emits ordinary COFF members for the import descriptor and
        // terminators. They must not contribute executable code or directives.
        let file: CoffFile<'_> = CoffFile::parse(data.as_slice())?;
        ensure!(
            file.architecture() == machine && file.sub_architecture().is_none(),
            "expected {machine:?} descriptor"
        );
        for section in file.sections() {
            match section.name()? {
                ".idata$2" | ".idata$3" | ".idata$4" | ".idata$5" | ".debug$S" => (),
                ".idata$6" => {
                    let name = std::str::from_utf8(section.data()?)?.trim_end_matches('\0');
                    ensure!(
                        descriptor.replace(name.to_owned()).is_none(),
                        "multiple import descriptors"
                    );
                }
                s => anyhow::bail!("unsupported section {s} in import library"),
            }
        }
    }
    ensure!(
        dll.context("no COFF imports")?
            .eq_ignore_ascii_case(&descriptor.context("missing DLL descriptor")?),
        "DLL descriptor disagrees with imports"
    );
    Ok(())
}

#[test]
fn imports_must_match_the_target_and_descriptor() -> Result<()> {
    use ar_archive_writer::{COFFShortExport, MachineTypes, write_import_library};
    let mut lib = std::io::Cursor::new(Vec::new());
    let export = COFFShortExport {
        name: "example".into(),
        ext_name: None,
        symbol_name: None,
        import_name: None,
        export_as: None,
        ordinal: 0,
        noname: false,
        data: false,
        private: false,
        constant: false,
    };
    write_import_library(
        &mut lib,
        "demo.dll",
        &[export],
        MachineTypes::AMD64,
        false,
        false,
        &[],
    )?;
    let mut bytes = lib.into_inner();
    check(&bytes, Architecture::X86_64)?;
    assert!(check(&bytes, Architecture::Aarch64).is_err());
    let offset = bytes.windows(9).rposition(|w| w == b"demo.dll\0").unwrap();
    bytes[offset] = b'x';
    assert!(check(&bytes, Architecture::X86_64).is_err());
    Ok(())
}
