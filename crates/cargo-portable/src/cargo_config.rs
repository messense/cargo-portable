//! Unified Cargo configuration loader.
//!
//! `cargo-config2` discovers Cargo config files, but does not follow `include`
//! entries or merge `--config` CLI overrides. This module loads the hierarchy
//! once into immutable layers and exposes resolved `rustc`, `net.offline`,
//! target settings, and compiler flags without mutating process environment
//! variables.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use cargo_config2::Flags;
use cargo_portable::env_vars;
use toml::Value;

pub fn global_flags(upper: &str) -> Option<Flags> {
    if let Ok(s) = std::env::var(format!("CARGO_ENCODED_{upper}")) {
        return Some(Flags::from_encoded(&s));
    }
    std::env::var(upper)
        .ok()
        .map(|s| Flags::from_space_separated(&s))
}

struct Layer {
    value: Value,
    /// Directory relative paths in this layer resolve against: the parent of
    /// `.cargo/` for config files, or `cwd` for CLI `--config` overrides.
    root: PathBuf,
}

#[derive(Default)]
pub struct CargoConfig {
    cwd: PathBuf,
    files: Vec<Layer>,
    cli: Vec<Layer>,
}

pub struct UserFlags {
    pub effective: Flags,
    // Cargo merges target variables with target config, but setting one
    // masks build.rustflags entirely. Only the latter needs copying in full.
    target_env: Option<Flags>,
}

impl UserFlags {
    // Setting target rustflags masks build.rustflags. Move that fallback into
    // the override, leaving actual target settings for Cargo to merge.
    pub fn take_build_flags(&mut self) -> Vec<String> {
        if self.target_env.is_none() {
            std::mem::take(&mut self.effective.flags)
        } else {
            Vec::new()
        }
    }

    pub fn target_env(&self) -> &Flags {
        self.target_env.as_ref().unwrap_or(&self.effective)
    }

    pub fn has_target_linker(&self) -> bool {
        self.target_env.is_some()
            && self
                .effective
                .flags
                .iter()
                .any(|f| f.starts_with("-Clinker=") || f.starts_with("linker="))
    }

    pub fn into_export(self, multi: bool) -> Flags {
        if multi {
            self.target_env.unwrap_or(self.effective)
        } else {
            self.effective
        }
    }
}

impl CargoConfig {
    /// A single override layer without project or Cargo home configuration.
    #[cfg(test)]
    pub fn for_test(toml: &str) -> Self {
        Self {
            cli: vec![Layer {
                value: toml::from_str(toml).unwrap(),
                root: PathBuf::new(),
            }],
            ..Self::default()
        }
    }

    pub fn current() -> Result<Self> {
        Self::load("", &[])
    }

