//! Real guest libraries for QEMU, separate from the generated link stubs.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use lzma_rust2::XzReader;

use crate::{GlibcVersion, Target, ar, cache, digest, download};

pub const RUNTIME_LIBS: &[&str] = &[
    "libc.so.6",
    "libgcc_s.so.1",
    "libpthread.so.0",
    "libm.so.6",
    "libdl.so.2",
    "librt.so.1",
    "libutil.so.1",
    "libresolv.so.2",
    "libnss_files.so.2",
    "libnss_dns.so.2",
];

#[derive(serde::Deserialize)]
struct Package {
    url: String,
    sha256: String,
}

fn manifest() -> Result<BTreeMap<String, Vec<Package>>> {
    Ok(serde_json::from_str(include_str!("runtime.json"))?)
}

// Bump the layout version when extraction changes. Unrelated sysroot generator
// changes and mirror URL updates should not force another toolchain download.
fn runtime_key(spec: &str, sources: &[Package]) -> String {
    let pins: String = sources.iter().map(|p| p.sha256.as_str()).collect();
    format!(
        "{}/{spec}-v2-{}",
        cache::Namespace::GlibcRuntime.as_str(),
        digest::hex_sha256(pins.as_bytes())
    )
}

pub fn provision_runtime(target: &Target) -> Result<PathBuf> {
    let spec = target.spec();
    let packages = manifest()?;
    let sources = packages
        .get(&spec)
        .with_context(|| format!("no automatic QEMU runtime for {spec}; pass --runtime <root>"))?;
    let loader = Path::new(super::ldso(target)?.trim_start_matches('/'));
    let key = runtime_key(&spec, sources);
    cache::checked_entry(
        &cache::root()?,
        &key,
        |root| {
            ensure!(
                root.join(loader).is_file() && root.join("etc/ld.so.cache").is_file(),
                "incomplete runtime for {spec}"
            );
            for name in RUNTIME_LIBS {
                // glibc 2.34 folded libutil into libc. Newer ports such as
                // LoongArch never shipped the compatibility DSO.
                if *name == "libutil.so.1" && target.glibc() >= Some(GlibcVersion::new(2, 34, 0)) {
                    continue;
                }
                ensure!(
                    root.join("lib").join(name).is_file(),
                    "missing {name} for {spec}"
                );
            }
            Ok(())
        },
        |root| {
            fs::create_dir(root.join("lib"))?;
            fs::create_dir_all(root.join(loader).parent().unwrap())?;
            // Shadow the host's loader cache under QEMU's path translation.
            fs::create_dir(root.join("etc"))?;
            fs::write(root.join("etc/ld.so.cache"), [])?;
            for package in sources {
                let (_, bytes) = download::fetch_any_verified(
                    std::slice::from_ref(&package.url),
                    Some(&package.sha256),
                )?;
                extract(&bytes, root, loader)
                    .with_context(|| format!("extracting {}", package.url))?;
            }
            Ok(())
        },
    )
    .with_context(|| {
        format!(
            "cannot provision QEMU runtime for {spec}; pass --runtime <root> to use a local runtime"
        )
    })
}

fn extract(data: &[u8], root: &Path, loader: &Path) -> Result<()> {
    if data.starts_with(b"\xed\xab\xee\xdb") {
        // The pinned CentOS and Fedora RPMs contain one XZ-compressed newc payload.
        let start = data
            .windows(6)
            .position(|s| s == b"\xfd7zXZ\0")
            .context("missing RPM payload")?;
        let mut stream = XzReader::new(&data[start..], false);
        loop {
            let mut entry = cpio::newc::Reader::new(stream)?;
            if entry.entry().is_trailer() {
                return Ok(());
            }
            let path = Path::new(entry.entry().name());
            if entry.entry().mode() & 0o170000 == 0o100000
                && matches!(
                    path.parent().and_then(Path::to_str),
                    Some("./lib" | "./lib64")
                )
                && entry.entry().name().contains(".so")
            {
                install(&mut entry, root, loader)?;
            }
            stream = entry.finish()?;
        }
    }
    if data.starts_with(b"!<arch>\n") {
        let (_, payload) = ar::parse(data)?
            .into_iter()
            .find(|(name, _)| name == "data.tar.xz")
            .context("missing Debian payload")?;
        extract_tar(
            XzReader::new(payload.as_slice(), false),
            "lib",
            root,
            loader,
        )
    } else if data.starts_with(b"\x1f\x8b") {
        extract_tar(
            flate2::read::GzDecoder::new(data),
            "target/usr/lib64",
            root,
            loader,
        )
    } else {
        extract_tar(XzReader::new(data, false), "sysroot/lib", root, loader)
    }
}

fn extract_tar(reader: impl Read, dir: &str, root: &Path, loader: &Path) -> Result<()> {
    for entry in tar::Archive::new(reader).entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        if entry.header().entry_type().is_file()
            && path.parent().is_some_and(|p| p.ends_with(dir))
            && path.to_string_lossy().contains(".so")
        {
            install(&mut entry, root, loader)?;
        }
    }
    Ok(())
}

// Older packages use versioned filenames and symlinks. Never unpack links or
// use archive paths as destinations. Only install known ELF SONAMEs.
fn install(reader: &mut impl Read, root: &Path, loader: &Path) -> Result<()> {
    let mut data = Vec::new();
    reader.read_to_end(&mut data)?;
    if !data.starts_with(b"\x7fELF") {
        return Ok(());
    }
    if let Some(name) = goblin::elf::Elf::parse(&data)?.soname {
        if Some(name) == loader.file_name().and_then(|s| s.to_str()) {
            fs::write(root.join(loader), &data)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(root.join(loader), fs::Permissions::from_mode(0o755))?;
            }
        } else if RUNTIME_LIBS.contains(&name) {
            fs::write(root.join("lib").join(name), &data)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
