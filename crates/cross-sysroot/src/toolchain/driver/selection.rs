//! Remember only that rustup confirmed an exact installation, never a path
//! to execute or a mapping from shorthand channels to installed toolchains.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{cache, env_vars, output};

pub(super) fn resolve(rustup: &Path, home: &Path, toolchains: &Path) -> Option<PathBuf> {
    let candidate = candidate(rustup, home, toolchains);
    if let Some((exe, key)) = &candidate
        && cache::read_metadata::<bool>(key) == Some(true)
    {
        return Some(exe.clone());
    }
    let selected = output(
        Command::new(std::path::absolute(rustup).ok()?)
            .env(env_vars::RUSTUP_AUTO_INSTALL, "0")
            .args(["which", "rustc"]),
    )
    .ok()?;
    let exe = PathBuf::from(selected.trim());
    if let Some((expected, key)) = candidate
        && expected == exe
    {
        cache::store_metadata(&key, &true);
    }
    Some(exe)
}

fn candidate(rustup: &Path, home: &Path, toolchains: &Path) -> Option<(PathBuf, String)> {
    // Leave alternate host selection, fallback settings and unfamiliar rustup
    // modes to rustup. Never infer a toolchain from the installed set.
    if std::env::vars_os().any(|(k, _)| {
        k.as_encoded_bytes().starts_with(b"RUSTUP_")
            && k != env_vars::RUSTUP_HOME
            && k != env_vars::RUSTUP_TOOLCHAIN
            && k != "RUSTUP_AUTO_INSTALL"
    }) || Path::new("/etc/rustup/settings.toml").try_exists().ok()?
    {
        return None;
    }
    let explicit = std::env::var_os(env_vars::RUSTUP_TOOLCHAIN);
    let settings = fs::read_to_string(home.join("settings.toml")).ok()?;
    installation(
        rustup,
        toolchains,
        &settings,
        explicit.as_deref(),
        &std::env::current_dir().ok()?,
    )
}

fn installation(
    rustup: &Path,
    toolchains: &Path,
    settings: &str,
    explicit: Option<&std::ffi::OsStr>,
    cwd: &Path,
) -> Option<(PathBuf, String)> {
    let name = match explicit {
        Some(name) => name.to_str()?.to_owned(),
        None => unambiguous_default(settings, cwd)?,
    };
    if Path::new(&name).file_name()? != name.as_str() {
        return None;
    }
    let exe = toolchains.join(name).join("bin/rustc");
    if exe.canonicalize().ok()? != exe {
        return None;
    }
    let inputs = (
        std::env::consts::ARCH,
        cache::file_id(rustup)?,
        cache::hash(settings.as_bytes()),
        explicit.is_some(),
        cache::file_id(&exe)?,
    );
    let key = cache::hash(format!("{inputs:?}").as_bytes());
    Some((exe, format!("rustc/selection-v1-{key}")))
}

fn unambiguous_default(settings: &str, cwd: &Path) -> Option<String> {
    let settings: toml::Table = toml::from_str(settings).ok()?;
    if settings.get("version")?.as_str()? != "12"
        || !settings.get("overrides")?.as_table()?.is_empty()
    {
        return None;
    }
    for dir in cwd.ancestors() {
        for file in ["rust-toolchain", "rust-toolchain.toml"] {
            if dir.join(file).try_exists().ok()? {
                return None;
            }
        }
    }
    Some(settings.get("default_toolchain")?.as_str()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = "version='12'\ndefault_toolchain='stable-host'\n[overrides]\n";

    #[test]
    fn directory_and_file_overrides_always_defer_to_rustup() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("child");
        fs::create_dir(&cwd).unwrap();
        let overridden = format!("{SETTINGS}'/some/project'='nightly-host'");
        assert!(unambiguous_default(&overridden, &cwd).is_none());
        for name in ["rust-toolchain", "rust-toolchain.toml"] {
            let file = tmp.path().join(name);
            fs::write(&file, "invalid").unwrap();
            assert!(unambiguous_default(SETTINGS, &cwd).is_none());
            fs::remove_file(file).unwrap();
        }
    }

    #[test]
    fn explicit_installation_tracks_replacement_removal_and_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let proxy = root.join("rustup");
        let exe = root.join("stable-host/bin/rustc");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "rustc").unwrap();
        fs::write(&proxy, "rustup").unwrap();
        fs::write(root.join("rust-toolchain"), "nightly").unwrap();
        let select = |name: &str| installation(&proxy, &root, SETTINGS, Some(name.as_ref()), &root);
        let (path, first) = select("stable-host").unwrap();
        assert_eq!(path, exe);
        assert!(select("stable").is_none());
        assert!(select("./stable-host").is_none());
        fs::write(&proxy, "updated rustup").unwrap();
        let second = select("stable-host").unwrap().1;
        assert_ne!(first, second);
        fs::write(&exe, "updated rustc").unwrap();
        assert_ne!(second, select("stable-host").unwrap().1);
        fs::rename(root.join("stable-host"), root.join("other")).unwrap();
        assert!(select("stable-host").is_none());
        std::os::unix::fs::symlink("other", root.join("stable-host")).unwrap();
        assert!(select("stable-host").is_none());
    }
}
