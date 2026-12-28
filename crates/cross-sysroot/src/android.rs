//! Android toolchains: an installed NDK by default, or a pinned AOSP pack.
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};

use crate::{cache, data, download};

const ASSET: &str = "cross-sysroot-android-20261223.tar.xz";
const BASE_URL: &str =
    "https://github.com/messense/cargo-portable/releases/download/android-20261223";
const SHA256: &str = "6996df8185c30ec1eeb8901d2a112b03e3d0bda93370fbc22127f731034dced8";

pub const TRIPLES: [&str; 7] = [
    "aarch64-linux-android",
    "arm-linux-androideabi",
    "armv7-linux-androideabi",
    "thumbv7neon-linux-androideabi",
    "x86_64-linux-android",
    "i686-linux-android",
    "riscv64-linux-android",
];

pub fn minimum_api(arch: &str) -> u32 {
    if arch == "riscv64" { 35 } else { 21 }
}

pub fn portable() -> Result<bool> {
    select_backend(false)
}

/// RISC-V is experimental and only supported by the source-derived backend.
pub fn portable_for(target: &crate::Target) -> Result<bool> {
    select_backend(target.arch() == "riscv64")
}

fn select_backend(portable_only: bool) -> Result<bool> {
    match env::var_os(crate::env_vars::CARGO_PORTABLE_ANDROID_BACKEND).as_deref() {
        None => Ok(portable_only),
        Some(name) if name == "ndk" && portable_only => {
            bail!("riscv64-linux-android requires CARGO_PORTABLE_ANDROID_BACKEND=portable")
        }
        Some(name) if name == "ndk" => Ok(false),
        Some(name) if name == "portable" => Ok(true),
        Some(name) => {
            bail!("invalid CARGO_PORTABLE_ANDROID_BACKEND={name:?}; expected ndk or portable")
        }
    }
}

/// The NDK's triple for `target`. Its armeabi-v7a toolchain and libraries
/// serve every 32-bit ARM Rust target, as API 21 and later need ARMv7.
pub fn ndk_triple(target: &crate::Target) -> &str {
    match target.arch() {
        "arm" | "armv7" | "thumbv7neon" => "armv7a-linux-androideabi",
        _ => &target.triple,
    }
}

pub fn lib_dir(root: &Path, target: &crate::Target) -> PathBuf {
    root.join("usr/lib").join(ndk_triple(target))
}

/// Library directory inside an Android sysroot (`portable` pack or NDK).
/// NDK library directories use `arm-linux-androideabi`, unlike Clang's
/// `armv7a-linux-androideabi` target and the portable pack.
pub(crate) fn sysroot_lib_dir(root: &Path, target: &crate::Target, portable: bool) -> PathBuf {
    if !portable && ndk_triple(target) == "armv7a-linux-androideabi" {
        root.join("usr/lib/arm-linux-androideabi")
    } else {
        lib_dir(root, target)
    }
}

pub(crate) fn ndk_override(api: u32) -> Result<Option<PathBuf>> {
    if env::var_os(crate::env_vars::ANDROID_NDK_HOME).is_none_or(|v| v.is_empty()) {
        return Ok(None);
    }
    locate(api).map(Some)
}

/// The Rust fallback is target-specific, independent of the pack and minSdk.
pub fn runtime_key(target: &crate::Target) -> String {
    cache::Namespace::Android.generated(&target.triple, &[])
}

/// Bionic's dynamic linker, the executable interpreter.
pub fn linker(target: &crate::Target) -> &'static str {
    match target.arch() {
        "aarch64" | "x86_64" | "riscv64" => "/system/bin/linker64",
        _ => "/system/bin/linker",
    }
}

/// Ask the NDK driver for its target-specific compiler-rt archive.
pub fn ndk_builtins(clang: &crate::clang::Clang, target: &crate::Target) -> Result<PathBuf> {
    let path = crate::toolchain::output(
        clang
            .command()
            .arg(format!("--target={}", target.clang_triple()))
            .arg("--print-libgcc-file-name"),
    )?;
    Ok(PathBuf::from(path.trim_end()))
}

pub(crate) fn local_root(target: &crate::Target, api: u32) -> Result<Option<PathBuf>> {
    let floor = minimum_api(target.arch());
    ensure!(
        (floor..=37).contains(&api),
        "Android minSdk {api} outside portable range {floor}..=37"
    );
    let root = env::var_os(crate::env_vars::CARGO_PORTABLE_ANDROID_SYSROOT);
    root.map(|dir| {
        ensure!(!dir.is_empty(), "CARGO_PORTABLE_ANDROID_SYSROOT is empty");
        Ok(std::path::absolute(dir)?)
    })
    .transpose()
}

pub(crate) fn pack_key() -> String {
    format!("data/android-20261223-{}", &SHA256[..16])
}

