//! Deployment floors for frameworks and imports with a known provider.

use anyhow::Result;
use cross_sysroot::{MACOS_ADDITIONS, target::MacosVersion};

use super::{Imports, Requirement};

impl Imports {
    pub(super) fn strong_after(&self, min: MacosVersion) -> impl Iterator<Item = &Requirement> {
        self.imports
            .iter()
            .filter(move |i| !i.weak && i.since > min)
    }
}

impl Requirement {
    pub(super) fn framework(library: usize, path: &str, weak: bool) -> Option<Self> {
        (path == "/System/Library/Frameworks/UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers")
            .then_some(Self { library, symbol: None, since: MacosVersion(11, 0, 0), weak })
    }

    // Avoid reading the string table for providers with no deployment rules.
    pub(super) fn symbol<'a>(
        library: usize,
        path: &str,
        weak: bool,
        name: impl FnOnce() -> Result<&'a [u8]>,
    ) -> Result<Option<Self>> {
        let Some(rules) = MACOS_ADDITIONS.get(path) else {
            return Ok(None);
        };
        let Ok(name) = std::str::from_utf8(name()?) else {
            return Ok(None);
        };
        let Some((&symbol, since)) = rules.get_key_value(name) else {
            return Ok(None);
        };
        Ok(Some(Self {
            library,
            symbol: Some(symbol),
            since: since.parse()?,
            weak,
        }))
    }
}
