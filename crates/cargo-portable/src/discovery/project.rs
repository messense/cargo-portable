//! Project checks are hints: metadata cannot tell which probes build.rs will run.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{
    Libc, Target, audit::Audit, env_vars, find_pkg_config, macho, pe, pkg_config_libdir,
    resolve_native_prefix, target_env_keys,
};
use object::read::archive::ArchiveFile;
use object::{Architecture, BinaryFormat, FileKind, Object, ObjectKind, SubArchitecture};
use serde_json::Value;

use super::{Level, Report};
use crate::commands::native;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Project {
    pub manifest: Option<PathBuf>,
    pub prefix: Option<PathBuf>,
}

impl Project {
    pub(super) fn check(&self, t: &Target, native: bool, report: &mut Report) {
        let prefix = match self
            .prefix
            .as_deref()
            .map(resolve_native_prefix)
            .transpose()
        {
            Ok(prefix) => prefix,
            Err(e) => {
                report.add(Level::Warning, "native-prefix", e.to_string());
                None
            }
        };
        if let Some(root) = &prefix {
            check_prefix(root, t, report);
        }
        let (names, locked) = match self.dependencies(t, report) {
            Ok(names) => names,
            Err(e) => {
                report.add(
                    Level::Warning,
                    "metadata",
                    format!("Cannot inspect project: {e:#}"),
                );
                return;
            }
        };
        if !locked && names.contains("pkg-config") {
            check_pkg_config(t, native, prefix.as_deref(), report);
        }
        if names.contains("bindgen") {
            check_bindgen(t, native, prefix.is_some(), report);
        }
    }

    fn dependencies(&self, t: &Target, report: &mut Report) -> Result<(BTreeSet<String>, bool)> {
        let mut cmd = Command::new(crate::commands::cargo::cargo());
        cmd.env(cargo_portable::env_vars::RUSTUP_AUTO_INSTALL, "0")
            .args([
                "metadata",
                "--format-version",
                "1",
                "--frozen",
                "--filter-platform",
                &t.triple,
            ]);
        if let Some(path) = &self.manifest {
            cmd.arg("--manifest-path").arg(path);
        }
        let mut out = cmd.output().context("failed to run `cargo metadata`")?;
        // A fresh checkout may lack a lockfile or cached dependency sources.
        // Still inspect direct declarations without changing the workspace.
        if !out.status.success() {
            let reason = String::from_utf8_lossy(&out.stderr);
            let fallback = cmd.arg("--no-deps").output()?;
            ensure!(
                fallback.status.success(),
                "`cargo metadata` failed: {}",
                reason.trim()
            );
            report.add(Level::Warning, "metadata", format!("Only workspace declarations available; run `cargo fetch` for a resolved graph. `cargo metadata --frozen` failed: {}", reason.trim()));
            out = fallback;
        }
        let metadata: Value =
            serde_json::from_slice(&out.stdout).context("invalid cargo metadata")?;
        let declaration = &metadata["metadata"]["portable"]["native"];
        let root = metadata["workspace_root"]
            .as_str()
            .context("cargo metadata missing workspace root")?;
        let check = native::check_lock(declaration, t, Path::new(root));
        let locked = !matches!(check, Ok(false));
        if locked {
            if self.prefix.is_some() {
                report.add(
                    Level::Warning,
                    "native-lock",
                    "Remove --native-prefix to use Portable.lock",
                );
            }
            match check {
                Ok(_) => report.add(
                    Level::Ok,
                    "native-lock",
                    "Portable.lock matches the workspace request; builds use built-in pkg-config",
                ),
                Err(err) => report.add(Level::Warning, "native-lock", format!("{err:#}")),
            }
        }
        let packages = metadata["packages"]
            .as_array()
            .context("cargo metadata missing packages")?;
        let active = build_dependencies(&metadata);
        let mut names = BTreeSet::new();
        for pkg in packages {
            if let Some(ids) = &active
                && !ids.contains(pkg["id"].as_str().context("missing package id")?)
            {
                continue;
            }
            let name = pkg["name"].as_str().context("missing package name")?;
            names.insert(name.to_owned());
            if let Some(links) = pkg["links"].as_str() {
                report.add(
                    Level::Info,
                    "links",
                    format!("{name} declares links = `{links}`"),
                );
            }
            if active.is_none() {
                for dep in pkg["dependencies"].as_array().into_iter().flatten() {
                    if dep["kind"] != "dev"
                        && dep["optional"] != true
                        && let Some(name) = dep["name"].as_str()
                    {
                        names.insert(name.to_owned());
                    }
                }
            }
        }
        let hints = names
            .iter()
            .map(String::as_str)
            .filter(|n| {
                n.ends_with("-sys") || matches!(*n, "cc" | "cmake" | "pkg-config" | "bindgen")
            })
            .collect::<Vec<_>>();
        report.add(
            Level::Info,
            "metadata",
            if hints.is_empty() {
                "Cargo metadata: no common native dependency helpers detected".into()
            } else {
                format!(
                    "Cargo metadata: possible native dependencies: {}",
                    hints.join(", ")
                )
            },
        );
        Ok((names, locked))
    }
}

