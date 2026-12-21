//! Loader capabilities by minSdk, not the app's targetSdk. See Bionic's
//! android-changes-for-ndk-developers.md for the two RELR tag families.
use anyhow::{Result, ensure};
use goblin::elf::{Elf, dynamic::*, header::ET_EXEC, program_header::PT_LOAD};

// Tags not yet named by goblin.
const DT_ANDROID_REL: u64 = 0x6000_000f;
const DT_ANDROID_RELA: u64 = 0x6000_0011;
const DT_ANDROID_RELR: u64 = 0x6fff_e000;
const DT_RELR: u64 = 36;

#[derive(Debug)]
pub(super) struct AndroidElf {
    non_pie: bool,
    textrel: bool,
    small_pages: bool,
    gnu_only: bool,
    packed: bool,
    android_relr: bool,
    relr: bool,
}

impl AndroidElf {
    pub(super) fn parse(elf: &Elf<'_>) -> Self {
        let tags = elf.dynamic.as_ref().map_or(&[][..], |d| &d.dyns[..]);
        let has = |tag| tags.iter().any(|d| d.d_tag == tag);
        const PAGE: u64 = 16 * 1024;
        Self {
            non_pie: elf.header.e_type == ET_EXEC && (elf.interpreter.is_some() || has(DT_NEEDED)),
            textrel: has(DT_TEXTREL)
                || tags
                    .iter()
                    .any(|d| d.d_tag == DT_FLAGS && d.d_val & DF_TEXTREL != 0),
            small_pages: elf.is_64
                && elf.program_headers.iter().any(|p| {
                    p.p_type == PT_LOAD
                        && (p.p_align < PAGE || p.p_offset % PAGE != p.p_vaddr % PAGE)
                }),
            gnu_only: has(DT_GNU_HASH) && !has(DT_HASH),
            packed: has(DT_ANDROID_REL) || has(DT_ANDROID_RELA),
            android_relr: has(DT_ANDROID_RELR),
            relr: has(DT_RELR),
        }
    }

    pub(super) fn check(&self, api: u32, is_64: bool) -> Result<()> {
        ensure!(
            !self.non_pie,
            "Android requires PIE for dynamically linked executables"
        );
        ensure!(
            !self.textrel || !is_64,
            "64-bit Android does not support text relocations"
        );
        for (present, since, feature) in [
            (self.gnu_only, 23, "GNU hash without DT_HASH"),
            (self.packed, 23, "Android packed relocations"),
            (self.android_relr, 28, "DT_ANDROID_RELR"),
            (self.relr, 30, "DT_RELR"),
        ] {
            ensure!(
                !present || api >= since,
                "{feature} requires Android API {since}, above minSdk {api}"
            );
        }
        Ok(())
    }

    pub(super) fn warn(&self, is_64: bool, warnings: &mut Vec<String>) {
        if self.small_pages {
            warnings.push("PT_LOAD segments are not aligned for 16 KiB Android pages".into());
        }
        if self.textrel && !is_64 {
            warnings.push(
                "32-bit Android rejects text relocations for apps with targetSdk >= 23".into(),
            );
        }
    }
}
