//! The Visual C++ runtime and Windows SDK that `*-pc-windows-msvc` targets
//! compile and link against. They are Microsoft's, so cargo-portable never
//! ships them: [`fetch`] downloads them from Microsoft's Visual Studio
//! package servers, as `xwin` does, after the user accepts Microsoft's
//! license, and `CARGO_PORTABLE_MSVC_SDK` names one the user already has.
//!
//! Both use `xwin splat`'s layout, so cargo-xwin's cache works too:
//!
//! ```text
//! crt/include                 Visual C++ runtime and STL headers
//! crt/lib/<arch>              msvcrt.lib, vcruntime.lib, oldnames.lib, ...
//! sdk/include/{ucrt,um,shared,winrt}
//! sdk/lib/{um,ucrt}/<arch>    kernel32.lib, ucrt.lib, ...
//! ```
//!
//! where `<arch>` is `x86_64`, `aarch64`, or `x86`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::{Target, cache};

mod cab;
mod catalog;
mod msi;
mod signature;
mod vsix;

pub use catalog::Packages;
use catalog::{ChannelItem, pick};

/// Visual Studio's release channel, which lists the package manifest.
pub const CHANNEL_URL: &str = "https://aka.ms/vs/18/stable/channel";
/// The Visual Studio Build Tools license the downloaded files come under.
pub const LICENSE_URL: &str = "https://go.microsoft.com/fwlink/?LinkId=2327714";
/// Names a directory with an SDK in `xwin splat`'s layout, used instead of
/// a fetched one.
pub const SDK_ENV: &str = crate::env_vars::CARGO_PORTABLE_MSVC_SDK;

/// The Visual C++ runtime fetched unless another is asked for: the newest
/// whose STL accepts clang 20 (14.52 and later require clang 22).
pub const DEFAULT_CRT_VERSION: &str = "14.51";

/// The include directories, in the order MSVC's `INCLUDE` lists them.
pub const INCLUDE_DIRS: [&str; 5] = [
    "crt/include",
    "sdk/include/ucrt",
    "sdk/include/um",
    "sdk/include/shared",
    "sdk/include/winrt",
];

/// The SDK's name for a target's architecture (`xwin splat`'s).
pub fn arch_dir(target: &Target) -> Result<&'static str> {
    Ok(match target.arch() {
        "x86_64" => "x86_64",
        // Microsoft's ARM64 archives contain both native and EC members.
        "aarch64" | "arm64ec" => "aarch64",
        "i686" | "i586" => "x86",
        a => bail!("the MSVC SDK has no libraries for {a}"),
    })
}

/// Microsoft's name for an architecture.
fn ms_arch(arch_dir: &str) -> &'static str {
    match arch_dir {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => "x86",
    }
}

/// The directories the linker searches for `target`'s libraries.
pub fn lib_dirs(root: &Path, target: &Target) -> Result<Vec<PathBuf>> {
    let a = arch_dir(target)?;
    Ok(vec![
        root.join("crt/lib").join(a),
        root.join("sdk/lib/um").join(a),
        root.join("sdk/lib/ucrt").join(a),
    ])
}

pub(crate) fn env_override(target: &Target) -> Result<Option<PathBuf>> {
    let arch = arch_dir(target)?;
    let Some(dir) = std::env::var_os(SDK_ENV).filter(|d| !d.is_empty()) else {
        return Ok(None);
    };
    let root = std::path::absolute(PathBuf::from(dir))?;
    for d in [&root.join("crt/include"), &root.join("crt/lib").join(arch)] {
        ensure!(
            d.is_dir(),
            "{SDK_ENV}={} is not an MSVC SDK for {target}: {} does not exist \
             (expected the layout of `xwin splat` or `cargo portable fetch-msvc-sdk`)",
            root.display(),
            d.display()
        );
    }
    Ok(Some(root))
}