// Cargo includes dev dependencies and unrelated workspace packages even with
// --filter-platform. Follow normal and build edges from the selected roots.
fn build_dependencies(metadata: &Value) -> Option<HashSet<&str>> {
    let resolve = &metadata["resolve"];
    let nodes: HashMap<_, _> = resolve["nodes"]
        .as_array()?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let mut pending = match resolve["root"].as_str() {
        Some(root) => vec![root],
        None => metadata["workspace_default_members"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .collect(),
    };
    let mut active = HashSet::new();
    while let Some(id) = pending.pop() {
        if !active.insert(id) {
            continue;
        }
        let node = nodes.get(id)?;
        let bundled = node["features"]
            .as_array()?
            .iter()
            .any(|f| f == "bundled" || f == "vendored");
        for dep in node["deps"].as_array()? {
            if bundled && dep["name"] == "pkg_config" {
                continue;
            }
            if dep["dep_kinds"]
                .as_array()?
                .iter()
                .any(|k| k["kind"] != "dev")
            {
                pending.push(dep["pkg"].as_str()?);
            }
        }
    }
    Some(active)
}

fn contains_file(dir: &Path, matches: impl Fn(&Path) -> bool) -> bool {
    fs::read_dir(dir).is_ok_and(|mut files| files.any(|f| f.is_ok_and(|f| matches(&f.path()))))
}

fn check_pkg_config(t: &Target, native: bool, prefix: Option<&Path>, report: &mut Report) {
    let setting = |key| {
        target_env_keys(key, t, native)
            .into_iter()
            .find_map(|k| env::var_os(&k).map(|v| (k, v)))
    };
    let custom = setting("PKG_CONFIG");
    if !native {
        match setting("PKG_CONFIG_ALLOW_CROSS") {
            Some((key, value)) if value == "0" => report.add(
                Level::Warning,
                "pkg-config",
                format!("{key}=0 disables cross probes; unset it to use the target wrapper"),
            ),
            None if prefix.is_none()
                && custom.is_none()
                && setting("PKG_CONFIG_SYSROOT_DIR").is_none()
                && (setting("PKG_CONFIG_PATH").is_some()
                    || setting("PKG_CONFIG_LIBDIR").is_some()) =>
            {
                report.add(Level::Warning, "pkg-config", format!("Explicit search paths alone disable the default wrapper. Set PKG_CONFIG_SYSROOT_DIR_{} to the target sysroot or use --native-prefix", env_vars::tool_target_suffix(&t.triple)));
            }
            _ => {}
        }
    }
    if let Some(tool) = find_pkg_config(custom.as_ref().map(|(_, v)| v.clone()))
        && Command::new(&tool)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    {
        report.add(
            Level::Ok,
            "pkg-config",
            format!("pkg-config: {}", tool.display()),
        );
    } else {
        report.add(
            Level::Warning,
            "pkg-config",
            "Cannot run pkg-config; install pkg-config or pkgconf on the host or fix PKG_CONFIG",
        );
    }
    let mut dirs = Vec::new();
    for key in ["PKG_CONFIG_PATH", "PKG_CONFIG_LIBDIR"] {
        if let Some((var, value)) = setting(key) {
            for path in env::split_paths(&value).filter(|p| !p.as_os_str().is_empty()) {
                if !path.is_dir() {
                    report.add(
                        Level::Warning,
                        "pkg-config",
                        format!("{var}: missing directory {}", path.display()),
                    );
                }
                dirs.push(path);
            }
        } else if key == "PKG_CONFIG_LIBDIR"
            && let Some(root) = prefix
        {
            match pkg_config_libdir(root) {
                Ok(paths) => dirs.extend(env::split_paths(&paths)),
                Err(e) => report.add(Level::Warning, "pkg-config", e.to_string()),
            }
        }
    }
    if let Some((key, root)) = setting("PKG_CONFIG_SYSROOT_DIR")
        && !Path::new(&root).is_dir()
    {
        report.add(
            Level::Warning,
            "pkg-config",
            format!("{key} must point to a target sysroot directory"),
        );
    }
    if let Some(dir) = dirs.iter().find(|dir| {
        contains_file(dir, |p| {
            p.extension().is_some_and(|ext| ext == "pc") && p.is_file()
        })
    }) {
        report.add(
            Level::Info,
            "pkg-config",
            format!("Found .pc files in {}", dir.display()),
        );
    } else if custom.is_none() && (!native || t.glibc().is_some() || prefix.is_some()) {
        report.add(Level::Warning, "pkg-config", format!("No target .pc files found; use --native-prefix, configure PKG_CONFIG_PATH_{} and its target sysroot or enable a vendored feature", env_vars::tool_target_suffix(&t.triple)));
    }
}

fn check_bindgen(t: &Target, native: bool, prefix: bool, report: &mut Report) {
    let override_key = target_env_keys("BINDGEN_EXTRA_CLANG_ARGS", t, native)
        .into_iter()
        .find(|k| env::var_os(k).is_some());
    let enabled = env::var_os(cargo_portable::env_vars::CARGO_PORTABLE_BINDGEN)
        .map_or(!native, |v| cargo_portable::env_vars::parse_flag(Some(&v)));
    if !enabled && !native {
        report.add(Level::Warning, "bindgen", "Target header flags disabled; set CARGO_PORTABLE_BINDGEN=1 or supply target flags to avoid parsing host headers");
    } else if let Some(key) = override_key
        && prefix
    {
        report.add(
            Level::Info,
            "bindgen",
            format!(
                "{key} overrides automatic bindgen flags; include the target and prefix headers"
            ),
        );
    } else if enabled {
        report.add(
            Level::Info,
            "bindgen",
            format!(
                "Automatic target headers via BINDGEN_EXTRA_CLANG_ARGS_{}",
                env_vars::tool_target_suffix(&t.triple)
            ),
        );
    }
    if let Some(path) = env::var_os(env_vars::LIBCLANG_PATH) {
        let path = PathBuf::from(path);
        let libclang = |p: &Path| {
            p.is_file()
                && p.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    (name.starts_with("libclang.")
                        || name.starts_with("libclang-")
                        || name == "clang.dll")
                        && !name.contains("clang-cpp")
                        && (name.contains(".so")
                            || name.ends_with(".dylib")
                            || name.ends_with(".dll"))
                })
        };
        if !libclang(&path) && !contains_file(&path, libclang) {
            report.add(
                Level::Warning,
                "bindgen",
                format!(
                    "No host libclang found at LIBCLANG_PATH={}; install libclang or fix the path",
                    path.display()
                ),
            );
        }
    } else {
        report.add(
            Level::Info,
            "bindgen",
            "bindgen needs host libclang; set LIBCLANG_PATH if it is not discoverable",
        );
    }
}

