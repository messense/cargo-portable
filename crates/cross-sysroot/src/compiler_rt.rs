//! Supplemental LLVM builtins. Only native compilation may populate the cache;
//! the final linker can use an existing archive without resolving a driver.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{Libc, Target, VERSION, android, ar, cache, clang, clang::Clang, toolchain};

static FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/builtins.rs"));
static TARGETS: &str = include_str!("rt/targets.txt");
const ARCHIVE: &str = "libcompiler_rt.a";

/// Build the availability helper against the selected iOS SDK, not the
/// generated macOS headers. Archive it so only references pull it in.
pub fn ios_availability(clang: &Clang, triple: &str, sdk: &Path) -> Result<PathBuf> {
    let id = identity((&clang.exe, &clang.version()?));
    let sdk_id = cache::hash_parts([
        triple.as_bytes(),
        b"\0",
        sdk.canonicalize()?.as_os_str().as_encoded_bytes(),
        b"\0",
        crate::darwin_sdk_version(sdk)
            .unwrap_or_default()
            .as_bytes(),
    ]);
    let key = format!("compiler-rt/ios-{VERSION}-{id}-{sdk_id}");
    let dir = cache::checked_entry(
        &cache::root()?,
        &key,
        |dir| {
            anyhow::ensure!(dir.join(ARCHIVE).is_file(), "missing {ARCHIVE}");
            Ok(())
        },
        |dir| {
            let src = dir.join("os_version_check.c");
            let obj = dir.join("os_version_check.o");
            fs::write(&src, include_bytes!("rt/builtins/os_version_check.c"))?;
            let mut cmd = clang.isolated_command();
            for var in crate::env_vars::CLANG_INCLUDE_PATHS {
                cmd.env_remove(var);
            }
            cmd.env_remove(crate::env_vars::SDKROOT)
                .env_remove(crate::env_vars::IPHONEOS_DEPLOYMENT_TARGET)
                .arg(format!("--target={triple}"))
                .arg("-isysroot")
                .arg(sdk);
            if let Some(dir) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(dir);
            }
            toolchain::run(
                cmd.args(BUILTIN_FLAGS)
                    .args(["-include", "stdbool.h", "-c"])
                    .arg(&src)
                    .arg("-o")
                    .arg(&obj),
            )?;
            ar::write(
                &dir.join(ARCHIVE),
                &[("os_version_check.o".into(), fs::read(&obj)?)],
                ar::Kind::Darwin,
            )?;
            fs::remove_file(src)?;
            fs::remove_file(obj)?;
            Ok(())
        },
    )?;
    Ok(dir.join(ARCHIVE))
}

const BUILTIN_FLAGS: &[&str] = &[
    "-O2",
    "-fno-stack-protector",
    "-fvisibility=hidden",
    "-DNDEBUG",
];

pub(crate) fn sources(target: &Target) -> Option<&'static str> {
    // Both ELFv2 variants need the same sources, compiled for their own endianness.
    let abi = match crate::gnu_arch::linux_abi(target.native_triple()) {
        "powerpc64-unknown-linux-gnuelfv2" => "powerpc64le-unknown-linux-gnu",
        // x86-64 OHOS has its own row: binary128 instead of musl's x87,
        // but unlike Android it already has a nonshared atomic runtime.
        "aarch64-unknown-linux-ohos" => "aarch64-unknown-linux-musl",
        "armv7-unknown-linux-ohos" => "armv7-unknown-linux-musleabi",
        "loongarch64-unknown-linux-ohos" => "loongarch64-unknown-linux-musl",
        triple => triple,
    };
    TARGETS.lines().find_map(|line| {
        let (triple, names) = line.split_once(' ')?;
        (triple == abi).then_some(names)
    })
}

/// Wrapper setup pins the driver path and version, even before extraction.
/// Standalone cc has no wrapper file, so remember its last successful choice.
fn selection(target: &Target) -> String {
    let driver = std::env::var_os(crate::env_vars::CLANG).unwrap_or_default();
    format!(
        "compiler-rt/driver-{}-{VERSION}-{}",
        target.spec(),
        cache::hash(driver.as_encoded_bytes())
    )
}

pub(crate) fn identity((exe, version): (&Path, &str)) -> String {
    cache::hash_parts([
        exe.as_os_str().as_encoded_bytes(),
        b"\0",
        version.as_bytes(),
    ])
}

