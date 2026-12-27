//! Format dispatch and deployment diagnostics shared by audit and build.
pub mod diff;

use crate::cli::AuditTarget;
use anyhow::{Context, Result, bail};
use cargo_portable::audit::resolver;
use cargo_portable::{Libc, Target, apple, audit, ios, macho, pe};
use serde_json::{Value, json};
use std::{
    fmt,
    path::{Path, PathBuf},
    process::ExitCode,
};

enum Binary {
    Apple(apple::Archive),
    Elf(audit::Audit),
    MachO(macho::DeploymentAudit),
    Pe(pe::Audit),
}

#[derive(Default)]
struct Reports {
    files: Vec<Value>,
    failed: bool,
}

impl Reports {
    fn push(&mut self, file: String, mut report: Value, errors: Vec<String>) {
        self.failed |= !errors.is_empty();
        report["file"] = file.into();
        report["ok"] = errors.is_empty().into();
        report["errors"] = errors.into();
        self.files.push(report);
    }
}

#[derive(Default)]
struct Diagnostics<'a> {
    errors: Vec<String>,
    warnings: Vec<String>,
    // Text mode stops on an incompatible ELF, but recursive and JSON audits continue.
    incompatible: Option<anyhow::Error>,
    exceeding: Vec<&'a audit::GlibcRequirement>,
}

impl Diagnostics<'_> {
    fn is_ok(&self) -> bool {
        self.incompatible.is_none() && self.errors.is_empty() && self.exceeding.is_empty()
    }

    fn print_warnings(&self, path: &str) {
        for warning in &self.warnings {
            eprintln!("cargo-portable: warning: {path}: {warning}");
        }
    }
}

impl Binary {
    fn read(path: &Path, apple: Option<&apple::Target>) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
        if let Some(t) = apple
            && !bytes.starts_with(&object::archive::MAGIC)
        {
            bail!(
                "failed to audit {}: expected an Apple static archive for `{t}`",
                path.display()
            );
        }
        Self::parse(&bytes, None).with_context(|| format!("failed to audit {}", path.display()))
    }

    fn parse(bytes: &[u8], build: Option<&Target>) -> Result<Self> {
        // Cargo promises a specific format. Only standalone audit sniffs the input.
        enum Format {
            MachO,
            Pe,
            Elf,
        }
        let format = match build {
            Some(t) => match t.libc {
                Libc::Darwin => Format::MachO,
                Libc::Mingw | Libc::Msvc => Format::Pe,
                _ => Format::Elf,
            },
            None if bytes.starts_with(&object::archive::MAGIC) => {
                return apple::Archive::parse(bytes).map(Self::Apple);
            }
            None if macho::Audit::recognizes(bytes) => Format::MachO,
            None if pe::Audit::recognizes(bytes) => Format::Pe,
            None if bytes.starts_with(b"\x7fELF") => Format::Elf,
            None => bail!("expected ELF, Mach-O, PE or an Apple static archive"),
        };
        match format {
            Format::MachO => macho::DeploymentAudit::parse(bytes).map(Self::MachO),
            Format::Pe => pe::Audit::parse(bytes).map(Self::Pe),
            Format::Elf => audit::Audit::parse(bytes).map(Self::Elf),
        }
    }

    fn check(
        &self,
        target: Option<&Target>,
        explicit_version: bool,
        apple: Option<&apple::Target>,
        deny_absolute: bool,
    ) -> Diagnostics<'_> {
        let mut d = Diagnostics::default();
        match self {
            Self::Apple(a) => {
                if let Some(t) = target {
                    d.errors.push(format!(
                        "{} static archive is incompatible with `{t}`",
                        a.platform.name
                    ));
                } else if let Some(t) = apple
                    && let Err(e) = a.check(t, false)
                {
                    d.errors.push(e.to_string());
                }
            }
            Self::Pe(a) => {
                if let Some(t) = target
                    && let Err(e) = a.check(t)
                {
                    d.errors.push(e.to_string());
                }
            }
            Self::MachO(a) => {
                d.errors = a.headers().errors(target, deny_absolute);
                d.warnings = a.warnings(target);
            }
            Self::Elf(a) => {
                if deny_absolute {
                    d.errors = resolver::absolute_paths(a);
                }
                if let Some(t) = target {
                    d.warnings = a.warnings_for(t, explicit_version);
                    match a.check(t) {
                        Ok(exceeding) => d.exceeding = exceeding,
                        Err(e) => d.incompatible = Some(e),
                    }
                }
            }
        }
        d
    }

    fn json(&self, target: Option<&Target>, diagnostics: &Diagnostics<'_>) -> Value {
        match self {
            Self::Apple(a) => {
                let (format, minimum) = if ios::matches_spec(a.platform.triple) {
                    ("ios-archive", "min_ios")
                } else {
                    ("apple-archive", "min_version")
                };
                json!({"format":format, "arch":a.platform.arch(), "platform":a.platform.triple, (minimum):a.minimum.to_string()})
            }
            Self::Pe(a) => a.json(),
            Self::MachO(a) => a.json_for_target(target),
            Self::Elf(a) => {
                let mut report = a.json();
                report["warnings"] = json!(diagnostics.warnings);
                report
            }
        }
    }
}