fn check_prefix(root: &Path, t: &Target, report: &mut Report) {
    if !root.join("include").is_dir() {
        report.add(
            Level::Warning,
            "native-prefix",
            format!("Missing {}/include; install target headers", root.display()),
        );
    }
    let mut libs = BTreeSet::new();
    for dir in [root.join("lib"), root.join("lib64")] {
        if !dir.is_dir() {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) => {
                report.add(
                    Level::Warning,
                    "native-prefix",
                    format!("{}: {e}", dir.display()),
                );
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if (name.ends_with(".so")
                || name.contains(".so.")
                || name.ends_with(".a")
                || name.ends_with(".dylib")
                || name.ends_with(".dll"))
                && path.is_file()
            {
                libs.insert(path.canonicalize().unwrap_or(path));
            }
        }
    }
    if libs.is_empty() {
        report.add(
            Level::Warning,
            "native-prefix",
            format!(
                "No native libraries found under {}/lib or lib64",
                root.display()
            ),
        );
    }
    for path in libs {
        match fs::read(&path)
            .map_err(Into::into)
            .and_then(|data| check_library(&data, t))
        {
            Ok(()) => report.add(
                Level::Ok,
                "native-prefix",
                format!("{}: matches {t}", path.display()),
            ),
            Err(e) => report.add(
                Level::Warning,
                "native-prefix",
                format!("{}: {e:#}; check the library build for {t}", path.display()),
            ),
        }
    }
}

