//! macOS `.tbd` SDK assembly and version inspection.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result};

use crate::target::MacosVersion;
use crate::{Target, VERSION, cache, env_vars};

static LIBSYSTEM_TBD: &[u8] = include_bytes!("../data/libSystem.tbd");
static DARWIN_ADDITIONS: &[u8] = include_bytes!("../data/macos-additions.json");
/// Reviewed deployment floors by Mach-O install name and linker symbol.
pub static MACOS_ADDITIONS: LazyLock<BTreeMap<&str, BTreeMap<&str, &str>>> =
    LazyLock::new(|| serde_json::from_slice(DARWIN_ADDITIONS).expect("generated macOS additions"));
macro_rules! darwin_stubs {
    ($($name:literal)*) => {
        &[$(($name, include_bytes!(concat!("../data/", $name, ".tbd")))),*]
    };
}
// scripts/update-macos-stubs.py writes these and checks this list.
static DARWIN_STUBS: &[(&str, &[u8])] = darwin_stubs![
    "AVFoundation" "AppKit" "ApplicationServices" "AudioToolbox" "Carbon" "Cocoa"
    "CoreAudio" "CoreBluetooth" "CoreFoundation" "CoreGraphics" "CoreLocation" "CoreMIDI"
    "CoreMedia" "CoreServices" "CoreText" "CoreVideo" "DiskArbitration" "Foundation"
    "IOKit" "ImageIO" "LocalAuthentication" "Metal" "MetalKit" "OpenDirectory" "OpenGL"
    "QuartzCore" "ScreenCaptureKit" "Security" "ServiceManagement" "SystemConfiguration"
    "UniformTypeIdentifiers" "UserNotifications" "Vision" "WebKit"
    "libarchive" "libbz2" "libcurl" "libedit" "libexpat" "libexslt" "libffi" "libform"
    "libiconv" "liblzma" "libmenu" "libncurses" "libobjc" "libpam" "libpanel" "libpcap"
    "libresolv" "libsqlite3" "libutil" "libxml2" "libxslt" "libz"
];
/// More `usr/lib` names for the stubs above, as in the Open SDK.
static DARWIN_LIB_ALIASES: &[(&str, &str)] = &[
    ("libcurses", "libncurses"),
    ("libedit.2", "libedit"),
    ("libedit.3.0", "libedit"),
    ("libreadline", "libedit"),
    ("libtermcap", "libncurses"),
];
static SDK_SETTINGS: &[u8] = include_bytes!("../data/SDKSettings.json");

/// Install name only, outside framework search paths so it can only be
/// selected explicitly by the driver's weak-load fallback.
pub const DARWIN_WEAK_UTI: &str = "usr/lib/UniformTypeIdentifiers.tbd";

/// Frameworks introduced after the oldest supported Intel deployment target.
pub fn framework_floor(install: &str) -> Option<MacosVersion> {
    match install.strip_prefix("/System/Library/Frameworks/")? {
        "UserNotifications.framework/Versions/A/UserNotifications" => Some(MacosVersion(10, 14, 0)),
        "UniformTypeIdentifiers.framework/Versions/A/UniformTypeIdentifiers" => {
            Some(MacosVersion(11, 0, 0))
        }
        "ScreenCaptureKit.framework/Versions/A/ScreenCaptureKit" => Some(MacosVersion(12, 3, 0)),
        _ => None,
    }
}

/// Zig only ships Version. Clang 20 requires MaximumDeploymentTarget, and
/// Clang 22 also needs a recognized SDK name to infer the supported targets.
fn darwin_sdk_settings(data: &[u8]) -> Result<Vec<u8>> {
    let mut settings: serde_json::Value = serde_json::from_slice(data)?;
    if settings.get("CanonicalName").is_none() {
        settings["CanonicalName"] = "macosx".into();
    }
    if settings.get("MaximumDeploymentTarget").is_none() {
        let version = settings["Version"]
            .as_str()
            .context("missing SDK version")?;
        let mut parts = version.split('.');
        let major = parts.next().unwrap();
        let minor = parts.next().unwrap_or("0");
        settings["MaximumDeploymentTarget"] = format!("{major}.{minor}.99").into();
    }
    Ok(serde_json::to_vec(&settings)?)
}

