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

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::{Target, cache, download};

mod signature;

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

#[derive(Deserialize)]
struct Channel {
    #[serde(rename = "channelItems")]
    items: Vec<ChannelItem>,
}

#[derive(Deserialize)]
struct ChannelItem {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    payloads: Vec<Payload>,
}

#[derive(Deserialize)]
struct Manifest {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    #[serde(default)]
    payloads: Vec<Payload>,
    #[serde(default)]
    dependencies: HashMap<String, serde::de::IgnoredAny>,
}

#[derive(Clone, Deserialize)]
struct Payload {
    #[serde(rename = "fileName")]
    file_name: String,
    sha256: String,
    url: String,
}

impl Payload {
    /// The file name without the `Installers\` directory SDK payloads have.
    fn base_name(&self) -> &str {
        self.file_name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
    }

    fn fetch(&self) -> Result<Vec<u8>> {
        let data = download::fetch(&self.url)?;
        self.verify(&data)?;
        Ok(data)
    }

    fn verify(&self, data: &[u8]) -> Result<()> {
        download::verify_asset(&self.url, data, &self.sha256)
    }
}

/// Microsoft's package manifest, indexed by lowercase package id.
pub struct Packages(HashMap<String, Package>);

impl Packages {
    /// Download the package manifest from Visual Studio's release channel.
    pub fn load() -> Result<Self> {
        Self::load_with(download::fetch).context(
            "cannot load a verified Visual Studio catalog; for builds with an existing SDK, set CARGO_PORTABLE_MSVC_SDK to its xwin splat directory",
        )
    }

    fn load_with(get: impl Fn(&str) -> Result<Vec<u8>>) -> Result<Self> {
        let channel_bytes = get(CHANNEL_URL)?;
        let channel: Channel = serde_json::from_slice(&channel_bytes)
            .context("failed to parse Visual Studio's channel manifest")?;
        let item = channel
            .items
            .iter()
            .find(|i| i.kind == "Manifest")
            .context("Visual Studio's channel lists no package manifest")?;
        let payload = item
            .payloads
            .first()
            .context("missing package manifest URL")?;
        let catalog = get(&payload.url)?;
        if let Err(mismatch) = payload.verify(&catalog) {
            signature::verify_catalog(&channel_bytes, &catalog, item).context(mismatch)?;
            crate::reporter::status(format_args!(
                "catalog SHA-256 differs from channel metadata; verified Microsoft's signatures for Visual Studio {}",
                item.version
            ));
        }
        let manifest: Manifest = serde_json::from_slice(&catalog)
            .context("failed to parse Visual Studio's package manifest")?;
        let mut map = HashMap::new();
        for p in manifest.packages {
            map.entry(p.id.to_ascii_lowercase()).or_insert(p);
        }
        Ok(Self(map))
    }

    fn get(&self, id: &str) -> Result<&Package> {
        self.0
            .get(&id.to_ascii_lowercase())
            .with_context(|| format!("Visual Studio's manifest has no package {id}"))
    }

