//! Status reporting for `cross-sysroot`.
//!
//! Callers can install a custom [`Reporter`] to capture, silence, or reformat
//! progress messages instead of letting the library write directly to stderr.

use std::fmt;
use std::sync::{Arc, OnceLock};

/// Receives human-readable progress messages from long-running sysroot operations.
pub trait Reporter: Send + Sync {
    fn status(&self, args: fmt::Arguments<'_>);
}

struct StderrReporter;

impl Reporter for StderrReporter {
    #[allow(clippy::print_stderr)]
    fn status(&self, args: fmt::Arguments<'_>) {
        eprintln!("cargo-portable: {args}");
    }
}

static REPORTER: OnceLock<Arc<dyn Reporter>> = OnceLock::new();

/// Install a process-wide [`Reporter`]. Returns `Err(reporter)` if a reporter
/// was already installed.
pub fn set_reporter(reporter: Arc<dyn Reporter>) -> Result<(), Arc<dyn Reporter>> {
    REPORTER.set(reporter)
}

pub(crate) fn status(args: fmt::Arguments<'_>) {
    match REPORTER.get() {
        Some(reporter) => reporter.status(args),
        None => StderrReporter.status(args),
    }
}