pub(crate) fn sdk_override() -> Option<PathBuf> {
    std::env::var_os(env_vars::SDKROOT).map(PathBuf::from)
}

pub(crate) fn sdk_key(target: &Target, targets: &[Target]) -> Result<String> {
    Ok(sdk_inputs(target, targets)?.0)
}

pub(crate) fn darwin_sdk(target: &Target, targets: &[Target]) -> Result<PathBuf> {
    if let Some(root) = sdk_override() {
        return Ok(root);
    }
    let (key, tbd, settings, minimum) = sdk_inputs(target, targets)?;
    cache::entry(&key, |out| build_darwin_sdk(&tbd, &settings, out, minimum))
}

pub(crate) fn sdk_inputs(
    target: &Target,
    targets: &[Target],
) -> Result<(String, String, Vec<u8>, MacosVersion)> {
    let tbd = drop_tbd_targets(std::str::from_utf8(LIBSYSTEM_TBD)?, "arm64e.x1-");
    let settings = darwin_sdk_settings(SDK_SETTINGS)?;
    let mut key = format!(
        "darwin/sdk-{VERSION}-{}-{}-{}",
        cache::hash(&settings),
        cache::hash(tbd.as_bytes()),
        cache::hash_parts(DARWIN_STUBS.iter().map(|&(_, data)| data))
    );
    // Universal2 uses ARM's default for both slices. Keep the original target
    // unpinned so wrappers still distinguish defaults from explicit overrides.
    let minimum = targets
        .iter()
        .find(|t| t.triple == "aarch64-apple-darwin" && t.macos_version == target.macos_version)
        .unwrap_or(target)
        .macos_deployment_version()?;
    key.push_str(&format!("-{minimum}-{}", cache::hash(DARWIN_ADDITIONS)));
    Ok((key, tbd, settings, minimum))
}

/// A minimal macOS SDK with libSystem, its aliases and link-only stubs.
fn build_darwin_sdk(tbd: &str, settings: &[u8], out: &Path, minimum: MacosVersion) -> Result<()> {
    let lib = out.join("usr/lib");
    fs::create_dir_all(&lib)?;
    fs::write(lib.join("libSystem.tbd"), tbd)?;
    for alias in [
        "libc",
        "libm",
        "libpthread",
        "libdl",
        "libinfo",
        "librpcsvc",
    ] {
        fs::write(lib.join(format!("{alias}.tbd")), tbd)?;
    }
    for &(name, data) in DARWIN_STUBS {
        let text = std::str::from_utf8(data)?;
        let install = text
            .lines()
            .find_map(|line| line.strip_prefix("install-name:"))
            .with_context(|| format!("{name}.tbd has no install-name"))?
            .trim()
            .trim_matches('\'');
        if framework_floor(install).is_some_and(|floor| minimum < floor) {
            if name == "UniformTypeIdentifiers" {
                let (header, _) = text
                    .split_once("exports:")
                    .context("missing UniformTypeIdentifiers exports")?;
                fs::write(out.join(DARWIN_WEAK_UTI), format!("{header}...\n"))?;
            }
            continue;
        }
        let dir = if name.starts_with("lib") {
            lib.clone()
        } else {
            out.join(format!("System/Library/Frameworks/{name}.framework"))
        };
        fs::create_dir_all(&dir)?;
        let mut stub = text.to_owned();
        if !name.starts_with("lib")
            && let Some(symbols) = MACOS_ADDITIONS.get(install)
        {
            let mut since = Vec::new();
            for (&symbol, version) in symbols {
                if minimum >= version.parse::<MacosVersion>()? {
                    since.push(symbol);
                }
            }
            if !since.is_empty() {
                let targets = stub
                    .lines()
                    .find_map(|line| line.strip_prefix("targets:"))
                    .context("missing targets")?
                    .trim()
                    .to_owned();
                let block = format!(
                    "\nexports:\n  - targets: {targets}\n    symbols: [ {} ]\n",
                    since.join(", ")
                );
                anyhow::ensure!(stub.contains("\nexports:\n"), "{name}.tbd has no exports");
                stub = stub.replacen("\nexports:\n", &block, 1);
            }
        }
        fs::write(dir.join(format!("{name}.tbd")), &stub)?;
        // rust-lld finds a re-exported library, such as Cocoa's AppKit, at its
        // install name with a .tbd extension under the SDK.
        let mut path = out.join(install.trim_start_matches('/'));
        path.set_extension("tbd");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, &stub)?;
    }
    for &(alias, name) in DARWIN_LIB_ALIASES {
        let &(_, data) = DARWIN_STUBS.iter().find(|&&(n, _)| n == name).unwrap();
        fs::write(lib.join(format!("{alias}.tbd")), data)?;
    }
    fs::write(out.join("SDKSettings.json"), settings)?;
    Ok(())
}