fn key(target: &Target, id: &str) -> String {
    format!("compiler-rt/{}-{VERSION}-{id}", target.spec())
}

pub(crate) fn last_driver(target: &Target) -> Option<String> {
    cache::read_metadata::<String>(&selection(target)).filter(|id| crate::data::is_hex_len(id, 12))
}

/// No discovery, subprocesses or cache writes, including on a cold link.
pub fn cached(root: &Path, target: &Target, pinned: Option<(&Path, &str)>) -> Option<PathBuf> {
    sources(target)?;
    let id = match pinned {
        Some(driver) => identity(driver),
        None => last_driver(target)?,
    };
    let path = root.join(key(target, &id)).join(ARCHIVE);
    path.is_file().then_some(path)
}

/// A wrapper may have warmed a read-only cache without standalone metadata.
pub fn cached_for_toolchain(
    root: &Path,
    target: &Target,
    _tc: &crate::Toolchain,
) -> Option<PathBuf> {
    sources(target)?;
    let runtime = cached(root, target, None);
    #[cfg(feature = "embedded-clang")]
    if runtime.is_none() && std::env::var_os(crate::env_vars::CLANG).is_none_or(|v| v.is_empty()) {
        let (exe, version) = clang::Embedded::cached_driver(root, &_tc.sysroot)?;
        return cached(root, target, Some((&exe, &version)));
    }
    runtime
}

/// Build once under the cache publication lock, even for parallel cc jobs.
pub fn prepare(
    root: &Path,
    target: &Target,
    pinned: Option<(&Path, &str)>,
    clang: &Clang,
) -> Result<()> {
    prepare_archive(root, target, pinned, clang).map(|_| ())
}

/// Return the selected archive directly: a read-only cache may not record
/// the driver's identity for a subsequent object-only link.
pub fn prepare_archive(
    root: &Path,
    target: &Target,
    pinned: Option<(&Path, &str)>,
    clang: &Clang,
) -> Result<Option<PathBuf>> {
    let Some(names) = sources(target) else {
        return Ok(None);
    };
    let version = clang.version().unwrap_or_default();
    let runtime_version = clang.runtime_version.as_deref().unwrap_or(&version);
    let id = identity(pinned.unwrap_or((&clang.exe, runtime_version)));
    let key = key(target, &id);
    let dir = cache::checked_entry(
        root,
        &key,
        |dir| {
            anyhow::ensure!(dir.join(ARCHIVE).is_file(), "missing {ARCHIVE}");
            Ok(())
        },
        |dir| build(dir, target, clang, names, &version),
    )
    .with_context(|| format!("building compiler-rt for {target}"))?;
    if pinned.is_none() {
        remember(target, &id);
    }
    Ok(Some(dir.join(ARCHIVE)))
}

pub(crate) fn remember(target: &Target, id: &str) {
    let driver = selection(target);
    if cache::read_metadata::<String>(&driver).as_deref() != Some(id) {
        cache::store_metadata(&driver, &id);
    }
}

/// Warm both generated wrappers and standalone links for prebuilt native inputs.
pub fn warm(tc: &crate::Toolchain, target: &Target) -> Result<()> {
    if sources(target).is_none()
        || (matches!(target.libc, Libc::Android(_)) && !android::portable_for(target)?)
    {
        return Ok(());
    }
    let root = cache::root()?;
    let driver = clang::for_toolchain(target, &tc.into(), |_, _| {})?
        .context("preparing compiler-rt needs clang or zig")?;
    let version = driver.version()?;
    let pinned = (driver.exe.as_path(), version.as_str());
    if cached(&root, target, Some(pinned)).is_none() {
        #[cfg(feature = "embedded-clang")]
        let resolved = driver
            .embedded
            .as_ref()
            .map(|bundle| bundle.resolve(target, |_, _| {}))
            .transpose()?;
        let cc = &driver;
        #[cfg(feature = "embedded-clang")]
        let cc = resolved.as_ref().unwrap_or(cc);
        prepare(&root, target, Some(pinned), cc)?;
    }
    remember(target, &identity(pinned));
    Ok(())
}