/// The SDK root for `target`: `$CARGO_PORTABLE_MSVC_SDK`, or else the one
/// `cargo portable fetch-msvc-sdk` fetched last for the target's
/// architecture.
pub fn locate(target: &Target) -> Result<PathBuf> {
    if let Some(root) = env_override(target)? {
        return Ok(root);
    }
    let arch = arch_dir(target)?;
    let fetch_hint = || {
        format!(
            "{target} needs Microsoft's Visual C++ runtime and Windows SDK: run \
             `cargo portable fetch-msvc-sdk --arch {}` (which asks you to accept \
             Microsoft's license), or set {SDK_ENV} to an SDK from `xwin splat`",
            target.arch()
        )
    };
    let base = cache::root()?;
    let key = current_key(&base, arch)?.with_context(fetch_hint)?;
    let root = base.join(key);
    if !root.is_dir() {
        bail!("{}", fetch_hint());
    }
    Ok(root)
}

pub(crate) fn current_key(base: &Path, arch: &str) -> Result<Option<String>> {
    let Ok(id) = fs::read_to_string(base.join("msvc-sdk/current")) else {
        return Ok(None);
    };
    let id = id.trim();
    ensure!(
        !id.is_empty() && !id.contains(['/', '\\', ':']),
        "invalid MSVC SDK id"
    );
    Ok(Some(format!("msvc-sdk/{id}-{arch}")))
}

/// Download the Visual C++ runtime and Windows SDK for each of `arches`
/// (`x86_64`, `aarch64`, `arm64ec`, `i686`), unless already cached, make them the ones
/// builds use, and return their roots. The newest versions are used unless
/// `crt_version` or `sdk_version` pins one.
pub fn fetch(
    packages: &Packages,
    arches: &[String],
    crt_version: Option<&str>,
    sdk_version: Option<&str>,
) -> Result<Vec<PathBuf>> {
    let crts = packages.crt_versions();
    let crt = match crt_version {
        Some(v) => pick(&crts, v, "Visual C++ runtime")?,
        None => match packages.default_crt_version() {
            Some(v) => v,
            None => crts
                .first()
                .cloned()
                .context("no Visual C++ runtime found")?,
        },
    };
    let sdks = packages.sdk_versions();
    let sdk = match sdk_version {
        Some(v) => pick(&sdks, v, "Windows SDK")?,
        None => sdks.first().cloned().context("no Windows SDK found")?,
    };
    let id = format!("{crt}_{sdk}");
    let mut roots = Vec::new();
    for arch in arches {
        let target = Target::parse(&format!("{arch}-pc-windows-msvc"))?;
        let dir = arch_dir(&target)?;
        roots.push(cache::entry(&format!("msvc-sdk/{id}-{dir}"), |out| {
            crate::reporter::status(format_args!(
                "fetching Visual C++ {crt} and Windows SDK {sdk} for {dir}"
            ));
            build(packages, &crt, &sdk, dir, out)
        })?);
    }
    set_current(&cache::root()?.join("msvc-sdk"), &id)?;
    Ok(roots)
}

fn set_current(dir: &Path, id: &str) -> Result<()> {
    // Builds read the selection without taking the per-architecture cache locks.
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(id.as_bytes())?;
    let current = dir.join("current");
    // On Windows a reader can prevent replacement after another fetch won.
    if let Err(err) = tmp.persist(&current)
        && fs::read(&current).ok().as_deref() != Some(id.as_bytes())
    {
        return Err(err.into());
    }
    Ok(())
}

