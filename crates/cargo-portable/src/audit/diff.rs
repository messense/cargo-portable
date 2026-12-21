//! Compare direct runtime requirements, independently of any target pin.
use std::collections::BTreeSet;

use serde_json::{Value, json};

pub use super::macho::diff::macho;
use super::{elf, pe};

#[derive(Debug)]
pub struct Change {
    pub field: &'static str,
    pub arch: Option<&'static str>,
    pub from: Value,
    pub to: Value,
    pub regression: bool,
}

#[derive(Default)]
pub(super) struct Changes {
    pub(super) arch: Option<&'static str>,
    pub(super) items: Vec<Change>,
}

impl Changes {
    pub(super) fn record(&mut self, field: &'static str, from: Value, to: Value, regression: bool) {
        if from != to {
            self.items.push(Change {
                field,
                arch: self.arch,
                from,
                to,
                regression,
            });
        }
    }

    // A library may ship with the application. Its name alone doesn't establish
    // a new system requirement. Ignore duplicates and link order, unlike RPATH.
    pub(super) fn libraries(&mut self, field: &'static str, old: &[String], new: &[String]) {
        let old: BTreeSet<_> = old.iter().collect();
        let new: BTreeSet<_> = new.iter().collect();
        for name in old.difference(&new) {
            self.record(field, json!(name), Value::Null, false);
        }
        for name in new.difference(&old) {
            self.record(field, Value::Null, json!(name), false);
        }
    }
}

pub fn elf(old: &elf::Audit, new: &elf::Audit) -> Vec<Change> {
    let mut changes = Changes::default();
    changes.record(
        "architecture",
        json!(old.arch_description()),
        json!(new.arch_description()),
        true,
    );
    let before = old.min_glibc().map(|r| r.glibc);
    let after = new.min_glibc().map(|r| r.glibc);
    changes.record(
        "min_glibc",
        json!(before.map(|v| v.to_string())),
        json!(after.map(|v| v.to_string())),
        after > before,
    );
    changes.record(
        "interpreter",
        json!(old.interpreter),
        json!(new.interpreter),
        new.interpreter.is_some() || new.requires_interpreter,
    );
    changes.libraries("needed", &old.needed, &new.needed);
    changes.record("rpath", json!(old.rpath), json!(new.rpath), false);
    changes.record("runpath", json!(old.runpath), json!(new.runpath), false);
    changes.items
}

pub fn pe(old: &pe::Audit, new: &pe::Audit) -> Vec<Change> {
    let mut changes = Changes::default();
    let arch = |a: &pe::Audit| format!("{} ({}-bit, machine {:#x})", a.arch, a.bits, a.machine);
    changes.record("architecture", json!(arch(old)), json!(arch(new)), true);
    let normalize = |dlls: &[String]| {
        dlls.iter()
            .map(|s| s.to_ascii_lowercase())
            .collect::<Vec<_>>()
    };
    changes.libraries(
        "imports",
        &normalize(&old.imports),
        &normalize(&new.imports),
    );
    changes.libraries(
        "delay_imports",
        &normalize(&old.delay_imports),
        &normalize(&new.delay_imports),
    );
    changes.items
}
