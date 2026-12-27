//! Read-only discovery. Never prepare sysroots, wrapper directories or packs here.
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{Libc, Target, env_vars, expand_targets};
use cross_sysroot::target::DefaultLinker;
use cross_sysroot::toolchain::RustStd;
use cross_sysroot::{cache, clang, glibc, toolchain};
use serde::Serialize;
use serde_json::json;

use crate::cargo_config::CargoConfig;
use crate::cli::target::TargetKind;

mod msvc;
mod project;
pub use project::Project;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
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
struct Report {
    target: Option<String>,
    checks: Vec<Check>,
    json: bool,
    blocked: bool,
}

impl Report {
    fn new(json: bool) -> Self {
        Self {
            json,
            ..Self::default()
        }
    }

    fn add(&mut self, level: Level, check: &'static str, message: impl Into<String>) {
        self.blocked |= level == Level::Blocker;
        self.checks.push(Check {
            target: self.target.clone(),
            level: level.label(),
            check,
            message: message.into(),
        });
    }

    fn required(&mut self, check: &'static str, result: Result<()>) {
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

    fn finish(self) -> ExitCode {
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

fn baseline(t: &Target) -> Option<String> {
    match t.libc {
        Libc::Android(api) => Some(format!("Android API {api}")),
        Libc::Ohos if t.arch() == "loongarch64" => Some("experimental".into()),
        Libc::Glibc(v) => Some(format!("glibc {v}")),
        Libc::Bsd(_, major, minor) => Some(format!("{} {major}.{minor}", t.pack_part())),
        Libc::Darwin => Some(format!("macOS {}", t.macos_deployment_target())),
        Libc::Solarish(cross_sysroot::Solarish::Illumos) if t.arch() == "aarch64" => {
            Some("Braich 151059".into())
        }
        Libc::Haiku => Some("Haiku R1/beta6".into()),
        Libc::Solarish(cross_sysroot::Solarish::Solaris) => Some("Solaris 11.4".into()),
        _ => None,
    }
}

#[derive(Serialize)]
struct Mapping {
    baseline: Option<String>,
    clang: Option<String>,
    rust: String,
}

#[derive(Serialize)]
struct TargetRow {
    installed: Option<bool>,
    mappings: Vec<Mapping>,
    target: String,
}

pub fn list(json: bool, config: Result<&CargoConfig>) -> Result<ExitCode> {
    let tc = config.and_then(CargoConfig::toolchain);
    if let Err(e) = &tc {
        eprintln!("Rust installation status unknown: {e:#}");
    }
    if !json {
        println!(
            "{:<36} {:<13} {:<14} CLANG TARGET",
            "SUPPORTED TARGET", "RUST STD", "BASELINE"
        );
    }
    let mut rows = Vec::new();
    for spec in TargetKind::supported_specs() {
        // Show a usable example for targets without a default API.
        let android_spec;
        let spec = if cross_sysroot::android::TRIPLES.contains(&spec) {
            let floor = cross_sysroot::android::minimum_api(spec.split('-').next().unwrap());
            android_spec = format!("{spec}.{floor}");
            &android_spec
        } else {
            spec
        };
        let kind = TargetKind::of(spec);
        let mappings: Vec<_> = match kind {
            TargetKind::Wasm(_) | TargetKind::Sgx => {
                vec![Mapping {
                    rust: spec.to_owned(),
                    clang: kind.standalone_only().then(|| spec.to_owned()),
                    baseline: None,
                }]
            }
            TargetKind::Apple(_, platform) => {
                vec![Mapping {
                    rust: spec.to_owned(),
                    clang: Some(platform.clang_triple()),
                    baseline: Some(format!("{} {}", platform.name, platform.floor)),
                }]
            }
            TargetKind::Native => expand_targets(&[spec])?
                .0
                .into_iter()
                .map(|t| Mapping {
                    baseline: baseline(&t),
                    clang: Some(t.clang_triple()),
                    rust: t.triple,
                })
                .collect(),
        };
        let installed = tc.as_ref().ok().map(|tc| {
            mappings
                .iter()
                .all(|m| tc.check_target_installed(&m.rust).is_ok())
        });
        if json {
            rows.push(TargetRow {
                target: spec.to_owned(),
                installed,
                mappings,
            });
        } else {
            let status = match installed {
                Some(true) => "installed",
                Some(false) => "not installed",
                None => "unknown",
            };
            for Mapping {
                rust,
                clang,
                baseline,
            } in mappings
            {
                let base = baseline.as_deref().unwrap_or("-");
                let clang = clang.as_deref().unwrap_or("- (Rust only)");
                print!("{spec:<36} {status:<13} {base:<14} {clang}");
                if spec != rust {
                    print!(" (Rust: {rust})");
                } else if let Some(label) = kind.list_label() {
                    print!(" ({label})");
                }
                println!();
            }
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    }
    Ok(ExitCode::SUCCESS)
}

fn check_baseline(t: &Target) -> Result<()> {
    match t.libc {
        Libc::Glibc(_) => glibc::check_version(t)?,
        Libc::Bsd(..) => cross_sysroot::bsd::check_target(t)?,
        Libc::Darwin => {
            t.macos_deployment_version().context(
                "invalid macOS deployment target; unset MACOSX_DEPLOYMENT_TARGET or use e.g. 11.0",
            )?;
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn mold_path(t: &Target) -> Result<PathBuf> {
    toolchain::which("mold").with_context(|| format!("{t} requires mold; install mold on PATH"))
}

fn check_mold(t: &Target, report: &mut Report) -> Result<()> {
    let path = mold_path(t)?;
    let output = Command::new(&path)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot run {} --version", path.display()))?;
    ensure!(
        output.status.success(),
        "{} --version failed",
        path.display()
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout.split_whitespace().nth(1).unwrap_or("unknown");
    report.add(
        Level::Ok,
        "mold",
        format!("mold: {} ({version})", path.display()),
    );
    // Only some native objects use unaligned pointer relocations. Older
    // linkers can still work for Rust-only builds and backported fixes.
    let mut parts = version.split('.').map(|s| s.parse::<u32>().ok());
    let release = parts.next().flatten().zip(parts.next().flatten());
    if t.arch_family() == "sparc64" && release.is_none_or(|v| v < (2, 41)) {
        report.add(
            Level::Warning,
            "mold",
            "SPARC64 C/C++ objects with R_SPARC_UA64 relocations may fail to link; use mold 2.41.0 or newer",
        );
    }
    Ok(())
}

pub(crate) fn bfd_path(t: &Target, emulation: &str) -> Result<PathBuf> {
    toolchain::find_bfd(emulation).with_context(|| format!("{t}"))
}

fn check_bfd(t: &Target, emulation: &str, report: &mut Report) -> Result<()> {
    let path = bfd_path(t, emulation)?;
    let output = Command::new(&path)
        .arg("--version")
        .output()
        .with_context(|| format!("cannot run {} --version", path.display()))?;
    ensure!(
        output.status.success(),
        "{} --version failed",
        path.display()
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().next().unwrap_or("GNU ld").trim();
    report.add(
        Level::Ok,
        "ld",
        format!("GNU ld ({emulation}): {} ({line})", path.display()),
    );
    Ok(())
}

fn check_sdk(t: &Target, tc: Option<&toolchain::Toolchain>, report: &mut Report) -> Result<()> {
    match t.libc {
        Libc::Android(api) if cross_sysroot::android::portable_for(t)? => {
            let status = cross_sysroot::android::portable_status(t, api)?;
            report.add(Level::Ok, "sdk", format!("Portable Android API {api}: {status}"));
        }
        Libc::Android(_) => {
            let c = clang::find(t)?;
            report.add(Level::Ok, "sdk", format!("Android NDK C/C++: {} ({})", c.exe.display(), c.version()?));
        }
        Libc::Msvc => msvc::check(t, report)?,
        Libc::Darwin => match std::env::var_os(env_vars::SDKROOT).map(PathBuf::from) {
            Some(root) => {
                ensure!(
                    root.join("usr/lib/libSystem.tbd").is_file(),
                    "SDKROOT={} lacks usr/lib/libSystem.tbd; unset SDKROOT to use bundled stubs or point it to a macOS SDK",
                    root.display()
                );
                report.add(Level::Ok, "sdk", format!("macOS SDK: {}", root.display()));
            }
            None => report.add(Level::Optional, "sdk",
                "Using bundled macOS stubs. For a full SDK, set SDKROOT to the path from `cargo portable fetch-macos-sdk`."
            ),
        },
        Libc::Mingw => {
            let Some(tc) = tc else { return Ok(()) };
            if cross_sysroot::mingw::imports_available(tc, t)? {
                report.add(Level::Ok, "sdk", "MinGW import libraries are cached or available locally.");
            } else if t.triple == "i686-pc-windows-gnullvm" {
                report.add(Level::Info, "sdk", "The first build may download LLVM-MinGW for its i686 UCRT libraries (84 MB).");
            } else {
                report.add(Level::Info, "sdk", "The first build may download rust-mingw import libraries.");
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_cache(report: &mut Report) -> Result<()> {
    let root = std::path::absolute(cache::root()?)?;
    for path in root.ancestors() {
        if !path.try_exists()? {
            continue;
        }
        let meta = path.metadata()?;
        ensure!(meta.is_dir(), "{} is not a directory", path.display());
        ensure!(
            !meta.permissions().readonly(),
            "{} is read-only",
            path.display()
        );
        let state = if path == root {
            "exists"
        } else {
            "not created yet"
        };
        report.add(
            Level::Ok,
            "cache",
            format!("Cache: {} ({state})", root.display()),
        );
        return Ok(());
    }
    bail!("no accessible parent for {}", root.display())
}

fn check_clang(t: &Target, rust: Option<&toolchain::Probe<'_>>, report: &mut Report) -> Result<()> {
    if matches!(t.libc, Libc::Android(_)) && !cross_sysroot::android::portable_for(t)? {
        return Ok(());
    }
    let libstdcxx = cargo_portable::Libstdcxx::from_env(t)?;
    if let Some(lib) = &libstdcxx {
        report.add(
            Level::Optional,
            "clang",
            format!("C++ runtime: {}", lib.archive.display()),
        );
    }
    let compiler = clang::find_read_only_with_probe(t, rust, |err| {
        report.add(
            Level::Warning,
            "clang",
            format!("embedded clang unavailable: {err:#}; falling back to a system compiler"),
        );
    })?;
    let description = match &compiler {
        Some(c) => format!("{} ({})", c.exe.display(), c.version()?),
        None => format!(
            "embedded clang {} (archive checked, driver not run)",
            clang::EMBEDDED_MAJOR
        ),
    };
    if t.libc == Libc::Ohos {
        report.add(
            Level::Ok,
            "clang",
            format!("OpenHarmony startup, libunwind and C: {description}"),
        );
    }
    if t.is_hurd() || t.libc == Libc::Haiku {
        report.add(
            Level::Optional,
            "clang",
            format!("C: {description}; no C++"),
        );
        return Ok(());
    }
    if t.bsd() == Some(cross_sysroot::Bsd::DragonFly) {
        report.add(
            Level::Ok,
            "clang",
            format!("DragonFly 6.4.2 CRT, unwinder and C: {description}; no C++"),
        );
        return Ok(());
    }
    if let Libc::Solarish(_) = t.libc {
        report.add(Level::Optional, "clang", format!("C: {description}"));
        report.add(
            Level::Optional,
            "clang",
            "C++ is not supported: libc++ supports neither illumos nor Solaris",
        );
        return Ok(());
    }
    if t.libc != Libc::Ohos {
        report.add(Level::Optional, "clang", format!("C/C++: {description}"));
    }
    if t.triple == "wasm32-wasip3" {
        report.add(
            Level::Optional,
            "clang",
            "WASIp3 C/C++ objects need cooperative threading support (e.g. Clang 23)",
        );
    }
    if t.libc == Libc::Msvc {
        report.add(Level::Optional, "clang", "C++ uses the MSVC SDK");
    } else if libstdcxx.is_none() {
        let pack = match compiler {
            Some(c) => match c.libcxx_pack(t) {
                Ok(pack) => pack,
                Err(e) => {
                    report.add(Level::Optional, "clang", format!("{e:#}"));
                    return Ok(());
                }
            },
            None => cross_sysroot::libcxx::Pack::Current,
        };
        report.add(
            Level::Optional,
            "clang",
            format!("C++ pack: {}", pack.name()),
        );
    }
    Ok(())
}

fn check_search_paths(t: &Target, native: bool, report: &mut Report) {
    for (key, resource) in [
        (env_vars::CPATH, "headers"),
        (env_vars::C_INCLUDE_PATH, "C headers"),
        (env_vars::CPLUS_INCLUDE_PATH, "C++ headers"),
        (env_vars::OBJC_INCLUDE_PATH, "Objective-C headers"),
        (env_vars::OBJCPLUS_INCLUDE_PATH, "Objective-C++ headers"),
        (env_vars::LIBRARY_PATH, "libraries"),
        (env_vars::COMPILER_PATH, "compiler tools"),
        (env_vars::GCC_EXEC_PREFIX, "compiler tools and headers"),
        (env_vars::PKG_CONFIG_PATH, "pkg-config packages"),
        (env_vars::PKG_CONFIG_LIBDIR, "pkg-config packages"),
        (
            env_vars::PKG_CONFIG_SYSROOT_DIR,
            "pkg-config headers and libraries",
        ),
        (env_vars::CMAKE_PREFIX_PATH, "CMake packages"),
        (env_vars::CMAKE_INCLUDE_PATH, "CMake headers"),
        (env_vars::CMAKE_LIBRARY_PATH, "CMake libraries"),
    ] {
        if std::env::var_os(key).is_none_or(|v| v.is_empty()) {
            continue;
        }
        // Only these settings go through pkg-config-rs or cmake-rs. Clang
        // reads CPATH directly, even if CPATH_<target> is also set.
        let remedy = if key.starts_with("PKG_CONFIG_") || key == env_vars::CMAKE_PREFIX_PATH {
            let keys = cargo_portable::target_env_keys(key, t, native);
            if keys[..3].iter().any(|k| std::env::var_os(k).is_some()) {
                continue;
            }
            format!("set {} for target dependencies", keys[1])
        } else if matches!(key, env_vars::COMPILER_PATH | env_vars::GCC_EXEC_PREFIX) {
            "select the compiler with CLANG if needed".to_owned()
        } else {
            "use --native-prefix for target headers and libraries".to_owned()
        };
        report.add(
            Level::Warning,
            "host-search-path",
            format!(
                "{key} may expose host {resource} to {t}; unset {key} for this build and {remedy}"
            ),
        );
    }
}

fn report_std(report: &mut Report, triple: &str, lib: PathBuf, installed: Result<RustStd>) {
    match installed {
        Ok(RustStd::Install(name)) => report.add(
            Level::Info,
            "rust-std",
            format!("Will run `rustup target add {triple} --toolchain {name}`"),
        ),
        Ok(RustStd::Build) => report.add(
            Level::Ok,
            "rust-std",
            "No prebuilt std; using nightly build-std with rust-src",
        ),
        Ok(RustStd::Installed) => report.add(
            Level::Ok,
            "rust-std",
            format!("Rust standard library: {}", lib.display()),
        ),
        Err(e) => report.add(Level::Blocker, "rust-std", format!("{e:#}")),
    }
}

pub fn doctor_error(
    spec: &str,
    json: bool,
    check: &'static str,
    error: anyhow::Error,
) -> Result<ExitCode> {
    if !json {
        return Err(error);
    }
    let mut report = Report {
        target: Some(spec.to_owned()),
        ..Report::new(true)
    };
    report.add(Level::Blocker, check, format!("{error:#}"));
    Ok(report.finish())
}

fn doctor_targets<'a>(
    spec: &'a str,
    project: Option<&Project>,
) -> Result<(Option<&'a str>, Vec<Target>)> {
    let rust_only = TargetKind::of(spec).rust_only()?;
    let targets = if rust_only.is_some() {
        ensure!(
            project.is_none(),
            "`{spec}` has no native Cargo wrappers; --project checks require a native toolchain"
        );
        Vec::new()
    } else {
        expand_targets(&[spec])?.0
    };
    Ok((rust_only, targets))
}

pub fn doctor(
    spec: &str,
    json: bool,
    project: Option<&Project>,
    config: &CargoConfig,
) -> Result<ExitCode> {
    let (rust_only, targets) = match doctor_targets(spec, project) {
        Ok(targets) => targets,
        Err(e) => return doctor_error(spec, json, "target", e),
    };
    let mut report = Report::new(json);
    if targets.len() > 1 && project.is_some_and(|p| p.prefix.is_some()) {
        report.add(
            Level::Warning,
            "native-prefix",
            "--native-prefix requires a single build target; check each architecture separately",
        );
    }
    let rust = config.probe_toolchain();
    let tc = rust.as_ref().map(|probe| probe.toolchain());
    match tc {
        Ok(tc) => {
            report.add(
                Level::Ok,
                "rustc",
                format!(
                    "rustc {} ({}), sysroot: {}",
                    tc.release,
                    tc.host,
                    tc.sysroot.display()
                ),
            );
            let lld = tc.rust_lld();
            report.add(
                Level::Info,
                "rust-lld",
                format!("rust-lld: {}", lld.display()),
            );
            report.required(
                "rust-lld",
                toolchain::run(tc.lld("gnu").arg("--version"))
                    .context("cannot run rust-lld; reinstall the selected Rust toolchain"),
            );
        }
        Err(e) => report.add(
            Level::Blocker,
            "rustc",
            format!("install the selected Rust toolchain or fix RUSTC: {e:#}"),
        ),
    }
    if let Some(triple) = rust_only {
        report.target = Some(spec.to_owned());
        let kind = TargetKind::of(spec).doctor_label();
        report.add(
            Level::Info,
            "target",
            format!("Target: {spec} ({kind}, no native wrappers)"),
        );
        if let Ok(tc) = &tc {
            report_std(
                &mut report,
                triple,
                tc.target_libdir(triple),
                tc.rust_std(triple),
            );
        }
    } else {
        let cache = check_cache(&mut report)
            .context("set CARGO_PORTABLE_CACHE_DIR to a writable directory");
        report.required("cache", cache);
    }
    for t in &targets {
        report.target = Some(t.to_string());
        report.add(
            Level::Info,
            "target",
            format!("Target: {t} (clang: {})", t.clang_triple()),
        );
        if !Target::supported_triples().any(|s| s == t.triple) {
            report.add(
                Level::Blocker,
                "target",
                format!("unsupported mapping `{t}`; see `cargo portable targets`"),
            );
            continue;
        }
        if let Some(base) = baseline(t) {
            report.add(
                Level::Info,
                "baseline",
                format!("Deployment baseline: {base}"),
            );
            report.required("baseline", check_baseline(t));
            if let Some(warning) = glibc::sanitizer_warning(t) {
                report.add(Level::Warning, "baseline", warning);
            }
        }
        if t.triple == "x86_64-unknown-linux-gnumsan" {
            report.add(Level::Warning, "msan", "MemorySanitizer needs instrumented native dependencies. Uninstrumented C or C++ libraries can cause false uninitialized-memory reports at runtime; audit cannot check instrumentation.");
        }
        match t.default_linker() {
            DefaultLinker::Mold => {
                let mold = check_mold(t, &mut report);
                report.required("mold", mold);
            }
            DefaultLinker::Bfd(emulation) => {
                let bfd = check_bfd(t, emulation, &mut report);
                report.required("ld", bfd);
            }
            DefaultLinker::RustLld => {}
        }
        if let Ok(tc) = &tc {
            let lib = tc.target_libdir(&t.triple);
            let installed = tc.rust_std(&t.triple).and_then(|source| {
                if matches!(source, RustStd::Build) && t.libc == Libc::Musl {
                    clang::find_read_only_with_probe(t, rust.as_ref().ok(), |_| {})?;
                } else if matches!(source, RustStd::Installed)
                    && matches!(t.libc, Libc::Musl | Libc::Wasi)
                {
                    ensure!(
                        lib.join("self-contained/libc.a").is_file(),
                        "missing self-contained/libc.a; reinstall the {} Rust target",
                        t.triple
                    );
                }
                Ok(source)
            });
            report_std(&mut report, &t.triple, lib, installed);
        }
        let sdk = check_sdk(t, tc.ok(), &mut report);
        report.required("sdk", sdk);
        let clang = check_clang(t, rust.as_ref().ok(), &mut report);
        if t.libc == Libc::Ohos {
            report.required("clang", clang);
        } else if let Err(e) = clang {
            report.add(
                if t.bsd() == Some(cross_sysroot::Bsd::DragonFly) {
                    Level::Blocker
                } else {
                    Level::Optional
                },
                "clang",
                format!("{e:#}; for native dependencies set CLANG to a working clang or zig"),
            );
        }
        let native = tc.as_ref().is_ok_and(|tc| tc.host == t.triple);
        if !native
            || matches!(t.libc, Libc::Glibc(_))
            || project.is_some_and(|p| p.prefix.is_some())
        {
            check_search_paths(t, native, &mut report);
        }
        if let Some(project) = project {
            project.check(t, native, &mut report);
        }
    }
    Ok(report.finish())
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