/// Remove targets starting with `prefix` from every `targets: [ ... ]` list.
/// The `rust-lld` in rustc 1.99 and older rejects the whole file when it
/// meets a target it does not know, such as zig 0.17.1's `arm64e.x1-macos`.
fn drop_tbd_targets(tbd: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(tbd.len());
    let mut rest = tbd;
    while let Some(i) = rest.find("targets:") {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let (Some(open), Some(close)) = (tail.find('['), tail.find(']')) else {
            break;
        };
        let kept: Vec<&str> = tail[open + 1..close]
            .split(',')
            .map(str::trim)
            .filter(|t| !t.starts_with(prefix))
            .collect();
        out.push_str(&tail[..open]);
        out.push_str(&format!("[ {} ]", kept.join(", ")));
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The `SDKSettings.json` version, used as the SDK version for ld64.
pub fn darwin_sdk_version(sdk: &Path) -> Result<String> {
    let data = fs::read(sdk.join("SDKSettings.json"))?;
    let settings: serde_json::Value = serde_json::from_slice(&data)?;
    settings["Version"]
        .as_str()
        .map(str::to_owned)
        .context("no Version in SDKSettings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darwin_settings_fill_only_missing_fields() {
        let settings = darwin_sdk_settings(br#"{"Version":"27.1.2"}"#).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&settings).unwrap(),
            serde_json::json!({"Version":"27.1.2", "MaximumDeploymentTarget":"27.1.99", "CanonicalName":"macosx"})
        );
        let upstream = br#"{"Version":"27.1","MaximumDeploymentTarget":"27.9","CanonicalName":"macosx27.1","Other":true}"#;
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&darwin_sdk_settings(upstream).unwrap())
                .unwrap(),
            serde_json::from_slice::<serde_json::Value>(upstream).unwrap()
        );
    }

    #[test]
    fn drops_unknown_tbd_targets_only_from_target_lists() {
        let tbd = "targets:         [ x86_64-macos, arm64e-macos,\n    arm64e.x1-macos, arm64e.x1-maccatalyst ]\nsymbols: [ _a, _b ]\n  - targets: [ arm64e.x1-macos, arm64-macos ]\n";
        assert_eq!(
            drop_tbd_targets(tbd, "arm64e.x1-"),
            "targets:         [ x86_64-macos, arm64e-macos ]\nsymbols: [ _a, _b ]\n  - targets: [ arm64-macos ]\n"
        );
        let full = drop_tbd_targets(std::str::from_utf8(LIBSYSTEM_TBD).unwrap(), "arm64e.x1-");
        assert!(!full.contains("arm64e.x1"));
        assert!(full.contains("_pthread_mutex_trylock"));
    }
}