fn build(dir: &Path, target: &Target, clang: &Clang, names: &str, version: &str) -> Result<()> {
    let src = dir.join("builtins");
    crate::runtime::write_embedded_files(&src, FILES)?;
    // Never inherit project flags (notably LTO, sanitizers or -march=native).
    let mut flags = vec![format!("--target={}", target.clang_triple())];
    if clang.supports_no_default_config() {
        flags.push("--no-default-config".into());
    }
    clang::add_abi_flags(&mut flags, target, true);
    if matches!(target.libc, Libc::Android(_)) {
        android::add_abi_flags(&mut flags, target);
    }
    if !matches!(target.libc, Libc::Mingw | Libc::Wasi) {
        flags.push("-fPIC".into());
    }
    if target.triple.ends_with("eabihf") {
        flags.push("-DCOMPILER_RT_ARMHF_TARGET".into());
    }
    if target.arch() == "x86_64" {
        flags.push("-DCOMPILER_RT_HAS_FLOAT16".into());
    }
    let parsed = clang::parse_version(version);
    let has_bf16 = parsed.is_some_and(clang::ClangVersion::supports_bfloat16);
    let has_fp16 = parsed.is_some_and(clang::ClangVersion::supports_float16);
    let selected: Vec<_> = names
        .split_whitespace()
        .filter(|name| (!name.ends_with("bf2") || has_bf16) && (!name.contains("hf") || has_fp16))
        .enumerate()
        .collect();
    let members = crate::parallel::try_map(selected, |(idx, name)| {
        let obj = src.join(format!("temp_{idx}.o"));
        // Use target headers for Darwin dispatch and the BSD cache barriers.
        let mut cmd = if matches!(name, "os_version_check" | "freebsd_clear_cache")
            || (name == "clear_cache" && target.triple == "riscv64gc-unknown-openbsd")
        {
            clang.compile_command(target, false)?
        } else {
            let mut cmd = clang.command();
            cmd.args(&flags)
                .args(["-ffreestanding", "-nostdlibinc", "-I"])
                .arg(src.join("include"))
                .arg("-I")
                .arg(&src);
            if let Some(headers) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(headers);
            }
            cmd
        };
        // RV32 has IEEE binary128 long double, but compiler-rt also needs
        // an integer type of the same width to enable the complex helpers.
        if target.arch() == "riscv32gc" && matches!(name, "divtc3" | "multc3") {
            cmd.arg("-fforce-enable-int128");
        }
        cmd.args(BUILTIN_FLAGS);
        toolchain::run(
            cmd.arg("-c")
                .arg(src.join(format!("{name}.c")))
                .arg("-o")
                .arg(&obj),
        )?;
        let bytes = fs::read(&obj)?;
        fs::remove_file(&obj)?;
        Ok((format!("{}.o", name.rsplit('/').next().unwrap()), bytes))
    })?;
    fs::remove_dir_all(src)?;
    let kind = if target.libc == Libc::Darwin {
        ar::Kind::Darwin
    } else {
        ar::Kind::Gnu
    };
    ar::write(&dir.join(ARCHIVE), &members, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elfv2_supplies_clear_cache_on_both_endiannesses() {
        for triple in [
            "powerpc64-unknown-linux-gnuelfv2",
            "powerpc64le-oe-linux-gnu",
        ] {
            let target = Target::parse(triple).unwrap();
            assert!(
                sources(&target)
                    .unwrap()
                    .split_whitespace()
                    .any(|s| s == "clear_cache")
            );
        }
    }

    #[test]
    fn ohos_quad_helpers_share_the_sysroots_atomic_runtime() {
        let target = Target::parse("x86_64-unknown-linux-ohos").unwrap();
        let names: Vec<_> = sources(&target).unwrap().split_whitespace().collect();
        assert!(names.contains(&"multc3") && names.contains(&"divtc3"));
        assert!(!names.contains(&"atomic"));
    }

    #[test]
    fn manifest_has_unique_targets_and_embedded_sources() {
        let mut triples = std::collections::HashSet::new();
        for line in TARGETS.lines() {
            let (triple, names) = line.split_once(' ').unwrap();
            assert!(triples.insert(triple));
            assert!(Target::supported_triples().any(|t| t == triple), "{triple}");
            for name in names.split_whitespace() {
                assert!(
                    FILES.iter().any(|(file, _)| *file == format!("{name}.c")),
                    "{name}"
                );
            }
        }
    }
}
