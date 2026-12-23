//! Loader capabilities by minSdk, not the app's targetSdk. See Bionic's
//! android-changes-for-ndk-developers.md for the two RELR tag families.
use anyhow::{Result, ensure};
use goblin::elf::{
    Elf,
    dynamic::*,
    header::{EM_RISCV, ET_EXEC},
    program_header::PT_LOAD,
};
use object::elf::{EF_RISCV_FLOAT_ABI, EF_RISCV_FLOAT_ABI_DOUBLE};
use serde_json::json;

use super::Audit;
use crate::audit::diff::Changes;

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
    wrong_float_abi: bool,
}

impl LoaderFacts {
    pub(super) fn collect(elf: &Elf<'_>) -> Self {
        const PAGE: u64 = 16 * 1024;
        let mut facts = Self {
            executable: elf.header.e_type == ET_EXEC,
            wrong_float_abi: elf.header.e_machine == EM_RISCV
                && elf.header.e_flags & EF_RISCV_FLOAT_ABI != EF_RISCV_FLOAT_ABI_DOUBLE,
            // AOSP's RISC-V ABI uses 4 KiB pages.
            unaligned: elf.is_64
                && elf.header.e_machine != EM_RISCV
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

    fn features(&self) -> [(bool, u32, &'static str); 4] {
        [
            (
                self.gnu_hash && !self.sysv_hash,
                23,
                "GNU hash without DT_HASH",
            ),
            (self.packed, 23, "Android packed relocations"),
            (self.android_relr, 28, "DT_ANDROID_RELR"),
            (self.relr, 30, "DT_RELR"),
        ]
    }

    fn minimum(&self) -> Option<u32> {
        self.features()
            .into_iter()
            .filter_map(|(present, since, _)| present.then_some(since))
            .max()
    }
}

impl Audit {
    fn android_non_pie(&self) -> bool {
        self.loader.executable && (self.interpreter.is_some() || !self.needed.is_empty())
    }

    pub(in crate::audit) fn diff_android(&self, new: &Self, changes: &mut Changes) {
        if !self.is_android() && !new.is_android() {
            return;
        }
        // Both versioned imports and loader features impose a hard API floor.
        // The declared API is advisory and compared independently.
        let before = self.loader.minimum();
        let after = new.loader.minimum();
        let floor = before.max(self.android.minimum());
        self.android.diff(&new.android, floor, changes);
        for (field, before, after) in [
            (
                "android_non_pie",
                self.android_non_pie(),
                new.android_non_pie(),
            ),
            ("android_textrel", self.loader.textrel, new.loader.textrel),
            (
                "android_unaligned_16k",
                self.loader.unaligned,
                new.loader.unaligned,
            ),
        ] {
            changes.record(field, json!(before), json!(after), after);
        }
        changes.record(
            "android_loader_api",
            json!(before),
            json!(after),
            after > floor,
        );
    }

    pub(super) fn check_android_loader(&self, api: u32) -> Result<()> {
        let facts = &self.loader;
        ensure!(
            !facts.wrong_float_abi,
            "RISC-V Android requires the LP64D double-float ABI"
        );
        ensure!(
            !self.android_non_pie(),
            "Android requires PIE for dynamically linked executables"
        );
        ensure!(
            !self.is_64 || !facts.textrel,
            "64-bit Android does not support text relocations"
        );
        for (present, since, feature) in facts.features() {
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
