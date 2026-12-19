//! Resolve the compiler before deciding which rustup toolchain to modify.
//! cargo-config2 walks Cargo's hierarchy but does not expand includes or CLI overrides.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub struct CargoConfig {
    pub rustc: PathBuf,
    pub has_includes: bool,
    offline: bool,
    search_path: Option<PathBuf>,
}

impl CargoConfig {
    pub fn current() -> Result<Self> {
        Self::load(Some(Path::new(".")), [])
    }

    pub fn load<'a>(
        project: Option<&Path>,
        overrides: impl IntoIterator<Item = &'a OsStr>,
    ) -> Result<Self> {
        let cwd = std::env::current_dir()?;
        let home = std::env::var_os("CARGO_HOME")
            .filter(|p| !p.is_empty())
            .map(|p| cwd.join(p))
            .or_else(|| std::env::home_dir().map(|p| p.join(".cargo")));
        // Registry and git installs ignore the caller's project config.
        let files: Vec<_> = match project {
            Some(dir) => cargo_config2::Walk::with_cargo_home(&dir.canonicalize()?, home).collect(),
            None => home
                .and_then(|dir| {
                    [dir.join("config"), dir.join("config.toml")]
                        .into_iter()
                        .find(|p| p.is_file())
                })
                .into_iter()
                .collect(),
        };
        let mut config = Self {
            rustc: "rustc".into(),
            has_includes: false,
            offline: false,
            search_path: None,
        };
        for path in files.into_iter().rev() {
            config.file(&path, &mut Vec::new())?;
        }
        if let Some(path) = std::env::var_os("CARGO_BUILD_RUSTC") {
            config.compiler(&cwd, Path::new(&path));
        }
        if let Ok(value) = std::env::var("CARGO_NET_OFFLINE") {
            config.offline = matches!(value.as_str(), "true" | "1");
        }
        for arg in overrides {
            let path = cwd.join(arg);
            if path.is_file() {
                config.file(&path, &mut Vec::new())?;
            } else {
                let table = toml::from_str(arg.to_str().context("non-UTF-8 --config")?)?;
                config.merge(&table, &cwd, &cwd, &mut Vec::new())?;
            }
        }
        if let Some(path) = std::env::var_os("RUSTC") {
            config.compiler(&cwd, Path::new(&path));
        }
        // Cargo applies [env] to rustc, not to the rustup command we run.
        // Resolve the compiler only; changing our PATH would also redirect rustup.
        if let Some(path) = &config.search_path
            && config.rustc.is_relative()
        {
            let mut exe = config.rustc.clone();
            if cfg!(windows) && exe.extension().is_none() {
                exe.set_extension("exe");
            }
            config.rustc = std::env::split_paths(path)
                .map(|dir| cwd.join(dir).join(&exe))
                .find(|candidate| candidate.is_file())
                .with_context(|| {
                    format!(
                        "cannot find {} in Cargo's configured PATH; set RUSTC to an absolute path",
                        exe.display()
                    )
                })?;
        }
        if config.offline {
            // SAFETY: CLI setup is single-threaded, before starting Cargo or workers.
            unsafe { std::env::set_var("CARGO_NET_OFFLINE", "true") };
        }
        Ok(config)
    }

    fn compiler(&mut self, root: &Path, path: &Path) {
        self.rustc = if path.to_string_lossy().contains(std::path::is_separator) {
            root.join(path)
        } else {
            path.to_owned()
        };
    }

    fn file(&mut self, path: &Path, stack: &mut Vec<PathBuf>) -> Result<()> {
        let id = path
            .canonicalize()
            .with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            !stack.contains(&id),
            "cyclic Cargo config include: {}",
            path.display()
        );
        stack.push(id);
        let table = toml::from_str(&std::fs::read_to_string(path)?)?;
        // Includes are relative to the file, programs to the parent of its directory.
        let dir = path.parent().context("missing config directory")?;
        self.merge(&table, dir, dir.parent().unwrap_or(dir), stack)?;
        stack.pop();
        Ok(())
    }

    fn merge(
        &mut self,
        table: &toml::Table,
        dir: &Path,
        root: &Path,
        stack: &mut Vec<PathBuf>,
    ) -> Result<()> {
        if let Some(includes) = table.get("include").and_then(|v| v.as_array()) {
            for entry in includes {
                let name = entry
                    .as_str()
                    .or_else(|| entry.get("path")?.as_str())
                    .context("missing Cargo include path")?;
                ensure!(
                    name.ends_with(".toml"),
                    "expected .toml Cargo include: {name}"
                );
                let path = dir.join(name);
                if entry.get("optional").and_then(|v| v.as_bool()) == Some(true)
                    && !path.try_exists()?
                {
                    continue;
                }
                self.has_includes = true;
                self.file(&path, stack)?;
            }
        }
        if let Some(value) = table
            .get("build")
            .and_then(|v| v.get("rustc"))
            .and_then(|v| v.as_str())
        {
            self.compiler(root, Path::new(value));
        }
        if let Some(value) = table
            .get("net")
            .and_then(|v| v.get("offline"))
            .and_then(|v| v.as_bool())
        {
            self.offline = value;
        }
        if let Some(path) = table.get("env").and_then(|v| v.get("PATH")) {
            let force = path.get("force").and_then(|v| v.as_bool()) == Some(true);
            self.search_path = if force || std::env::var_os("PATH").is_none() {
                let value = path
                    .as_str()
                    .or_else(|| path.get("value")?.as_str())
                    .context("invalid Cargo env.PATH")?;
                Some(
                    if path.get("relative").and_then(|v| v.as_bool()) == Some(true) {
                        root.join(value)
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
}