fn check_library(data: &[u8], t: &Target) -> Result<()> {
    if data.starts_with(&object::archive::MAGIC) {
        let archive = ArchiveFile::parse(data)?;
        let mut checked = false;
        for member in archive.members() {
            let member = member?;
            let bytes = member.data(data)?;
            let name = || String::from_utf8_lossy(member.name()).into_owned();
            if bytes.starts_with(b"\x7fELF") {
                Audit::parse(bytes)
                    .and_then(|elf| elf.check_arch(t))
                    .with_context(name)?;
                checked = true;
                continue;
            }
            let (format, arch, sub) = match FileKind::parse(bytes) {
                Ok(FileKind::CoffImport) => {
                    let import = object::read::coff::ImportFile::parse(bytes).with_context(name)?;
                    (
                        BinaryFormat::Coff,
                        import.architecture(),
                        import.sub_architecture(),
                    )
                }
                Ok(FileKind::Coff | FileKind::CoffBig | FileKind::MachO32 | FileKind::MachO64) => {
                    let file = object::File::parse(bytes).with_context(name)?;
                    ensure!(
                        file.kind() == ObjectKind::Relocatable,
                        "{}: expected a relocatable object",
                        name()
                    );
                    (file.format(), file.architecture(), file.sub_architecture())
                }
                _ => continue,
            };
            let format_matches = (format == BinaryFormat::MachO && t.libc == Libc::Darwin)
                || (format == BinaryFormat::Coff && t.is_windows());
            let arch_matches = match arch {
                Architecture::I386 => t.arch_family() == "x86",
                // ARM64EC can link x64 objects, but not native ARM64 ones.
                Architecture::X86_64 => matches!(t.arch(), "x86_64" | "arm64ec"),
                Architecture::Aarch64 if sub == Some(SubArchitecture::Arm64EC) => {
                    t.arch() == "arm64ec"
                }
                Architecture::Aarch64 => t.arch() == "aarch64",
                _ => false,
            };
            ensure!(
                format_matches && arch_matches,
                "{}: incompatible {format:?} {arch:?} object for {t}",
                name()
            );
            checked = true;
        }
        ensure!(
            checked,
            "cannot verify archive without recognized native objects"
        );
    } else if macho::Audit::recognizes(data) {
        let errors = macho::Audit::parse(data)?.errors(Some(t), false);
        ensure!(errors.is_empty(), "{}", errors.join(", "));
    } else if pe::Audit::recognizes(data) {
        pe::Audit::parse(data)?.check(t)?;
    } else {
        let elf = Audit::parse(data)?;
        elf.check_arch(t)?;
        if let Some(req) = elf.min_glibc()
            && t.glibc().is_none_or(|pin| req.glibc > pin)
        {
            bail!("requires {} which is incompatible with {t}", req.name);
        }
    }
    Ok(())
}
