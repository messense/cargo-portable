//! Cross-compilation sysroots for Rust, generated from `rustc` and `rust-lld`
//! alone: versioned glibc stubs and startup objects, macOS `.tbd` files, and
//! the mingw import libraries. C and C++ support adds a header pack, a stock
//! clang, and a libc++ built and cached per target.

#![cfg_attr(not(test), warn(clippy::print_stderr, clippy::print_stdout))]

pub mod android;
pub mod ar;
pub mod bsd;
mod cabi;
pub mod cache;
pub mod clang;
pub mod compiler_rt;
pub mod darwin;
pub mod data;
pub mod download;
mod elf;
pub mod env_vars;
pub mod glibc;
mod gnu_arch;
mod haiku;
pub mod inventory;
pub mod libcxx;
pub mod macos_sdk;
pub mod mingw;
pub mod msvc_sdk;
pub mod musl;
mod ohos;
mod parallel;
pub mod profiler;
pub mod reporter;
mod runtime;
pub mod solarish;
mod stub_libs;
pub mod target;
pub mod toolchain;
mod unwind;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

pub use darwin::{DARWIN_WEAK_UTI, MACOS_ADDITIONS, darwin_sdk_version};
pub use mingw::{mingw_dxguid, mingw_import_lib};
pub use stub_libs::{stub_libs, stub_libs_in};
pub use target::{Bsd, GlibcVersion, Libc, Solarish, Target};
pub use toolchain::Toolchain;

/// Third-party notices for the ABI data and compiler-rt ports embedded in the CLI.
pub const VENDORED_LICENSES: &str = concat!(
    include_str!("../data/LICENSES"),
    "\n",
    include_str!("../data/haiku.LICENSE"),
    "\n",
    include_str!("rt/LICENSE.TXT"),
);

/// The cache layout version: the crate version and a hash of its sources,
/// so changed generators never reuse stale cache entries.
pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CROSS_SYSROOT_SRC_HASH")
);

/// A prepared sysroot for one target.
#[derive(Clone, Debug)]
pub struct Sysroot {
    pub target: Target,
    pub portable_android: bool,
    /// Root containing the target Rust libraries, including source builds.
    pub rust_sysroot: PathBuf,
    /// Directory the linker searches (`-L`), or the SDK root on macOS.
    /// `None` for WASI. On musl it holds only what rustup's self-contained
    /// files lack (see [`musl`]).
    pub dir: Option<PathBuf>,
}

impl Sysroot {
    /// The generated sysroot or SDK directory, or `self-contained` under
    /// `rust_sysroot` for targets like WASI that carry no separate directory.
    pub fn effective_dir(&self) -> PathBuf {
        self.dir.clone().unwrap_or_else(|| {
            toolchain::rustlib_dir(&self.rust_sysroot, &self.target.triple).join("self-contained")
        })
    }
}

/// Prepare (or reuse from the cache) the sysroot for `target`.
pub fn prepare(tc: &Toolchain, target: &Target) -> Result<Sysroot> {
    prepare_for_targets(tc, target, &[])
}

fn rust_version(tc: &Toolchain) -> String {
    match &tc.commit_date {
        Some(date) => format!("{}-{date}", tc.release),
        None => tc.release.clone(),
    }
}

/// Prepare one sysroot with the shared macOS minimum of a multi-target build.
pub fn prepare_for_targets(tc: &Toolchain, target: &Target, targets: &[Target]) -> Result<Sysroot> {
    prepare_sysroot(tc, target, targets, false)
}

/// Prepare a standalone C/C++ link. SDK-backed links need only host tools.
pub fn prepare_native(tc: &Toolchain, target: &Target) -> Result<Sysroot> {
    if target.triple == musl::HEXAGON {
        return Ok(Sysroot {
            target: target.clone(),
            portable_android: false,
            rust_sysroot: tc.sysroot.clone(),
            dir: Some(musl::hexagon::runtime(target)?),
        });
    }
    prepare_sysroot(tc, target, &[], true)
}

fn musl_key(tc: &Toolchain, target: &Target, source: bool) -> String {
    let provider = if source { "source" } else { "rustup" };
    format!(
        "musl/{}-{provider}-{}-{VERSION}",
        target.triple,
        rust_version(tc)
    )
}

fn glibc_key(tc: &Toolchain, target: &Target, v: GlibcVersion) -> Result<String> {
    let mut key = format!(
        "glibc/{}-{v}-{VERSION}-{}",
        target.native_triple(),
        glibc::abi_hash(target)?
    );
    // Vega's static unwinder comes from this toolchain's rust-src.
    if target.triple.contains("-vega-") {
        key.push_str(&format!("-{}", rust_version(tc)));
    }
    Ok(key)
}

fn bsd_key(target: &Target, inputs: &str) -> String {
    format!(
        "{}/{}-{VERSION}-{inputs}",
        target.pack_part(),
        target.spec()
    )
}

