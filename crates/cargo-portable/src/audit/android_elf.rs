//! Loader capabilities by minSdk, not the app's targetSdk. See Bionic's
//! android-changes-for-ndk-developers.md for the two RELR tag families.
use anyhow::{Result, ensure};
use goblin::elf::{dynamic::*, header::ET_EXEC, program_header::PT_LOAD};

use super::Audit;

// Tags not yet named by goblin.
const DT_ANDROID_REL: u64 = 0x6000_000f;
const DT_ANDROID_RELA: u64 = 0x6000_0011;
const DT_ANDROID_RELR: u64 = 0x6fff_e000;
const DT_RELR: u64 = 36;

impl Audit {
    fn has_textrel(&self) -> bool {
        self.dynamic_tags
            .iter()
            .any(|d| d.d_tag == DT_TEXTREL || (d.d_tag == DT_FLAGS && d.d_val & DF_TEXTREL != 0))
    }

    pub(super) fn check_android_loader(&self, api: u32) -> Result<()> {
        ensure!(
            self.file_type != ET_EXEC || (self.interpreter.is_none() && self.needed.is_empty()),
            "Android requires PIE for dynamically linked executables"
        );
        ensure!(
            !self.is_64 || !self.has_textrel(),
            "64-bit Android does not support text relocations"
        );
        let has = |tag| self.dynamic_tags.iter().any(|d| d.d_tag == tag);
        for (present, since, feature) in [
            (
                has(DT_GNU_HASH) && !has(DT_HASH),
                23,
                "GNU hash without DT_HASH",
            ),
            (
                has(DT_ANDROID_REL) || has(DT_ANDROID_RELA),
                23,
                "Android packed relocations",
            ),
            (has(DT_ANDROID_RELR), 28, "DT_ANDROID_RELR"),
            (has(DT_RELR), 30, "DT_RELR"),
        ] {
            ensure!(
                !present || api >= since,
                "{feature} requires Android API {since}, above minSdk {api}"
            );
        }
        Ok(())
    }

    pub(super) fn android_loader_warnings(&self, warnings: &mut Vec<String>) {
        const PAGE: u64 = 16 * 1024;
        if self.is_64
            && self.program_headers.iter().any(|p| {
                p.p_type == PT_LOAD && (p.p_align < PAGE || p.p_offset % PAGE != p.p_vaddr % PAGE)
            })
        {
            warnings.push("PT_LOAD segments are not aligned for 16 KiB Android pages".into());
        }
        if !self.is_64 && self.has_textrel() {
            warnings.push(
                "32-bit Android rejects text relocations for apps with targetSdk >= 23".into(),
            );
        }
    }
}
