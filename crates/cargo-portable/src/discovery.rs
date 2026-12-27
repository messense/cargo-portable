//! Read-only discovery. Never prepare sysroots, wrapper directories or packs here.

use std::process::ExitCode;

use anyhow::Result;
use serde::Serialize;
use serde_json::json;

mod doctor;
mod msvc;
mod project;
mod targets;

pub(crate) use doctor::{bfd_path, mold_path};
pub use doctor::{doctor, doctor_error};
pub use project::Project;
pub use targets::list;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Level {
    Info,
    Ok,
    Optional,
    Warning,
    Blocker,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Ok => "ok",
            Self::Optional => "optional",
            Self::Warning => "warning",
            Self::Blocker => "blocker",
        }
    }
}

#[derive(Serialize)]
struct Check {
    target: Option<String>,
    level: &'static str,
    check: &'static str,
    message: String,
}

impl Check {
    fn format_text(&self) -> String {
        if matches!(self.check, "rust-lld" | "target" | "baseline") && self.level == "info" {
            self.message.clone()
        } else {
            format!("[{}] {}", self.level, self.message)
        }
    }
}

#[derive(Default)]
pub(super) struct Report {
    pub(super) target: Option<String>,
    checks: Vec<Check>,
    json: bool,
    blocked: bool,
}

impl Report {
    pub(super) fn new(json: bool) -> Self {
        Self {
            json,
            ..Self::default()
        }
    }

    pub(super) fn add(&mut self, level: Level, check: &'static str, message: impl Into<String>) {
        self.blocked |= level == Level::Blocker;
        self.checks.push(Check {
            target: self.target.clone(),
            level: level.label(),
            check,
            message: message.into(),
        });
    }

    pub(super) fn required(&mut self, check: &'static str, result: Result<()>) {
        if let Err(e) = result {
            self.add(Level::Blocker, check, format!("{e:#}"));
        }
    }

    fn render(&self) -> String {
        if self.json {
            json!({"ok": !self.blocked, "checks": self.checks}).to_string()
        } else {
            self.checks
                .iter()
                .map(Check::format_text)
                .collect::<Vec<_>>()
                .join("\n")
        }
    }

    pub(super) fn finish(self) -> ExitCode {
        let rendered = self.render();
        if !rendered.is_empty() {
            println!("{rendered}");
        }
        if self.blocked {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_renders_text_and_json_with_blocker_state() {
        let mut text = Report::new(false);
        text.add(Level::Ok, "rustc", "rustc 1.98.0");
        text.add(Level::Info, "rust-lld", "rust-lld: /sysroot/bin/rust-lld");
        text.target = Some("x86_64-unknown-linux-gnu.2.17".into());
        text.add(
            Level::Info,
            "target",
            "Target: x86_64-unknown-linux-gnu.2.17",
        );
        text.add(Level::Info, "sdk", "Downloading SDK");
        assert!(!text.blocked);
        assert_eq!(
            text.render(),
            "[ok] rustc 1.98.0\nrust-lld: /sysroot/bin/rust-lld\nTarget: x86_64-unknown-linux-gnu.2.17\n[info] Downloading SDK"
        );

        let mut json_report = Report::new(true);
        json_report.target = Some("sparcv9-sun-solaris".into());
        json_report.required("mold", Err(anyhow::anyhow!("mold missing")));
        assert!(json_report.blocked);
        let parsed: serde_json::Value = serde_json::from_str(&json_report.render()).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["checks"][0]["target"], "sparcv9-sun-solaris");
        assert_eq!(parsed["checks"][0]["level"], "blocker");
        assert_eq!(parsed["checks"][0]["check"], "mold");
        assert_eq!(parsed["checks"][0]["message"], "mold missing");
    }
}
