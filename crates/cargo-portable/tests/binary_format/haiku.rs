use super::*;
use goblin::elf::{Elf, header::ET_DYN};

#[test]
#[ignore = "requires nightly with rust-src, clang and the Haiku header pack"]
fn haiku_dynamic_startup() {
    let dir = TempDir::new("haiku");
    for arch in ["x86_64", "i686"] {
        let triple = format!("{arch}-unknown-haiku");
        let out = Command::new(cargo_portable_bin())
            .args([
                "build",
                "--locked",
                "--audit",
                "--target",
                &triple,
                "--manifest-path",
            ])
            .arg(workspace_root().join("tests/fixtures/haiku/Cargo.toml"))
            .arg("--target-dir")
            .arg(dir.path())
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
        let library = fs::read(dir.path().join(&triple).join("debug/libhaiku_probe.so")).unwrap();
        let shared = Elf::parse(&library).unwrap();
        assert_eq!(shared.entry, 0);
        for name in [
            "pointer_bits",
            "_gSharedObjectHaikuABI",
            "_gSharedObjectHaikuVersion",
        ] {
            assert!(
                shared
                    .dynsyms
                    .iter()
                    .any(|s| shared.dynstrtab.get_at(s.st_name) == Some(name)),
                "{name}"
            );
        }
        let bin = dir.path().join(&triple).join("debug/haiku-probe");
        let data = fs::read(&bin).unwrap();
        let elf = Elf::parse(&data).unwrap();
        assert_eq!(elf.header.e_type, ET_DYN);
        assert_eq!(elf.is_64, arch == "x86_64");
        assert!(elf.interpreter.is_none());
        assert_ne!(elf.entry, 0);
        assert!(elf.libraries.contains(&"libroot.so"));
        assert!(elf.libraries.contains(&"libgcc_s.so.1"));
        let symbol = |name| {
            elf.dynsyms
                .iter()
                .find(|s| elf.dynstrtab.get_at(s.st_name) == Some(name))
                .unwrap()
        };
        assert_eq!(symbol("_start").st_value, elf.entry);
        for (name, value) in [
            ("_gSharedObjectHaikuABI", 0x40000),
            ("_gSharedObjectHaikuVersion", 0xa00),
        ] {
            let sym = symbol(name);
            let section = &elf.section_headers[sym.st_shndx];
            let offset = (section.sh_offset + sym.st_value - section.sh_addr) as usize;
            assert_eq!(
                u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()),
                value
            );
        }
        assert!(symbol("__register_frame_info").is_import());
        assert!(
            symbol(if elf.is_64 {
                "__tls_get_addr"
            } else {
                "___tls_get_addr"
            })
            .is_import()
        );
        assert!(!audit(&format!("{arch}-unknown-linux-gnu"), &bin).0);
    }
}
