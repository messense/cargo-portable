//! Loader capabilities by minSdk, not the app's targetSdk. See Bionic's
//! android-changes-for-ndk-developers.md for the two RELR tag families.
use anyhow::{Result, ensure};
use goblin::elf::{Elf, dynamic::*, header::ET_EXEC, program_header::PT_LOAD};

use super::Audit;

// Tags not yet named by goblin.
const DT_ANDROID_REL: u64 = 0x6000_000f;
const DT_ANDROID_RELA: u64 = 0x6000_0011;
const DT_ANDROID_RELR: u64 = 0x6fff_e000;
const DT_RELR: u64 = 36;

// Shared objects need not identify their platform. Keep only the facts needed
// if a caller later checks one against an Android target.
#[derive(Debug, Default)]
pub(super) struct LoaderFacts {
    executable: bool,
    textrel: bool,
    gnu_hash: bool,
    sysv_hash: bool,
    packed: bool,
    android_relr: bool,
    relr: bool,
    unaligned: bool,
}

impl LoaderFacts {
    pub(super) fn collect(elf: &Elf<'_>) -> Self {
        const PAGE: u64 = 16 * 1024;
        let mut facts = Self {
            executable: elf.header.e_type == ET_EXEC,
            unaligned: elf.is_64
                && elf.program_headers.iter().any(|p| {
                    p.p_type == PT_LOAD
                        && (p.p_align < PAGE || p.p_offset % PAGE != p.p_vaddr % PAGE)
                }),
            ..Self::default()
        };
        if let Some(dynamic) = &elf.dynamic {
            for d in &dynamic.dyns {
                match d.d_tag {
                    DT_TEXTREL => facts.textrel = true,
                    DT_FLAGS => facts.textrel |= d.d_val & DF_TEXTREL != 0,
                    DT_GNU_HASH => facts.gnu_hash = true,
                    DT_HASH => facts.sysv_hash = true,
                    DT_ANDROID_REL | DT_ANDROID_RELA => facts.packed = true,
                    DT_ANDROID_RELR => facts.android_relr = true,
                    DT_RELR => facts.relr = true,
                    _ => {}
                }
            }
        }
        facts
    }
}

impl Audit {
    pub(super) fn check_android_loader(&self, api: u32) -> Result<()> {
        let facts = &self.loader;
        ensure!(
            !facts.executable || (self.interpreter.is_none() && self.needed.is_empty()),
            "Android requires PIE for dynamically linked executables"
        );
        ensure!(
            !self.is_64 || !facts.textrel,
            "64-bit Android does not support text relocations"
        );
        for (present, since, feature) in [
            (
                facts.gnu_hash && !facts.sysv_hash,
                23,
                "GNU hash without DT_HASH",
            ),
            (facts.packed, 23, "Android packed relocations"),
            (facts.android_relr, 28, "DT_ANDROID_RELR"),
            (facts.relr, 30, "DT_RELR"),
        ] {
            ensure!(
                !present || api >= since,
                "{feature} requires Android API {since}, above minSdk {api}"
            );
        }
        Ok(())
    }

    pub(super) fn android_loader_warnings(&self, warnings: &mut Vec<String>) {
        if self.loader.unaligned {
            warnings.push("PT_LOAD segments are not aligned for 16 KiB Android pages".into());
        }
        if !self.is_64 && self.loader.textrel {
            warnings.push(
                "32-bit Android rejects text relocations for apps with targetSdk >= 23".into(),
            );
        }
    }
}
