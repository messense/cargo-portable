//! `cargo portable fetch-macos-sdk` and `fetch-msvc-sdk` subcommands.

use std::process::ExitCode;

use anyhow::{Result, bail};
use cargo_portable::cross_sysroot;

pub(crate) fn fetch_macos(
    version: Option<String>,
    catalog_url: Option<String>,
    list: bool,
) -> Result<ExitCode> {
    if list {
        let url = catalog_url
            .as_deref()
            .unwrap_or(cross_sysroot::macos_sdk::DEFAULT_CATALOG_URL);
        for pkg in cross_sysroot::macos_sdk::list_catalog(url)? {
            println!("{}\t{}\t{}", pkg.package_name, pkg.hash_id, pkg.url);
        }
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!(
        "cargo-portable: downloading Apple Command Line Tools macOS SDK from swcdn.apple.com \
         (subject to Apple's Xcode/SDK license terms)"
    );
    let sdk = cross_sysroot::macos_sdk::fetch(version.as_deref(), catalog_url.as_deref())?;
    println!("{}", sdk.display());
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn fetch_msvc(
    arches: Vec<String>,
    crt_version: Option<String>,
    sdk_version: Option<String>,
    accept_license: bool,
    list: bool,
) -> Result<ExitCode> {
    use cross_sysroot::msvc_sdk;
    use std::io::IsTerminal;
    if list {
        let packages = msvc_sdk::Packages::load()?;
        let default = packages.default_crt_version();
        println!("Visual C++ runtime versions:");
        for v in packages.crt_versions() {
            let mark = if Some(&v) == default.as_ref() {
                " (default)"
            } else {
                ""
            };
            println!("  {v}{mark}");
        }
        println!("Windows SDK versions:");
        for (i, v) in packages.sdk_versions().iter().enumerate() {
            println!("  {v}{}", if i == 0 { " (default)" } else { "" });
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !accept_license {
        let question = format!(
            "The Visual C++ runtime and Windows SDK come under Microsoft's license at\n  {}\n",
            msvc_sdk::LICENSE_URL
        );
        if !std::io::stdin().is_terminal() {
            bail!("{question}Pass --accept-license to accept it.");
        }
        eprint!("{question}Do you accept it (yes/no)? ");
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if answer.trim() != "yes" {
            bail!("the license was not accepted");
        }
    }
    let packages = msvc_sdk::Packages::load()?;
    for root in msvc_sdk::fetch(
        &packages,
        &arches,
        crt_version.as_deref(),
        sdk_version.as_deref(),
    )? {
        println!("{}", root.display());
    }
    Ok(ExitCode::SUCCESS)
}