fn build(packages: &Packages, crt: &str, sdk: &str, arch: &str, out: &Path) -> Result<()> {
    let ms = ms_arch(arch);
    // The runtime's headers, then its libraries: the Desktop package has
    // the static runtime, the Store one msvcrt.lib, vcruntime.lib, and
    // oldnames.lib.
    let headers = packages.get(&format!("Microsoft.VC.{crt}.CRT.Headers.base"))?;
    vsix::extract_vsix(&headers.payloads[0].fetch()?, |path| {
        let (_, rest) = path.split_once("/include/")?;
        Some(out.join("crt/include").join(rest))
    })?;
    let lib = out.join("crt/lib").join(arch);
    for variant in ["Desktop", "Store"] {
        let pkg = packages.get(&format!("Microsoft.VC.{crt}.CRT.{ms}.{variant}.base"))?;
        let libs = vsix::extract_vsix(&pkg.payloads[0].fetch()?, |path| {
            let (_, rest) = path.split_once(&format!("/lib/{ms}/"))?;
            is_release_lib(rest).then(|| PathBuf::from(rest))
        })?;
        for (name, data) in libs {
            cab::write_lib(&lib, &name.to_string_lossy(), &data)?;
        }
    }

    // The Windows SDK and the Universal CRT come as MSI installers whose
    // files sit in separate cabinets.
    let sdk_pkg = packages.sdk(sdk)?;
    let msis = sdk_pkg.payloads.iter().filter(|p| {
        let n = p.base_name();
        n.ends_with(".msi")
            && ((n.starts_with("Windows SDK") && n.contains("Headers") && !n.contains("Managed"))
                || n == format!("Windows SDK Desktop Libs {ms}-x86_en-us.msi")
                || n == "Windows SDK for Windows Store Apps Libs-x86_en-us.msi"
                || n == "Universal CRT Headers Libraries and Sources-x86_en-us.msi")
    });
    for msi_payload in msis {
        msi::extract_msi(sdk_pkg, msi_payload, |path| sdk_dest(path, arch), out)
            .with_context(|| format!("failed to extract {}", msi_payload.base_name()))?;
    }
    let libs = ["crt/lib", "sdk/lib/um", "sdk/lib/ucrt"].map(|d| out.join(d).join(arch));
    for d in INCLUDE_DIRS.iter().map(|d| out.join(d)).chain(libs) {
        ensure!(d.is_dir(), "the downloaded SDK has no {}", d.display());
    }
    Ok(())
}

/// Release libraries and objects, without the debug runtime (`*d.lib`),
/// which Rust never links and Microsoft does not let anyone redistribute.
fn is_release_lib(name: &str) -> bool {
    if name.contains('/') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower
        .strip_suffix(".lib")
        .or_else(|| lower.strip_suffix(".obj"))
    else {
        return false;
    };
    !(stem.ends_with('d') || stem.ends_with("d0") || stem.ends_with("d1"))
}

/// Where a Windows SDK installer file goes, from its install path, such as
/// `Program Files/Windows Kits/10/Lib/10.0.26100.0/um/x64/kernel32.Lib`.
/// C++/WinRT's headers (`cppwinrt`) and other architectures' libraries
/// are skipped.
fn sdk_dest(path: &[String], arch: &str) -> Option<PathBuf> {
    let i = path
        .iter()
        .position(|c| c.eq_ignore_ascii_case("Include") || c.eq_ignore_ascii_case("Lib"))?;
    let mut rest = &path[i + 1..];
    if rest.first()?.starts_with(|c: char| c.is_ascii_digit()) {
        rest = &rest[1..];
    }
    let sub = rest.first()?.to_ascii_lowercase();
    if path[i].eq_ignore_ascii_case("Include") {
        if !matches!(sub.as_str(), "ucrt" | "um" | "shared" | "winrt") || rest.len() < 2 {
            return None;
        }
        let mut p = PathBuf::from("sdk/include").join(&sub);
        p.extend(&rest[1..]);
        return Some(p);
    }
    match rest {
        [_, a, file]
            if matches!(sub.as_str(), "um" | "ucrt")
                && a.eq_ignore_ascii_case(ms_arch(arch))
                && file.to_ascii_lowercase().ends_with(".lib")
                // The debug UCRT (ucrtd.lib, libucrtd.lib); Windows SDK
                // names such as uuid.lib end in `d` too.
                && !file.to_ascii_lowercase().contains("ucrtd") =>
        {
            Some(PathBuf::from("sdk/lib").join(sub).join(arch).join(file))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
