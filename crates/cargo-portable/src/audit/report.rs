//! Compatibility adapters for the public ELF resolver reporting API.
use super::{Audit, resolver::Dependency};
use cross_sysroot::Target;
use serde::Serialize;
use serde_json::{Value, json};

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

#[derive(Serialize)]
struct DependencyReport<'a> {
    chain: &'a [String],
    path: Option<&'a str>,
    ok: bool,
    errors: &'a [String],
    #[serde(flatten)]
    audit: Option<Value>,
}

impl Dependency {
    pub fn json(&self, target: Option<&Target>) -> Value {
        json!(DependencyReport {
            chain: &self.chain,
            path: self.path.as_deref(),
            ok: self.errors.is_empty(),
            errors: &self.errors,
            audit: self.audit.as_ref().map(|a| json_report(a, target)),
        })
    }
}