fn local_pack(target: &crate::Target) -> Result<Option<Vec<u8>>> {
    if let Some(dir) = env::var_os(crate::env_vars::CARGO_PORTABLE_DATA) {
        let path = Path::new(&dir).join(ASSET);
        let bytes = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        download::verify_asset(path.display(), &bytes, SHA256)?;
        return Ok(Some(bytes));
    }
    ensure!(
        !download::offline()?,
        "missing {ASSET} offline; run `cargo portable prepare --target {target}` online or set CARGO_PORTABLE_DATA to a directory holding {ASSET}"
    );
    Ok(None)
}

/// Report availability without downloading, unpacking or writing cache files.
pub fn portable_status(target: &crate::Target, api: u32) -> Result<String> {
    let root = if let Some(root) = local_root(target, api)? {
        root
    } else {
        let root = cache::root()?.join(pack_key());
        if !root.try_exists()? {
            return Ok(if local_pack(target)?.is_some() {
                format!("{ASSET} verified locally; will unpack on first use")
            } else {
                format!("{ASSET} will download on first use")
            });
        }
        root
    };
    check_portable(&root, target, api)?;
    Ok(root.display().to_string())
}

pub fn portable_root(target: &crate::Target, api: u32) -> Result<PathBuf> {
    if let Some(root) = local_root(target, api)? {
        check_portable(&root, target, api)?;
        return Ok(root);
    }
    cache::checked_entry(
        &cache::root()?,
        &pack_key(),
        |root| check_portable(root, target, api),
        |out| {
            let bytes = match local_pack(target)? {
                Some(bytes) => bytes,
                None => {
                    let mirrors = env::var(crate::env_vars::CARGO_PORTABLE_DATA_URL).ok();
                    let urls: Vec<_> = data::parse_base_urls(mirrors.as_deref(), BASE_URL)
                        .into_iter()
                        .map(|base| format!("{base}/{ASSET}"))
                        .collect();
                    download::fetch_any_verified(&urls, Some(SHA256))
                    .with_context(|| format!("cannot download {ASSET}; set CARGO_PORTABLE_ANDROID_SYSROOT to a local sysroot built with scripts/build-android-sysroot.sh"))?.1
                }
            };
            download::unpack_tar_xz(&bytes, out, 0, |p| Some(p.to_path_buf()))?;
            Ok(())
        },
    )
}

fn check_portable(root: &Path, target: &crate::Target, api: u32) -> Result<()> {
    let lib = lib_dir(root, target);
    let platform = lib.join(api.to_string());
    for file in [
        root.join("android-v1"),
        root.join("usr/include/jni.h"),
        root.join("usr/include/android/log.h"),
        lib.join("libunwind.a"),
        platform.join("crtbegin_so.o"),
        platform.join("crtend_so.o"),
        platform.join("crtbegin_dynamic.o"),
        platform.join("crtend_android.o"),
        platform.join("libc.so"),
        platform.join("libdl.so"),
        platform.join("libm.so"),
        platform.join("liblog.so"),
    ] {
        ensure!(
            file.is_file(),
            "incomplete portable Android sysroot: missing {}",
            file.display()
        );
    }
    Ok(())
}

pub fn portable_flags(target: &crate::Target, root: &Path) -> Vec<String> {
    let mut flags = vec![
        format!("--target={}", target.clang_triple()),
        format!("--sysroot={}", root.display()),
    ];
    let headers = add_abi_flags(&mut flags, target);
    flags.push("-idirafter".into());
    flags.push(format!("{}/usr/include/asm-{headers}", root.display()));
    flags
}

pub(crate) fn add_abi_flags(flags: &mut Vec<String>, target: &crate::Target) -> &'static str {
    match target.arch() {
        "aarch64" => {
            flags.push("-mno-outline-atomics".into());
            "arm64"
        }
        "arm" | "armv7" => {
            flags.extend(["-mfloat-abi=softfp", "-mfpu=vfpv3-d16"].map(String::from));
            "arm"
        }
        "thumbv7neon" => {
            flags.extend(["-mfloat-abi=softfp", "-mfpu=neon"].map(String::from));
            "arm"
        }
        "i686" => {
            flags.push("-mstackrealign".into());
            "x86"
        }
        "x86_64" => "x86",
        "riscv64" => {
            flags.extend(["-march=rv64gcv_zba_zbb_zbs", "-mabi=lp64d"].map(String::from));
            "riscv"
        }
        _ => unreachable!(),
    }
}

/// Locate the host toolchain and check the requested API before Clang can
/// silently select a different platform for an out-of-range request.
pub fn locate(api: u32) -> Result<PathBuf> {
    let root = env::var_os(crate::env_vars::ANDROID_NDK_HOME)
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