impl fmt::Display for Binary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Apple(a) => writeln!(
                f,
                "  platform:     {}\n  {:<13} {}",
                a.platform.triple,
                format!("min {}:", a.platform.name),
                a.minimum
            ),
            Self::Pe(a) => a.fmt(f),
            Self::MachO(a) => a.headers().fmt(f),
            Self::Elf(a) => a.fmt(f),
        }
    }
}

pub fn check_build(path: &Path, target: &Target) -> Result<()> {
    let bytes = std::fs::read(path)?;
    let binary = Binary::parse(&bytes, Some(target))?;
    let d = binary.check(Some(target), false, None, false);
    d.print_warnings(&path.display().to_string());
    if let Some(error) = d.incompatible {
        return Err(error);
    }
    if let (Some(last), Some(pin)) = (d.exceeding.last(), target.glibc()) {
        let details = d
            .exceeding
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "needs glibc {}, newer than {pin}, for\n{details}",
            last.glibc
        );
    }
    if !d.is_ok() {
        bail!("{}", d.errors.join("; "));
    }
    Ok(())
}

pub fn run(
    requested: Option<AuditTarget>,
    sysroot: Option<PathBuf>,
    json: bool,
    deny_absolute_rpath: bool,
    files: Vec<PathBuf>,
) -> Result<ExitCode> {
    let (target, apple_target, explicit_version) = match requested {
        Some(AuditTarget::Image {
            target,
            explicit_version,
        }) => (Some(target), None, explicit_version),
        Some(AuditTarget::Apple(t)) => (None, Some(t), false),
        None => (None, None, false),
    };
    let resolver = sysroot
        .as_deref()
        .zip(target.as_ref())
        .map(|(root, target)| resolver::Resolver::new(root, target))
        .transpose()?;
    let mut reports = Reports::default();
    let mut failed = Vec::new();
    for file in &files {
        let path = file.display().to_string();
        let audit = match Binary::read(file, apple_target.as_ref()) {
            Ok(audit) => audit,
            Err(e) if json => {
                reports.push(path, json!({}), vec![format!("{e:#}")]);
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut d = audit.check(
            target.as_ref(),
            explicit_version,
            apple_target.as_ref(),
            deny_absolute_rpath,
        );
        let mut report = json.then(|| audit.json(target.as_ref(), &d));
        if !json {
            render_primary_text(
                &path,
                &audit,
                &mut d,
                target.as_ref(),
                apple_target.as_ref(),
                resolver.is_some(),
            )?;
        }
        let mut errors = d.errors;
        if let Some(error) = d.incompatible {
            errors.push(error.to_string());
        }
        if !d.exceeding.is_empty()
            && let Some(t) = &target
        {
            errors.push(format!("needs a newer glibc than {t}"));
        }
        if let (Some(resolver), Binary::Elf(elf)) = (&resolver, audit) {
            let walked = walk_elf_dependencies(file, elf, resolver, deny_absolute_rpath);
            errors.extend(walked.walk_errors);
            let mut dependencies = Vec::new();
            for dep in walked.resolved {
                let chain = dep.chain.join(" -> ");
                let diagnostics = dep.errors.iter().map(|e| format!("{chain}: {e}"));
                if json {
                    errors.extend(diagnostics);
                    dependencies.push(dep.json(target.as_ref()));
                } else {
                    failed.extend(diagnostics);
                    if let (Some(child), Some(path), Some(t)) = (dep.audit, dep.path, &target) {
                        print_elf(&format!("{chain} ({path})"), &child, &child.warnings(t));
                    }
                }
            }
            if let Some(report) = &mut report {
                report["dependencies"] = Value::Array(dependencies);
            }
        }
        if let Some(mut report) = report {
            report["target"] = target
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| apple_target.as_ref().map(ToString::to_string))
                .into();
            reports.push(path, report, errors);
        } else if !errors.is_empty() {
            failed.push(format!("{path} {}", errors.join("; ")));
        }
    }
    if json {
        println!("{}", Value::Array(reports.files));
        if reports.failed {
            return Ok(ExitCode::FAILURE);
        }
    }
    if !failed.is_empty() {
        bail!("{}", failed.join("\n"));
    }
    Ok(ExitCode::SUCCESS)
}

struct WalkedDependencies {
    resolved: Vec<resolver::Dependency>,
    walk_errors: Vec<String>,
}

fn walk_elf_dependencies(
    file: &Path,
    audit: audit::Audit,
    resolver: &resolver::Resolver,
    deny_absolute_rpath: bool,
) -> WalkedDependencies {
    let mut walk_errors = Vec::new();
    if let Some(interpreter) = &audit.interpreter
        && let Err(e) = resolver.check_interpreter(interpreter)
    {
        walk_errors.push(format!("ELF interpreter {interpreter}: {e:#}"));
    }
    let resolved = match resolver.walk(file, audit, deny_absolute_rpath) {
        Ok(deps) => deps,
        Err(e) => {
            walk_errors.push(format!("{e:#}"));
            Vec::new()
        }
    };
    WalkedDependencies {
        resolved,
        walk_errors,
    }
}

fn render_primary_text(
    path: &str,
    audit: &Binary,
    d: &mut Diagnostics<'_>,
    target: Option<&Target>,
    apple_target: Option<&apple::Target>,
    has_resolver: bool,
) -> Result<()> {
    if let Binary::Elf(elf) = audit {
        print_elf(path, elf, &d.warnings);
        if !has_resolver && let Some(error) = d.incompatible.take() {
            return Err(error.context(path.to_owned()));
        }
        if let Some(t) = target
            && (!has_resolver || !d.exceeding.is_empty())
        {
            print_glibc_check(t, &d.exceeding);
        }
    } else {
        print!("{path}:\n{audit}");
        d.print_warnings(path);
        if d.is_ok() {
            if let Some(t) = target {
                println!("  target:       {t}: ok");
            }
            if let Some(t) = apple_target {
                println!("  target:       {t}: ok");
            }
        }
    }
    Ok(())
}

fn print_elf(path: &str, audit: &audit::Audit, warnings: &[String]) {
    print!("{path}:\n{audit}");
    for warning in warnings {
        println!("  warning:      {warning}");
    }
}

fn print_glibc_check(target: &Target, exceeding: &[&cargo_portable::audit::GlibcRequirement]) {
    let Some(last) = exceeding.last() else {
        println!("  target:       {target}: ok");
        return;
    };
    let (need, pin) = (last.glibc, target.glibc().unwrap());
    println!("  target:       {target}: needs glibc {need}, newer than {pin}, for");
    for req in exceeding {
        for line in req.to_string().lines() {
            println!("    {line}");
        }
    }
}