    /// Share one configuration across Rust probes and download checks.
    pub fn driver() -> Result<&'static Self> {
        static CONFIG: std::sync::OnceLock<CargoConfig> = std::sync::OnceLock::new();
        if let Some(config) = CONFIG.get() {
            return Ok(config);
        }
        let config = Self::current()?;
        Ok(CONFIG.get_or_init(|| config))
    }

    pub fn load(cmd: &str, args: &[OsString]) -> Result<Self> {
        Self::load_with_overrides(
            if cmd == "install" {
                crate::cli::cargo_flag_value(args, "--path").map(Path::new)
            } else {
                Some(Path::new("."))
            },
            crate::cli::cargo_configs(args),
        )
    }

    pub fn load_with_overrides<'a>(
        project: Option<&Path>,
        overrides: impl IntoIterator<Item = &'a OsStr>,
    ) -> Result<Self> {
        let cwd = std::env::current_dir()?;
        let dir = project.map(|p| cwd.join(p));
        #[allow(deprecated)]
        let home = cargo_config2::cargo_home_with_cwd(&cwd);
        let paths = match dir.as_deref() {
            Some(dir) => cargo_config2::Walk::with_cargo_home(&dir.canonicalize()?, home).collect(),
            None => home
                .and_then(|dir| {
                    [dir.join("config"), dir.join("config.toml")]
                        .into_iter()
                        .find(|p| p.is_file())
                })
                .into_iter()
                .collect::<Vec<_>>(),
        };
        let mut config = Self {
            cwd: cwd.clone(),
            files: Vec::new(),
            cli: Vec::new(),
        };
        for path in paths.into_iter().rev() {
            load_file(&path, &mut Vec::new(), &mut config.files)?;
        }
        for value in overrides {
            let path = cwd.join(value);
            if path.is_file() {
                load_file(&path, &mut Vec::new(), &mut config.cli)?;
            } else {
                let value = toml::from_str(value.to_str().context("non-UTF-8 --config")?)?;
                load_includes(&value, &cwd, &mut Vec::new(), &mut config.cli)?;
                config.cli.push(Layer {
                    value,
                    root: cwd.clone(),
                });
            }
        }
        Ok(config)
    }

    /// Resolve the `rustc` compiler path according to Cargo's precedence:
    /// config files, `CARGO_BUILD_RUSTC`, `--config` CLI overrides, `RUSTC`,
    /// then any relative lookup against Cargo's configured `[env].PATH`.
    pub fn rustc(&self) -> Result<PathBuf> {
        let mut rustc = PathBuf::from("rustc");
        let mut search_path: Option<PathBuf> = None;

        for layer in &self.files {
            apply_compiler_layer(layer, &mut rustc, &mut search_path)?;
        }
        if let Some(path) = std::env::var_os(env_vars::CARGO_BUILD_RUSTC) {
            set_compiler(&mut rustc, &self.cwd, Path::new(&path));
        }
        for layer in &self.cli {
            apply_compiler_layer(layer, &mut rustc, &mut search_path)?;
        }
        if let Some(path) = std::env::var_os(env_vars::RUSTC) {
            set_compiler(&mut rustc, &self.cwd, Path::new(&path));
        }

        // Cargo applies [env] to rustc, not to the rustup command we run.
        // Resolve the compiler only; changing our PATH would also redirect rustup.
        if let Some(path) = &search_path
            && rustc.is_relative()
        {
            let mut exe = rustc.clone();
            if cfg!(windows) && exe.extension().is_none() {
                exe.set_extension("exe");
            }
            rustc = std::env::split_paths(path)
                .map(|dir| self.cwd.join(dir).join(&exe))
                .find(|candidate| candidate.is_file())
                .with_context(|| {
                    format!(
                        "cannot find {} in Cargo's configured PATH; set RUSTC to an absolute path",
                        exe.display()
                    )
                })?;
        }
        Ok(rustc)
    }

    pub fn probe_toolchain(
        &self,
    ) -> Result<cargo_portable::cross_sysroot::toolchain::Probe<'static>> {
        cargo_portable::Toolchain::probe_compiler(self.rustc()?)
    }

    pub fn toolchain(&self) -> Result<cargo_portable::Toolchain> {
        Ok(self.probe_toolchain()?.into_toolchain())
    }

    pub fn offline(&self) -> Option<bool> {
        let setting = |layer: &Layer| layer.value.get("net")?.get("offline")?.as_bool();
        self.cli.iter().rev().find_map(setting).or_else(|| {
            if std::env::var_os(env_vars::CARGO_NET_OFFLINE).is_some() {
                return None;
            }
            self.files.iter().rev().find_map(setting)
        })
    }

    // Cargo concatenates arrays in discovery order; a string replaces the
    // lower-priority value. The environment sits below CLI overrides.
    fn flags(&self, target: Option<&str>, key: &str, env: Option<&str>) -> Flags {
        let mut flags = Flags::default();
        for (layers, after) in [(&self.files, env), (&self.cli, None)] {
            for layer in layers {
                let table = match target {
                    Some(t) => layer.value.get("target").and_then(|targets| targets.get(t)),
                    None => layer.value.get("build"),
                };
                match table.and_then(|t| t.get(key)) {
                    Some(Value::String(s)) => flags = Flags::from_space_separated(s),
                    Some(Value::Array(a)) => flags
                        .flags
                        .extend(a.iter().filter_map(Value::as_str).map(str::to_owned)),
                    _ => (),
                }
            }
            if let Some(s) = after {
                flags.flags.extend(Flags::from_space_separated(s).flags);
            }
        }
        flags
    }

    /// Leave Cargo to apply [env] values, including `relative` and `force`.
    pub fn has_env(&self, key: &str) -> bool {
        self.files.iter().chain(&self.cli).any(|layer| {
            layer
                .value
                .get("env")
                .and_then(|env| env.get(key))
                .is_some()
        })
    }

    pub fn has_target_setting(&self, rustc: &Path, triple: &str, field: &str) -> Result<bool> {
        let prefix = env_vars::cargo_target_prefix(triple);
        if std::env::var_os(format!("{prefix}_{}", field.to_ascii_uppercase())).is_some()
            || self.files.iter().chain(&self.cli).any(|layer| {
                layer
                    .value
                    .get("target")
                    .and_then(|t| t.get(triple))
                    .and_then(|t| t.get(field))
                    .is_some()
            })
        {
            return Ok(true);
        }
        Ok(!self.matching_cfgs(rustc, triple, &[field])?.is_empty())
    }

    pub fn matching_cfgs(&self, rustc: &Path, triple: &str, fields: &[&str]) -> Result<Vec<&str>> {
        let mut keys = self
            .files
            .iter()
            .chain(&self.cli)
            .filter_map(|layer| layer.value.get("target")?.as_table())
            .flat_map(|t| t.iter())
            .filter(|(k, v)| {
                k.starts_with("cfg(") && fields.iter().any(|&field| v.get(field).is_some())
            })
            .map(|(k, _)| k.as_str())
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return Ok(keys);
        }
        keys.sort_unstable();
        keys.dedup();
        let out = Command::new(rustc)
            .args(["--print=cfg", "--target", triple])
            .output()?;
        if !out.status.success() {
            bail!(
                "rustc --print=cfg failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let cfg = String::from_utf8(out.stdout)?
            .lines()
            .map(str::parse)
            .collect::<Result<Vec<_>, _>>()?;
        let mut matched = Vec::new();
        for key in keys {
            if key
                .parse::<cargo_platform::Platform>()?
                .matches(triple, &cfg)
            {
                matched.push(key);
            }
        }
        Ok(matched)
    }

    pub fn user_flags(&self, triple: &str, cfgs: &[&str], prefix: &str, key: &str) -> UserFlags {
        let upper = key.to_ascii_uppercase();
        if let Some(flags) = global_flags(&upper) {
            return UserFlags {
                effective: flags,
                target_env: None,
            };
        }
        let existing = std::env::var(format!("{prefix}_{upper}")).ok();
        let mut flags = self.flags(Some(triple), key, existing.as_deref());
        for cfg in cfgs {
            flags.flags.extend(self.flags(Some(cfg), key, None).flags);
        }
        if flags.flags.is_empty() {
            return UserFlags {
                effective: self.flags(
                    None,
                    key,
                    std::env::var(format!("CARGO_BUILD_{upper}"))
                        .ok()
                        .as_deref(),
                ),
                target_env: None,
            };
        }
        UserFlags {
            effective: flags,
            target_env: Some(Flags::from_space_separated(
                existing.as_deref().unwrap_or_default(),
            )),
        }
    }
}

