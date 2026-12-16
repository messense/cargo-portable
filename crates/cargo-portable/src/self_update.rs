use std::env;

use anyhow::{Context, Result, ensure};
use axoupdater::{AxoUpdater, ReleaseSourceType, UpdateRequest, Version};

pub fn run(version: Option<String>, dry_run: bool) -> Result<()> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let mut updater = AxoUpdater::new_for("cargo-portable");
    if let Some(value) = version {
        let version = Version::parse(value.strip_prefix('v').unwrap_or(&value))
            .context("expected a release version such as 0.5.1")?;
        updater.configure_version_specifier(UpdateRequest::SpecificTag(format!("v{version}")));
    }
    ensure!(
        !env::var("CARGO_NET_OFFLINE").is_ok_and(|s| s == "true" || s == "1"),
        "cannot self-update in offline mode"
    );
    updater.load_receipt().context(
        "self-update requires the GitHub release shell or PowerShell installer; otherwise use your package manager",
    )?;
    ensure!(
        updater
            .source
            .as_ref()
            .is_some_and(|s| s.release_type == ReleaseSourceType::GitHub
                && s.owner == "messense"
                && s.name == "cargo-portable"
                && s.app_name == "cargo-portable"),
        "install receipt is not from messense/cargo-portable on GitHub"
    );
    let prefix = updater.install_prefix_root()?;
    let exe = env::current_exe()?.canonicalize()?;
    let expected = prefix
        .join("bin")
        .join(format!("cargo-portable{}", env::consts::EXE_SUFFIX));
    ensure!(
        prefix.is_absolute()
            && expected.canonicalize().is_ok_and(|p| p == exe)
            && updater.check_receipt_is_for_this_executable()?,
        "install receipt is for {expected}, not {}; use your package manager to update this copy",
        exe.display()
    );
    for key in [
        "CARGO_PORTABLE_INSTALLER_GITHUB_BASE_URL",
        "CARGO_PORTABLE_INSTALLER_GHE_BASE_URL",
        "CARGO_PORTABLE_DOWNLOAD_URL",
        "INSTALLER_DOWNLOAD_URL",
    ] {
        ensure!(
            env::var_os(key).is_none(),
            "unset {key} to update from GitHub"
        );
    }
    updater.set_current_version(current.clone())?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let target = updater
                .query_new_version()
                .await?
                .context("no release found")?
                .clone();
            if !updater.is_update_needed().await? {
                println!("cargo-portable {current} is already up to date");
            } else if dry_run {
                println!("Would update cargo-portable from {current} to {target}");
            } else {
                updater
                    .run()
                    .await?
                    .context("installation changed during update")?;
                println!("Updated cargo-portable from {current} to {target}");
            }
            Ok(())
        })
}
