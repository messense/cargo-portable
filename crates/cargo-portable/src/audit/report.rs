//! Compatibility adapters for the public ELF resolver reporting API.
use super::{Audit, resolver::Dependency};
use cross_sysroot::Target;
use serde_json::{Value, json};

#[allow(clippy::print_stdout)]
pub fn print_report(path: &str, audit: &Audit, target: Option<&Target>) {
    print!("{path}:\n{audit}");
    for warning in target.map(|t| audit.warnings(t)).unwrap_or_default() {
        println!("  warning:      {warning}");
    }
}

pub fn json_report(audit: &Audit, target: Option<&Target>) -> Value {
    let mut report = audit.json();
    report["warnings"] = json!(target.map(|t| audit.warnings(t)).unwrap_or_default());
    report
}

impl Dependency {
    pub fn json(&self, target: Option<&Target>) -> Value {
        let mut report = self
            .audit
            .as_ref()
            .map_or_else(|| json!({}), |audit| json_report(audit, target));
        report["chain"] = json!(self.chain);
        report["path"] = json!(self.path);
        report["ok"] = self.errors.is_empty().into();
        report["errors"] = json!(self.errors);
        report
    }
}