fn set_compiler(target: &mut PathBuf, root: &Path, path: &Path) {
    *target = if path.to_string_lossy().contains(std::path::is_separator) {
        root.join(path)
    } else {
        path.to_owned()
    };
}

fn apply_compiler_layer(
    layer: &Layer,
    rustc: &mut PathBuf,
    search_path: &mut Option<PathBuf>,
) -> Result<()> {
    if let Some(value) = layer
        .value
        .get("build")
        .and_then(|v| v.get("rustc"))
        .and_then(Value::as_str)
    {
        set_compiler(rustc, &layer.root, Path::new(value));
    }
    if let Some(path) = layer
        .value
        .get("env")
        .and_then(|v| v.get(cargo_portable::env_vars::PATH))
    {
        let force = path.get("force").and_then(Value::as_bool) == Some(true);
        *search_path = if force || std::env::var_os(cargo_portable::env_vars::PATH).is_none() {
            let value = path
                .as_str()
                .or_else(|| path.get("value")?.as_str())
                .context("invalid Cargo env.PATH")?;
            Some(
                if path.get("relative").and_then(Value::as_bool) == Some(true) {
                    layer.root.join(value)
                } else {
                    value.into()
                },
            )
        } else {
            None
        };
    }
    Ok(())
}

fn load_file(path: &Path, stack: &mut Vec<PathBuf>, layers: &mut Vec<Layer>) -> Result<()> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", path.display()))?;
    ensure!(
        !stack.contains(&canonical),
        "cyclic config inclusion at {}",
        path.display()
    );
    stack.push(canonical);
    let file: Value = toml::from_str(&std::fs::read_to_string(path)?)
        .with_context(|| format!("invalid config {}", path.display()))?;
    // Includes are relative to the file, programs to the parent of its directory.
    let dir = path.parent().context("missing config directory")?;
    load_includes(&file, dir, stack, layers)?;
    stack.pop();
    layers.push(Layer {
        value: file,
        root: dir.parent().unwrap_or(dir).to_owned(),
    });
    Ok(())
}

fn load_includes(
    value: &Value,
    dir: &Path,
    stack: &mut Vec<PathBuf>,
    layers: &mut Vec<Layer>,
) -> Result<()> {
    if let Some(includes) = value.get("include").and_then(Value::as_array) {
        for item in includes {
            let name = item
                .as_str()
                .or_else(|| item.get("path")?.as_str())
                .context("expected a Cargo include path")?;
            ensure!(
                name.ends_with(".toml"),
                "expected .toml Cargo include: {name}"
            );
            let child = dir.join(name);
            if item.get("optional").and_then(Value::as_bool) == Some(true) && !child.try_exists()? {
                continue;
            }
            load_file(&child, stack, layers)?;
        }
    }
    Ok(())
}
