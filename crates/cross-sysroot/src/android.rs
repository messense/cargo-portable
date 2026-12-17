//! Use a local NDK in place. Its Clang driver selects the API-specific
//! libraries, startup objects, compiler runtime and static unwinder together.
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};

pub const TRIPLES: [&str; 4] = [
    "aarch64-linux-android",
    "armv7-linux-androideabi",
    "x86_64-linux-android",
    "i686-linux-android",
];

/// Locate the host toolchain and check the requested API before Clang can
/// silently select a different platform for an out-of-range request.
pub fn locate(api: u32) -> Result<PathBuf> {
    let root = env::var_os("ANDROID_NDK_HOME")
        .filter(|p| !p.is_empty())
        .context("set ANDROID_NDK_HOME to an installed Android NDK r28 or newer")?;
    let root = std::path::absolute(root)?;
    validate(&root, api).with_context(|| format!("ANDROID_NDK_HOME={}", root.display()))
}

fn validate(root: &Path, api: u32) -> Result<PathBuf> {
    let properties = fs::read_to_string(root.join("source.properties"))
        .context("cannot read NDK source.properties")?;
    let major: u32 = properties
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == "Pkg.Revision").then_some(value.trim())
        })
        .and_then(|v| v.split('.').next()?.parse().ok())
        .context("missing or invalid NDK Pkg.Revision")?;
    ensure!(
        major >= 28,
        "Android requires NDK r28 or newer, found r{major}"
    );

    #[derive(serde::Deserialize)]
    struct Platforms {
        min: u32,
        max: u32,
    }
    let Platforms { min, max } = serde_json::from_slice(
        &fs::read(root.join("meta/platforms.json"))
            .context("cannot read NDK meta/platforms.json")?,
    )
    .context("invalid NDK meta/platforms.json")?;
    ensure!(
        (min..=max).contains(&api),
        "Android minSdk {api} outside NDK r{major} range {min}..={max}"
    );

    let host = match env::consts::OS {
        "linux" => "linux-x86_64",
        "macos" => "darwin-x86_64",
        "windows" => "windows-x86_64",
        os => bail!("no Android NDK toolchain for {os}"),
    };
    let prebuilt = root.join("toolchains/llvm/prebuilt").join(host);
    let sysroot = prebuilt.join("sysroot");
    for file in [
        sysroot.join("usr/include/jni.h"),
        tool(&sysroot, "clang"),
        tool(&sysroot, "llvm-ar"),
        tool(&sysroot, "llvm-ranlib"),
    ] {
        ensure!(
            file.is_file(),
            "incomplete Android NDK: missing {}",
            file.display()
        );
    }
    Ok(sysroot)
}

pub fn tool(sysroot: &Path, name: &str) -> PathBuf {
    sysroot
        .with_file_name("bin")
        .join(format!("{name}{}", env::consts::EXE_SUFFIX))
}