fn prepare_sysroot(
    tc: &Toolchain,
    target: &Target,
    targets: &[Target],
    standalone: bool,
) -> Result<Sysroot> {
    if target.libc == Libc::Musl
        && (download::offline()?
            || std::env::var_os(env_vars::CARGO_PORTABLE_MUSL_SOURCE).is_some())
        && tc.needs_build_std(target)?
    {
        musl::preflight_source(target, &musl_key(tc, target, true))?;
    }
    // These packs are required even for Rust-only links. Populate the normal
    // cache before building std, but only after checking toolchain support.
    let portable_android =
        matches!(target.libc, Libc::Android(_)) && android::portable_for(target)?;
    match target.libc {
        // Check before cache lookup: standalone C may have populated a
        // FreeBSD 13 sysroot that is not supported for Rust builds.
        Libc::Bsd(Bsd::FreeBsd, ..) if !standalone => bsd::check_rust_version(target)?,
        Libc::Bsd(Bsd::DragonFly, ..) if tc.needs_build_std(target)? => {
            data::header_part_for(target)?;
        }
        Libc::Android(api) if portable_android && tc.needs_build_std(target)? => {
            android::portable_root(target, api)?;
        }
        _ => {}
    }
    let rust_sysroot = match target.libc {
        Libc::Darwin | Libc::Msvc | Libc::Android(_) if standalone && !portable_android => {
            tc.sysroot.clone()
        }
        _ => tc.prepare_std(&target.triple)?,
    };
    let local;
    let tc = if rust_sysroot != tc.sysroot {
        local = Toolchain {
            target_root: Some(rust_sysroot.clone()),
            ..tc.clone()
        };
        &local
    } else {
        tc
    };
    let personality = |out: &Path| runtime_archive(tc, target, out, runtime::PERSONALITY);
    let dir = match target.libc {
        Libc::Glibc(v) => {
            // Check the Rust floor even when a standalone link warmed the cache.
            let selection = glibc::selection(target, standalone)?;
            let key = glibc_key(tc, target, v)?;
            Some(cache::entry(&key, |out| {
                glibc::build_selected(tc, target, out, selection)?;
                personality(out)
            })?)
        }
        // The stub libc.so comes from rustup's libc.a, which a toolchain
        // update can change.
        Libc::Musl => {
            let key = musl_key(tc, target, tc.target_root.is_some());
            Some(cache::entry(&key, |out| {
                musl::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Ohos => Some(ohos::prepare(tc, target)?),
        Libc::Wasi => None,
        Libc::Android(api) if portable_android => {
            let root = android::portable_root(target, api)?;
            // The pack may be shared or supplied read-only by the user.
            cache::entry(&android::runtime_key(target), personality)?;
            Some(root)
        }
        Libc::Android(api) => Some(android::locate(api)?),
        // Microsoft's libraries, which cargo-portable never ships.
        Libc::Msvc => Some(msvc_sdk::locate(target)?),
        Libc::Bsd(os, ..) => {
            let inputs = if os == Bsd::DragonFly {
                let pack = data::header_part_for(target)?;
                format!(
                    "{}-{}",
                    rust_version(tc),
                    data::id(&pack, target.pack_part())
                )
            } else {
                cache::hash(bsd::database(os))
            };
            let key = bsd_key(target, &inputs);
            Some(cache::entry(&key, |out| {
                bsd::build_native(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Haiku => {
            let key = format!(
                "haiku/{}-{VERSION}-{}",
                target.triple,
                cache::hash(haiku::ABI)
            );
            Some(cache::entry(&key, |out| {
                haiku::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Solarish(_) => {
            let key = format!(
                "illumos/{}-{VERSION}-{}",
                target.triple,
                cache::hash(solarish::ABI)
            );
            Some(cache::entry(&key, |out| {
                solarish::build(tc, target, out)?;
                personality(out)
            })?)
        }
        Libc::Darwin => Some(darwin::darwin_sdk(target, targets)?),
        Libc::Mingw => {
            let key = mingw::cache_key(tc, target);
            Some(cache::entry(&key, |out| {
                mingw::build(tc, target, out, personality)
            })?)
        }
    };
    Ok(Sysroot {
        target: target.clone(),
        portable_android,
        rust_sysroot,
        dir,
    })
}

/// Keep fallback helpers in lazy archives, separate from user libraries.
pub(crate) fn runtime_archive(
    tc: &Toolchain,
    target: &Target,
    out: &Path,
    helper: runtime::Helper,
) -> Result<()> {
    let work = out.join("work");
    fs::create_dir_all(&work)?;
    runtime::archive(
        tc,
        target.native_triple(),
        &work,
        &out.join(format!("libportable_{}.a", helper.name)),
        &[helper],
        &[],
    )?;
    fs::remove_dir_all(work)?;
    Ok(())
}

#[cfg(test)]
mod tests;
