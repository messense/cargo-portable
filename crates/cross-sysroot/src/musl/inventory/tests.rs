use super::*;
use crate::Toolchain;
use object::write::{Object, StandardSection, Symbol, SymbolSection};
use object::{Architecture, BinaryFormat, Endianness, SymbolFlags, SymbolScope};

#[test]
fn measures_private_runtime_and_requires_unambiguous_symbol_data() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut tc = Toolchain::detect_read_only()?;
    tc.target_root = Some(root.path().join("private root"));
    let probe = Probe::from(&tc);
    let target = Target::parse("aarch64-unknown-linux-musl")?;
    let dir = tc.target_libdir(&target.triple).join("self-contained");
    assert!(collect(&probe, &target).is_err());
    assert!(!dir.exists());
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("extra.o"), b"abc")?;
    let archive = dir.join("libc.a");
    let mut obj = Object::new(BinaryFormat::Elf, Architecture::Aarch64, Endianness::Little);
    let section = obj.section_id(StandardSection::ReadOnlyData);
    obj.append_section_data(section, b"9.9.9\0", 1);
    let value = obj.append_section_data(section, b"1.2.7\0other", 1);
    let decoy = ("version.lo".into(), obj.write()?);
    ar::write(&archive, std::slice::from_ref(&decoy), ar::Kind::Gnu)?;
    assert!(collect(&probe, &target)?.musl_version.is_none());
    obj.add_symbol(Symbol {
        name: b"__libc_version".to_vec(),
        value,
        size: 6,
        kind: SymbolKind::Data,
        scope: SymbolScope::Linkage,
        weak: false,
        section: SymbolSection::Section(section),
        flags: SymbolFlags::None,
    });
    let real = ("renamed.o".into(), obj.write()?);
    ar::write(&archive, &[decoy, real.clone()], ar::Kind::Gnu)?;
    let report = collect(&probe, &target)?;
    assert_eq!(report.musl_version.as_deref(), Some("1.2.7"));
    let extra = &report.materials["self-contained/extra.o"];
    assert_eq!(extra.role, Role::Unknown);
    assert_eq!(
        extra.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    ar::write(&archive, &[real.clone(), real], ar::Kind::Gnu)?;
    let ambiguous = collect(&probe, &target)?;
    assert!(ambiguous.musl_version.is_none());
    assert_ne!(
        report.materials["self-contained/libc.a"].sha256,
        ambiguous.materials["self-contained/libc.a"].sha256
    );
    Ok(())
}
