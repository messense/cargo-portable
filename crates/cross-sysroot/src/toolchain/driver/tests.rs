use super::*;
#[cfg(target_arch = "aarch64")]
use macho::{CPU_TYPE_ARM64 as HOST, CPU_TYPE_X86_64 as OTHER};
#[cfg(target_arch = "x86_64")]
use macho::{CPU_TYPE_ARM64 as OTHER, CPU_TYPE_X86_64 as HOST};
use macho::{FAT_MAGIC, FAT_MAGIC_64, MH_EXECUTE, MH_MAGIC_64};

#[test]
fn universal_slices_do_not_share_probe_results() {
    let ids = [String::from("universal-rustc")];
    assert_ne!(probe_key("aarch64", &ids), probe_key("x86_64", &ids));
}

fn recognized(bytes: &[u8]) -> bool {
    let file = tempfile::NamedTempFile::new().unwrap();
    fs::write(file.path(), bytes).unwrap();
    native(file.path()).is_some()
}

fn fat(magic: u32) -> Vec<u8> {
    let mut words = vec![magic, 2];
    for (cpu, offset) in [(OTHER, 128), (HOST, 160)] {
        if magic == FAT_MAGIC {
            words.extend([cpu, 0, offset, 32, 0]);
        } else {
            words.extend([cpu, 0, 0, offset, 0, 32, 0, 0]);
        }
    }
    let mut bytes: Vec<_> = words.into_iter().flat_map(u32::to_be_bytes).collect();
    bytes.resize(128, 0);
    for cpu in [OTHER, HOST] {
        let header = [MH_MAGIC_64, cpu, 0, MH_EXECUTE, 0, 0, 0, 0];
        bytes.extend(header.into_iter().flat_map(u32::to_le_bytes));
    }
    bytes
}

#[test]
fn universal_requires_a_matching_64_bit_executable() {
    for magic in [FAT_MAGIC, FAT_MAGIC_64] {
        let bytes = fat(magic);
        assert!(recognized(&bytes));
        assert!(!recognized(&bytes[..191]));
        for (offset, word) in [
            (160, macho::MH_MAGIC),
            (164, OTHER),
            (172, macho::MH_OBJECT),
        ] {
            let mut invalid = bytes.clone();
            invalid[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            assert!(!recognized(&invalid));
        }
    }
}

#[test]
fn rejects_foreign_only_short_and_overflowing_slices() {
    let mut bytes = fat(FAT_MAGIC);
    bytes[4..8].copy_from_slice(&1u32.to_be_bytes());
    assert!(!recognized(&bytes));
    let mut bytes = fat(FAT_MAGIC);
    bytes[40..44].copy_from_slice(&16u32.to_be_bytes());
    assert!(!recognized(&bytes));
    let mut bytes = fat(FAT_MAGIC_64);
    bytes[48..56].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(!recognized(&bytes));
}

#[test]
fn java_class_magic_is_not_enough() {
    let mut bytes = vec![0; 2048];
    bytes[..8].copy_from_slice(b"\xca\xfe\xba\xbe\0\0\0\x3d");
    assert!(!recognized(&bytes));
}
