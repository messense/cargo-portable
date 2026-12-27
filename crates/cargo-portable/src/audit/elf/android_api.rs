//! Android version labels do not uniquely identify a symbol's first API level.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use anyhow::{Result, ensure};
use goblin::elf::{Elf, sym::STB_WEAK};
use serde_json::{Value, json};

use crate::audit::diff::Changes;

static SYMBOLS: &[(&str, &str, [u8; 5])] = include!("android_symbols.rs");

#[derive(Debug, Default)]
pub(super) struct AndroidApi {
    declared: Option<u32>,
    bionic: bool,
    imports: Vec<Import>,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Import {
    symbol: &'static str,
    library: &'static str,
    version: Option<String>,
    api: u32,
    weak: bool,
}

impl Import {
    fn json(&self) -> Value {
        json!({"symbol":self.symbol, "library":self.library, "version":self.version,
               "api":self.api, "weak":self.weak})
    }

    fn required(&self) -> bool {
        // An unversioned name might resolve to a bundled library instead.
        !self.weak && self.version.is_some()
    }
}

impl fmt::Display for Import {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.weak {
            write!(f, "weak ")?;
        }
        write!(f, "{}", self.symbol)?;
        if let Some(version) = &self.version {
            write!(f, "@{version} ({})", self.library)?;
        } else {
            write!(f, " (unversioned, possibly {})", self.library)?;
        }
        write!(f, " introduced in Android API {}", self.api)
    }
}

pub(super) fn is_linker(path: &str) -> bool {
    matches!(path, "/system/bin/linker" | "/system/bin/linker64")
}

// A foreign interpreter rules out Android. Absence of PT_INTERP does not:
// a stripped shared object can also lack .note.android.ident.
pub(super) fn candidate(arch: &str, interpreter: Option<&str>) -> Option<(usize, u32)> {
    if interpreter.is_some_and(|path| !is_linker(path)) {
        return None;
    }
    let column = match arch {
        "aarch64" => 0,
        "arm" => 1,
        "x86" => 2,
        "x86_64" => 3,
        "riscv64" => 4,
        _ => return None,
    };
    Some((column, cross_sysroot::android::minimum_api(arch)))
}

impl AndroidApi {
    pub(super) fn parse(
        elf: &Elf<'_>,
        bytes: &[u8],
        (abi, baseline): (usize, u32),
        providers: &BTreeMap<u16, (&str, &str)>,
    ) -> Self {
        let declared = elf
            .iter_note_headers(bytes)
            .into_iter()
            .flatten()
            .chain(
                elf.iter_note_sections(bytes, Some(".note.android.ident"))
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Result::ok)
            .filter(|n| n.name == "Android" && n.n_type == 1)
            .filter_map(|n| n.desc.first_chunk().copied().map(u32::from_le_bytes))
            .max();
        let mut result = Self {
            declared,
            bionic: providers.values().any(|&(lib, version)| {
                lib == "libc.so" && (version == "LIBC" || version.starts_with("LIBC_"))
            }),
            imports: Vec::new(),
        };
        // Bare libc.so is also used by musl. An unversioned name alone
        // cannot identify Android, so skip the symbol table entirely.
        if (declared.is_none() && providers.is_empty())
            || !elf
                .libraries
                .iter()
                .any(|lib| matches!(*lib, "libc.so" | "libdl.so" | "libm.so" | "liblog.so"))
        {
            return result;
        }
        for (i, sym) in elf.dynsyms.iter().enumerate() {
            if sym.st_shndx != 0 {
                continue;
            }
            let Some(name) = elf.dynstrtab.get_at(sym.st_name) else {
                continue;
            };
            let Ok(index) = SYMBOLS.binary_search_by_key(&name, |row| row.0) else {
                continue;
            };
            let (symbol, library, levels) = SYMBOLS[index];
            let api = u32::from(levels[abi]);
            if api <= baseline || !elf.libraries.contains(&library) {
                continue;
            }
            let version = match elf.versym.as_ref().and_then(|v| v.get_at(i)) {
                Some(v) if v.version() > 1 => {
                    let Some(&(provider, version)) = providers.get(&v.version()) else {
                        continue;
                    };
                    if provider != library {
                        continue;
                    }
                    Some(version.to_owned())
                }
                _ => None,
            };
            result.imports.push(Import {
                symbol,
                library,
                version,
                api,
                weak: sym.st_bind() == STB_WEAK,
            });
        }
        result.imports.sort_by_key(|r| (r.api, r.symbol));
        result
    }

    pub(super) fn warnings(&self, pin: u32) -> Vec<String> {
        let mut warnings = Vec::new();
        if let Some(api) = self.declared.filter(|&api| api > pin) {
            warnings.push(format!("declared Android API {api} exceeds minSdk {pin}"));
        }
        for r in &self.imports {
            if !r.required() && r.api > pin {
                warnings.push(format!(
                    "{r} exceeds minSdk {pin}; check provider and fallback"
                ));
            }
        }
        warnings
    }

    pub(super) fn check(&self, pin: u32) -> Result<()> {
        let errors: Vec<_> = self
            .imports
            .iter()
            .filter(|r| r.required() && r.api > pin)
            .map(ToString::to_string)
            .collect();
        ensure!(
            errors.is_empty(),
            "imports exceed Android minSdk {pin}: {}",
            errors.join("; ")
        );
        Ok(())
    }

    pub(super) fn has_metadata(&self) -> bool {
        self.declared.is_some() || self.bionic || self.imports.iter().any(|i| i.version.is_some())
    }

    pub(super) fn minimum(&self) -> Option<u32> {
        self.imports
            .iter()
            .filter(|r| r.required())
            .map(|r| r.api)
            .max()
    }

    pub(super) fn diff(&self, new: &Self, floor: Option<u32>, changes: &mut Changes) {
        use crate::audit::diff::ChangeDetail;
        changes.record(
            "android_declared_api",
            json!(self.declared),
            json!(new.declared),
            self.declared.zip(new.declared).is_some_and(|(a, b)| b > a),
        );
        let before: BTreeSet<_> = self.imports.iter().collect();
        let after: BTreeSet<_> = new.imports.iter().collect();
        let detail = |r: &Import, added| ChangeDetail::AndroidImport {
            added,
            symbol: r.symbol,
            library: r.library,
            version: r.version.clone(),
            api: r.api,
            weak: r.weak,
        };
        for r in before.difference(&after) {
            changes.record_detail(
                "android_import",
                r.json(),
                Value::Null,
                false,
                detail(r, false),
            );
        }
        for r in after.difference(&before) {
            changes.record_detail(
                "android_import",
                Value::Null,
                r.json(),
                r.required() && Some(r.api) > floor,
                detail(r, true),
            );
        }
    }

    pub(super) fn report(&self, report: &mut Value) {
        if self.has_metadata() {
            report["android"] = json!({
                "declared_api": self.declared,
                "min_api": self.minimum(),
                "imports": self.imports.iter().map(Import::json).collect::<Vec<_>>()
            });
        }
    }
}

impl fmt::Display for AndroidApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(api) = self.declared {
            writeln!(f, "  Android API:  {api} (declared)")?;
        }
        for import in &self.imports {
            writeln!(f, "  Android API:  {import}")?;
        }
        Ok(())
    }
}
