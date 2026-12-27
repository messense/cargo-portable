//! Compare direct runtime requirements, independently of any target pin.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

pub use super::macho::diff::macho;
use super::{elf, pe};

#[doc(hidden)]
#[derive(Debug)]
pub enum ChangeDetail {
    Added(String),
    Removed(String),
    Replaced {
        from: String,
        to: String,
    },
    UnknownMinMacos {
        to: String,
    },
    Runtime {
        library: String,
        from: Option<String>,
        to: Option<String>,
    },
    AndroidImport {
        added: bool,
        symbol: &'static str,
        library: &'static str,
        version: Option<String>,
        api: u32,
        weak: bool,
    },
}

impl ChangeDetail {
    fn generic(from: &Value, to: &Value) -> Self {
        match (from, to) {
            (Value::Null, v) => Self::Added(v.to_string()),
            (v, Value::Null) => Self::Removed(v.to_string()),
            (Value::String(old), Value::String(new)) => Self::Replaced {
                from: old.clone(),
                to: new.clone(),
            },
            (old, new) => Self::Replaced {
                from: old.to_string(),
                to: new.to_string(),
            },
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub struct Change {
    pub field: &'static str,
    pub arch: Option<&'static str>,
    pub from: Value,
    pub to: Value,
    pub regression: bool,
    #[serde(skip)]
    detail: ChangeDetail,
}

impl Change {
    #[doc(hidden)]
    pub fn detail(&self) -> &ChangeDetail {
        &self.detail
    }
}

#[derive(Default)]
pub(super) struct Changes {
    pub(super) arch: Option<&'static str>,
    pub(super) items: Vec<Change>,
}

impl Changes {
    pub(super) fn record(&mut self, field: &'static str, from: Value, to: Value, regression: bool) {
        if from != to {
            let detail = ChangeDetail::generic(&from, &to);
            self.record_detail(field, from, to, regression, detail);
        }
    }

    pub(super) fn record_detail(
        &mut self,
        field: &'static str,
        from: Value,
        to: Value,
        regression: bool,
        detail: ChangeDetail,
    ) {
        if from != to {
            self.items.push(Change {
                field,
                arch: self.arch,
                from,
                to,
                regression,
                detail,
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

struct RuntimeFloor<'a> {
    version: Vec<u32>,
    name: &'a str,
}

// Each provider has independent version families. Non-numeric nodes such as
// CXXABI_TM_1 are distinct capabilities, not releases we can order.
fn runtime_floors(audit: &elf::Audit) -> BTreeMap<(&str, &str), RuntimeFloor<'_>> {
    let mut floors = BTreeMap::new();
    for req in &audit.runtime {
        let name = req.name.as_str();
        let Some((family, suffix)) = name.split_once('_') else {
            continue;
        };
        let (key, version) = match suffix
            .split('.')
            .map(str::parse)
            .collect::<Result<Vec<u32>, _>>()
        {
            Ok(version) => (family, version),
            Err(_) => (name, Vec::new()),
        };
        let floor = floors
            .entry((req.library.as_str(), key))
            .or_insert_with(|| RuntimeFloor {
                version: Vec::new(),
                name,
            });
        if version > floor.version {
            *floor = RuntimeFloor { version, name };
        }
    }
    floors
}

pub fn elf(old: &elf::Audit, new: &elf::Audit) -> Vec<Change> {
    let mut changes = Changes::default();
    changes.record(
        "architecture",
        json!(old.arch_description()),
        json!(new.arch_description()),
        true,
    );
    changes.record("elf_kind", json!(old.kind), json!(new.kind), true);
    let before = old.min_glibc().map(|r| r.glibc);
    let after = new.min_glibc().map(|r| r.glibc);
    changes.record(
        "min_glibc",
        json!(before.map(|v| v.to_string())),
        json!(after.map(|v| v.to_string())),
        after > before,
    );
    let previous = runtime_floors(old);
    let current = runtime_floors(new);
    for key in previous
        .keys()
        .chain(current.keys())
        .collect::<BTreeSet<_>>()
    {
        let before = previous.get(key);
        let after = current.get(key);
        let value = |floor: &RuntimeFloor<'_>| json!({"library": key.0, "name": floor.name});
        changes.record_detail(
            "runtime",
            before.map_or(Value::Null, value),
            after.map_or(Value::Null, value),
            after.map(|f| &f.version) > before.map(|f| &f.version),
            ChangeDetail::Runtime {
                library: key.0.to_owned(),
                from: before.map(|f| f.name.to_owned()),
                to: after.map(|f| f.name.to_owned()),
            },
        );
    }
    let missing = |a: &elf::Audit| a.interpreter.is_none() && a.requires_interpreter;
    if old.interpreter.is_none() && new.interpreter.is_none() {
        changes.record(
            "interpreter",
            json!(missing(old).then_some("missing")),
            json!(missing(new).then_some("missing")),
            missing(new),
        );
    } else {
        changes.record(
            "interpreter",
            json!(old.interpreter),
            json!(new.interpreter),
            !missing(old) && (new.interpreter.is_some() || new.requires_interpreter),
        );
    }
    old.diff_android(new, &mut changes);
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