    /// Every Visual C++ runtime version, newest first.
    pub fn crt_versions(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .0
            .values()
            .filter_map(|p| {
                p.id.strip_prefix("Microsoft.VC.")?
                    .strip_suffix(".CRT.Headers.base")
                    .map(String::from)
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
        v
    }

    /// The runtime version fetched by default: [`DEFAULT_CRT_VERSION`], or
    /// the one Build Tools installs once Microsoft no longer lists it.
    pub fn default_crt_version(&self) -> Option<String> {
        if let Ok(v) = pick(&self.crt_versions(), DEFAULT_CRT_VERSION, "") {
            return Some(v);
        }
        self.get("Microsoft.VisualCpp.CRT.Headers")
            .ok()?
            .dependencies
            .keys()
            .find_map(|k| {
                k.strip_prefix("Microsoft.VC.")?
                    .strip_suffix(".CRT.Headers.base")
                    .map(String::from)
            })
    }

    /// Every Windows SDK version, newest first.
    pub fn sdk_versions(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .0
            .values()
            .filter_map(|p| {
                let (_, ver) = p.id.split_once("SDK_")?;
                (p.id.starts_with("Win") && ver.starts_with(|c: char| c.is_ascii_digit()))
                    .then(|| ver.to_string())
            })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
        v.dedup();
        v
    }

    fn sdk(&self, version: &str) -> Result<&Package> {
        self.0
            .values()
            .find(|p| p.id.starts_with("Win") && p.id.ends_with(&format!("SDK_{version}")))
            .with_context(|| format!("Visual Studio's manifest has no Windows SDK {version}"))
    }
}

fn version_key(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The newest of `versions` that is `want` or starts with `want.`.
fn pick(versions: &[String], want: &str, what: &str) -> Result<String> {
    versions
        .iter()
        .find(|v| *v == want || v.starts_with(&format!("{want}.")))
        .cloned()
        .with_context(|| {
            format!(
                "no {what} {want} in Visual Studio's manifest (available: {})",
                versions.join(", ")
            )
        })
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
    extract_vsix(&headers.payloads[0].fetch()?, |path| {
        let (_, rest) = path.split_once("/include/")?;
        Some(out.join("crt/include").join(rest))
    })?;
    let lib = out.join("crt/lib").join(arch);
    for variant in ["Desktop", "Store"] {
        let pkg = packages.get(&format!("Microsoft.VC.{crt}.CRT.{ms}.{variant}.base"))?;
        let libs = extract_vsix(&pkg.payloads[0].fetch()?, |path| {
            let (_, rest) = path.split_once(&format!("/lib/{ms}/"))?;
            is_release_lib(rest).then(|| PathBuf::from(rest))
        })?;
        for (name, data) in libs {
            write_lib(&lib, &name.to_string_lossy(), &data)?;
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
    for msi in msis {
        extract_msi(sdk_pkg, msi, |path| sdk_dest(path, arch), out)
            .with_context(|| format!("failed to extract {}", msi.base_name()))?;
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

/// Write a library under its own name and the spellings `#pragma
/// comment(lib, ...)` and MSVC-built objects ask for (`kernel32.lib`,
/// `Kernel32.lib`, `KERNEL32.lib`), since lld-link looks them up as given
/// and other hosts' file systems tell case apart.
fn write_lib(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    fs::create_dir_all(dir)?;
    let lower = name.to_ascii_lowercase();
    let main = dir.join(&lower);
    fs::write(&main, data)?;
    let Some(stem) = lower.strip_suffix(".lib").filter(|_| !cfg!(windows)) else {
        return Ok(());
    };
    let main_meta = fs::metadata(&main)?;
    let capital = format!("{}{}", stem[..1].to_ascii_uppercase(), &lower[1..]);
    let names: BTreeSet<String> = [
        name.to_string(),
        capital,
        format!("{}.lib", stem.to_ascii_uppercase()),
    ]
    .into_iter()
    .filter(|n| *n != lower)
    .collect();
    for n in names {
        let link = dir.join(n);
        if same_file(&main_meta, &link) {
            continue;
        }
        let _ = fs::remove_file(&link);
        if fs::hard_link(&main, &link).is_err() {
            fs::write(&link, data)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(b).is_ok_and(|m| m.dev() == a.dev() && m.ino() == a.ino())
}

#[cfg(not(unix))]
fn same_file(_a: &fs::Metadata, _b: &Path) -> bool {
    false
}

/// Extract the entries of a VSIX (a zip archive) that `dest` maps to a
/// path; an absolute one is written there, and a relative one returned.
fn extract_vsix(
    data: &[u8],
    dest: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut kept = Vec::new();
    for (name, contents) in zip_entries(data, |name| dest(name).is_some())? {
        let path = dest(&name).unwrap();
        if path.is_absolute() {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(&path, contents)?;
        } else {
            kept.push((path, contents));
        }
    }
    Ok(kept)
}

/// The entries of a zip archive whose names pass `keep`, inflated.
fn zip_entries(data: &[u8], keep: impl Fn(&str) -> bool) -> Result<Vec<(String, Vec<u8>)>> {
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(data.get(o..o + 2).context("truncated zip")?.try_into()?) as usize)
    };
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(data.get(o..o + 4).context("truncated zip")?.try_into()?) as usize)
    };
    // The end of central directory record: the last PK\5\6, followed by a
    // comment of at most 64 KiB.
    let eocd = (0..data.len().saturating_sub(21))
        .rev()
        .take(65_557)
        .find(|&i| data[i..].starts_with(b"PK\x05\x06"))
        .context("not a zip archive")?;
    let count = u16_at(eocd + 10)?;
    let mut at = u32_at(eocd + 16)?;
    let mut out = Vec::new();
    for _ in 0..count {
        ensure!(
            data[at..].starts_with(b"PK\x01\x02"),
            "bad zip central directory"
        );
        let (method, csize, usize_) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (nlen, xlen, clen) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        // VSIX entry names are percent-encoded (`c%2B%2B` for `c++`).
        let name = percent_decode(data.get(at + 46..at + 46 + nlen).context("truncated zip")?);
        at += 46 + nlen + xlen + clen;
        if name.ends_with('/') || !keep(&name) {
            continue;
        }
        ensure!(
            data[local..].starts_with(b"PK\x03\x04"),
            "bad zip entry {name}"
        );
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let raw = data.get(start..start + csize).context("truncated zip")?;
        let contents = match method {
            0 => raw.to_vec(),
            8 => {
                let mut v = Vec::with_capacity(usize_);
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut v)?;
                v
            }
            m => bail!("zip entry {name} uses unsupported compression {m}"),
        };
        ensure!(
            contents.len() == usize_,
            "zip entry {name} has the wrong size"
        );
        out.push((name, contents));
    }
    Ok(out)
}

fn percent_decode(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = raw
            .get(i + 1..i + 3)
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (raw[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extract the files of an MSI installer that `dest` maps to a path under
/// `out`, downloading only the cabinets that hold them.
fn extract_msi(
    pkg: &Package,
    msi_payload: &Payload,
    dest: impl Fn(&[String]) -> Option<PathBuf>,
    out: &Path,
) -> Result<()> {
    let mut msi = msi::Package::open(Cursor::new(msi_payload.fetch()?))?;
    let str_at = |row: &msi::Row, col: &str| row[col].as_str().map(String::from);
    // "short|long" and "target:source" names: the long target one.
    let long = |s: &str| {
        s.split(':')
            .next()
            .unwrap_or(s)
            .rsplit('|')
            .next()
            .unwrap_or(s)
            .to_string()
    };
    let dirs: HashMap<String, (Option<String>, String)> = msi
        .select_rows(msi::Select::table("Directory"))?
        .filter_map(|r| {
            Some((
                str_at(&r, "Directory")?,
                (
                    str_at(&r, "Directory_Parent"),
                    long(&str_at(&r, "DefaultDir")?),
                ),
            ))
        })
        .collect();
    let dir_path = |id: &str| {
        let mut parts = Vec::new();
        let mut id = id.to_string();
        while let Some((parent, name)) = dirs.get(&id) {
            if name != "." {
                parts.push(name.clone());
            }
            match parent {
                Some(p) if *p != id => id = p.clone(),
                _ => break,
            }
        }
        parts.reverse();
        parts
    };
    let components: HashMap<String, Vec<String>> = msi
        .select_rows(msi::Select::table("Component"))?
        .filter_map(|r| {
            Some((
                str_at(&r, "Component")?,
                dir_path(&str_at(&r, "Directory_")?),
            ))
        })
        .collect();
    let mut media: Vec<(i32, String)> = msi
        .select_rows(msi::Select::table("Media"))?
        .filter_map(|r| Some((r["LastSequence"].as_int()?, str_at(&r, "Cabinet")?)))
        .collect();
    media.sort();
    // Cabinet name -> (file id in the cabinet, destination).
    let mut wanted: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
    for r in msi.select_rows(msi::Select::table("File"))? {
        let (Some(id), Some(comp), Some(name), Some(seq)) = (
            str_at(&r, "File"),
            str_at(&r, "Component_"),
            str_at(&r, "FileName"),
            r["Sequence"].as_int(),
        ) else {
            continue;
        };
        let mut path = components.get(&comp).cloned().unwrap_or_default();
        path.push(long(&name));
        let Some(to) = dest(&path) else { continue };
        let cab = media
            .iter()
            .find(|(last, _)| seq <= *last)
            .with_context(|| format!("no cabinet holds {}", path.join("/")))?;
        wanted
            .entry(cab.1.trim_matches('"').to_string())
            .or_default()
            .push((id, to));
    }
    for (cab_name, files) in wanted {
        let payload = pkg
            .payloads
            .iter()
            .find(|p| p.base_name().eq_ignore_ascii_case(&cab_name))
            .with_context(|| format!("the SDK package has no cabinet {cab_name}"))?;
        extract_cab(&payload.fetch()?, &files, out)?;
    }
    Ok(())
}

/// Extract `files` (cabinet file id, destination under `out`) from a
/// cabinet. The Windows SDK's are MSZIP: each data block is a deflate
/// stream that may refer back into the blocks before it, so each folder is
/// inflated once, front to back, into one buffer (the `cab` crate restarts
/// a folder for every file, which takes minutes for the SDK's headers).
fn extract_cab(data: &[u8], files: &[(String, PathBuf)], out: &Path) -> Result<()> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{
        DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    };
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(
            data.get(o..o + 2)
                .context("truncated cabinet")?
                .try_into()?,
        ) as usize)
    };
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(
            data.get(o..o + 4)
                .context("truncated cabinet")?
                .try_into()?,
        ) as usize)
    };
    ensure!(data.starts_with(b"MSCF"), "not a cabinet");
    let (files_at, n_folders, n_files, flags) =
        (u32_at(16)?, u16_at(26)?, u16_at(28)?, u16_at(30)?);
    ensure!(
        flags & 3 == 0,
        "cabinets that span several files are not supported"
    );
    let (mut at, mut folder_reserve, mut data_reserve) = (36, 0, 0);
    if flags & 4 != 0 {
        folder_reserve = data[38] as usize;
        data_reserve = data[39] as usize;
        at = 40 + u16_at(36)?;
    }
    // (first data block, block count, compression) per folder.
    let mut folders = Vec::new();
    for _ in 0..n_folders {
        folders.push((u32_at(at)?, u16_at(at + 4)?, u16_at(at + 6)? & 0xf));
        at += 8 + folder_reserve;
    }
    let dest: HashMap<&str, &Path> = files
        .iter()
        .map(|(id, p)| (id.as_str(), p.as_path()))
        .collect();
    // (offset in folder, size, destination) of the wanted files, per folder.
    let mut wanted: Vec<Vec<(usize, usize, &Path)>> = vec![Vec::new(); n_folders];
    at = files_at;
    for _ in 0..n_files {
        let (size, offset, folder) = (u32_at(at)?, u32_at(at + 4)?, u16_at(at + 8)?);
        let name_end = data[at + 16..]
            .iter()
            .position(|&b| b == 0)
            .context("truncated cabinet")?;
        let name = String::from_utf8_lossy(&data[at + 16..at + 16 + name_end]);
        at += 17 + name_end;
        if let Some(to) = dest.get(name.as_ref()) {
            ensure!(folder < n_folders, "{name} continues in another cabinet");
            wanted[folder].push((offset, size, to));
        }
    }
    let inflate = |(first, blocks, kind): (usize, usize, usize), need: usize| -> Result<Vec<u8>> {
        let mut buf = Vec::with_capacity(need);
        let mut at = first;
        for _ in 0..blocks {
            if buf.len() >= need {
                break;
            }
            let (len, ulen) = (u16_at(at + 4)?, u16_at(at + 6)?);
            let start = at + 8 + data_reserve;
            let block = data.get(start..start + len).context("truncated cabinet")?;
            at = start + len;
            match kind {
                0 => buf.extend_from_slice(block),
                1 => {
                    let block = block.strip_prefix(b"CK").context("bad MSZIP block")?;
                    let pos = buf.len();
                    buf.resize(pos + ulen, 0);
                    let mut state = DecompressorOxide::new();
                    let (status, _, n) = decompress(
                        &mut state,
                        block,
                        &mut buf,
                        pos,
                        TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
                    );
                    ensure!(status == TINFLStatus::Done && n == ulen, "bad MSZIP block");
                }
                k => bail!("cabinet compression {k} is not supported"),
            }
        }
        ensure!(buf.len() >= need, "truncated cabinet folder");
        Ok(buf)
    };
    std::thread::scope(|s| {
        let handles: Vec<_> = wanted
            .iter()
            .zip(&folders)
            .filter(|(w, _)| !w.is_empty())
            .map(|(w, &folder)| {
                s.spawn(move || -> Result<()> {
                    let need = w.iter().map(|(o, n, _)| o + n).max().unwrap_or(0);
                    let buf = inflate(folder, need)?;
                    for &(offset, size, to) in w {
                        let contents = &buf[offset..offset + size];
                        if to.starts_with("sdk/lib") {
                            let file = to.file_name().unwrap().to_string_lossy();
                            write_lib(&out.join(to.parent().unwrap()), &file, contents)?;
                        } else {
                            let to = out.join(to);
                            fs::create_dir_all(to.parent().unwrap())?;
                            fs::write(to, contents)?;
                        }
                    }
                    Ok(())
                })
            })
            .collect();
        handles.into_iter().try_for_each(|h| {
            h.join()
                .map_err(|_| anyhow::anyhow!("cabinet thread panicked"))?
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_sdk_preserves_in_progress_reads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let current = dir.path().join("current");
        set_current(dir.path(), "old_sdk")?;
        let mut reader = fs::File::open(&current)?;
        set_current(dir.path(), "new_sdk")?;
        let mut previous = String::new();
        reader.read_to_string(&mut previous)?;
        assert_eq!(previous, "old_sdk");
        assert_eq!(fs::read_to_string(current)?, "new_sdk");
        Ok(())
    }

    #[test]
    #[cfg(windows)]
    fn locked_sdk_selection_only_accepts_the_same_version() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir()?;
        set_current(dir.path(), "selected")?;
        let _reader = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.path().join("current"))?;
        set_current(dir.path(), "selected")?;
        assert!(set_current(dir.path(), "other").is_err());
        Ok(())
    }

    #[test]
    fn verifies_the_channel_digest_before_parsing_the_package_manifest() {
        let manifest = br#"{"packages":[{"id":"Example"}]}"#;
        let channel = serde_json::json!({"channelItems": [{
            "type": "Manifest",
            "payloads": [{"fileName": "vsman", "url": "https://example.org/vsman",
                          "sha256": crate::data::hex_sha256(manifest).to_uppercase()}]
        }]});
        let load = |bytes: &[u8]| {
            Packages::load_with(|url| match url {
                CHANNEL_URL => Ok(channel.to_string().into_bytes()),
                "https://example.org/vsman" => Ok(bytes.to_vec()),
                _ => panic!("unexpected request: {url}"),
            })
        };
        for changed in [br#"{"packages":[]}"#.as_slice(), b"invalid JSON"] {
            let err = load(changed).err().unwrap();
            assert!(
                err.to_string()
                    .contains("https://example.org/vsman has sha256")
            );
        }
        assert_eq!(
            load(manifest).unwrap().get("example").unwrap().id,
            "Example"
        );
    }

    fn p(s: &str) -> Vec<String> {
        s.split('/').map(String::from).collect()
    }

    #[test]
    fn sdk_files_map_to_xwin_layout_for_the_target_arch_only() {
        let kits = "SourceDir/Program Files/Windows Kits/10";
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Include/10.0.26100.0/um/Windows.h")),
                "x86_64"
            ),
            Some(PathBuf::from("sdk/include/um/Windows.h"))
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Include/10.0.26100.0/winrt/wrl/client.h")),
                "x86_64"
            ),
            Some(PathBuf::from("sdk/include/winrt/wrl/client.h"))
        );
        assert_eq!(
            sdk_dest(
                &p(&format!(
                    "{kits}/Include/10.0.26100.0/cppwinrt/winrt/base.h"
                )),
                "x86_64"
            ),
            None
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Lib/10.0.26100.0/um/arm64/kernel32.Lib")),
                "aarch64"
            ),
            Some(PathBuf::from("sdk/lib/um/aarch64/kernel32.Lib"))
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Lib/10.0.26100.0/um/x64/kernel32.Lib")),
                "aarch64"
            ),
            None
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Lib/10.0.26100.0/ucrt/x86/ucrt.lib")),
                "x86"
            ),
            Some(PathBuf::from("sdk/lib/ucrt/x86/ucrt.lib"))
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Lib/10.0.26100.0/um/x86/uuid.lib")),
                "x86"
            ),
            Some(PathBuf::from("sdk/lib/um/x86/uuid.lib"))
        );
        assert_eq!(
            sdk_dest(
                &p(&format!("{kits}/Lib/10.0.26100.0/ucrt/x86/libucrtd.lib")),
                "x86"
            ),
            None
        );
        assert_eq!(
            sdk_dest(&p(&format!("{kits}/Source/10.0.26100.0/ucrt/a.c")), "x86"),
            None
        );
    }

    #[test]
    fn keeps_release_runtime_libraries_only() {
        for keep in [
            "msvcrt.lib",
            "oldnames.lib",
            "libcpmt1.lib",
            "LIBCMT.lib",
            "chkstk.obj",
            "delayimp.lib",
        ] {
            assert!(is_release_lib(keep), "{keep}");
        }
        for skip in [
            "msvcrtd.lib",
            "libcpmtd0.lib",
            "vcruntimed.lib",
            "libcmt.amd64.pdb",
            "store/msvcrt.lib",
        ] {
            assert!(!is_release_lib(skip), "{skip}");
        }
    }

    #[test]
    fn library_spellings_resolve_to_one_file() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("lib");
        write_lib(&dir, "WS2_32.Lib", b"x").unwrap();
        for n in ["ws2_32.lib", "Ws2_32.lib", "WS2_32.lib", "WS2_32.Lib"] {
            assert_eq!(fs::read(dir.join(n)).unwrap(), b"x", "{n}");
        }
    }

    #[test]
    fn picks_newest_matching_version() {
        let v: Vec<String> = ["14.53", "14.52", "14.44.17.14", "14.4"]
            .map(String::from)
            .into();
        assert_eq!(pick(&v, "14.44", "x").unwrap(), "14.44.17.14");
        assert_eq!(pick(&v, "14.4", "x").unwrap(), "14.4");
        assert!(pick(&v, "14.5", "x").is_err());
        let mut sorted = ["14.50.18.0", "14.9", "14.53"].map(String::from).to_vec();
        sorted.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
        assert_eq!(sorted, ["14.53", "14.50.18.0", "14.9"]);
    }
}
