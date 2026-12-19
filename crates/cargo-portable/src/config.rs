//! Cargo settings needed before starting Cargo. cargo-config2 discovers the
//! files, but doesn't follow `include` or load command-line overrides.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use cargo_config2::Flags;
use toml::Value;

pub fn global_flags(upper: &str) -> Option<Flags> {
    if let Ok(s) = std::env::var(format!("CARGO_ENCODED_{upper}")) {
        return Some(Flags::from_encoded(&s));
    }
    std::env::var(upper)
        .ok()
        .map(|s| Flags::from_space_separated(&s))
}

#[derive(Default)]
pub struct Config {
    files: Vec<Value>,
    cli: Vec<Value>,
}

pub struct UserFlags {
    pub effective: Flags,
    // Cargo merges target variables with target config, but setting one
    // masks build.rustflags entirely. Only the latter needs copying in full.
    target_env: Option<Flags>,
}

impl UserFlags {
    pub fn into_target_env(self) -> Flags {
        self.target_env.unwrap_or(self.effective)
    }

    pub fn for_linker(self, multi: bool) -> Option<Flags> {
        if !multi || self.target_env.is_none() {
            return Some(self.effective);
        }
        // Appending another linker would override the user's choice.
        if self
            .effective
            .flags
            .iter()
            .any(|f| f.starts_with("-Clinker=") || f.starts_with("linker="))
        {
            return None;
        }
        self.target_env
    }
}

impl Config {
    pub fn load(cmd: &str, args: &[OsString]) -> Result<Self> {
        let cwd = std::env::current_dir()?;
        // --manifest-path doesn't change discovery. Install starts in the
        // source directory for --path, and reads only Cargo home otherwise.
        let dir = if cmd == "install" {
            super::cargo_flag_value(args, "--path").map(|p| cwd.join(p))
        } else {
            Some(cwd.clone())
        };
        #[allow(deprecated)]
        let home = cargo_config2::cargo_home_with_cwd(&cwd);
        let paths =
            cargo_config2::Walk::with_cargo_home(dir.as_deref().unwrap_or(&cwd), home.clone())
                .filter(|p| dir.is_some() || p.parent() == home.as_deref())
                .collect::<Vec<_>>();
        let mut config = Self::default();
        for path in paths.into_iter().rev() {
            load_file(&path, &mut Vec::new(), &mut config.files)?;
        }
        for value in super::cargo_configs(args) {
            if Path::new(value).is_file() {
                load_file(Path::new(value), &mut Vec::new(), &mut config.cli)?;
            } else {
                config.cli.push(toml::from_str(
                    value.to_str().context("non-UTF-8 --config")?,
                )?);
            }
        }
        Ok(config)
    }

    pub fn offline(&self) -> Option<bool> {
        let setting = |v: &Value| v.get("net")?.get("offline")?.as_bool();
        self.cli.iter().rev().find_map(setting).or_else(|| {
            if std::env::var_os("CARGO_NET_OFFLINE").is_some() {
                return None;
            }
            self.files.iter().rev().find_map(setting)
        })
    }

    // Cargo concatenates arrays in discovery order; a string replaces the
    // lower-priority value. The environment sits below CLI overrides.
    fn flags(&self, target: Option<&str>, key: &str, env: Option<&str>) -> Flags {
        let mut flags = Flags::default();
        for (layer, after) in [(&self.files, env), (&self.cli, None)] {
            for v in layer {
                let table = match target {
                    Some(t) => v.get("target").and_then(|targets| targets.get(t)),
                    None => v.get("build"),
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

    pub fn has_target_setting(&self, rustc: &Path, triple: &str, field: &str) -> Result<bool> {
        let key = triple.to_ascii_uppercase().replace(['-', '.'], "_");
        if std::env::var_os(format!("CARGO_TARGET_{key}_{}", field.to_ascii_uppercase())).is_some()
            || self.files.iter().chain(&self.cli).any(|v| {
                v.get("target")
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
            .filter_map(|v| v.get("target")?.as_table())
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

fn load_file(path: &Path, stack: &mut Vec<PathBuf>, layers: &mut Vec<Value>) -> Result<()> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", path.display()))?;
    if stack.contains(&canonical) {
        bail!("cyclic config inclusion at {}", path.display());
    }
    stack.push(canonical);
    let file: Value = toml::from_str(&std::fs::read_to_string(path)?)
        .with_context(|| format!("invalid config {}", path.display()))?;
    if let Some(includes) = file.get("include").and_then(Value::as_array) {
        for item in includes {
            let name = item
                .as_str()
                .or_else(|| item.get("path")?.as_str())
                .context("expected a Cargo include path")?;
            let child = path.parent().unwrap().join(name);
            if item.get("optional").and_then(Value::as_bool) == Some(true) && !child.try_exists()? {
                continue;
            }
            load_file(&child, stack, layers)?;
        }
    }
    stack.pop();
    layers.push(file);
    Ok(())
}
