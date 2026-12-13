//! Cross-compilation sysroots for Rust, generated from `rustc` and `rust-lld`
//! alone: versioned glibc stubs and startup objects, macOS `.tbd` files, and
//! the mingw import libraries. C and C++ support adds a header pack, a stock
//! clang, and a libc++ built and cached per target.

pub mod ar;
pub mod cache;
pub mod clang;
mod download;
pub mod glibc;
pub mod libcxx;
pub mod target;
pub mod toolchain;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub use target::{GlibcVersion, Libc, Target};
pub use toolchain::Toolchain;

/// The cache layout version. Bump it when generated files change.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static LIBSYSTEM_TBD: &[u8] = include_bytes!("../data/libSystem.tbd");
static SDK_SETTINGS: &[u8] = include_bytes!("../data/SDKSettings.json");

/// A prepared sysroot for one target.
#[derive(Clone, Debug)]
pub struct Sysroot {
    pub target: Target,
    /// Directory the linker searches (`-L`), or the SDK root on macOS.
    /// `None` for musl, where rustup's self-contained files are enough.
    pub dir: Option<PathBuf>,
}

/// Prepare (or reuse from the cache) the sysroot for `target`.
pub fn prepare(tc: &Toolchain, target: &Target) -> Result<Sysroot> {
    tc.check_target_installed(&target.triple)?;
    let dir = match target.libc {
        Libc::Glibc(v) => {
            let key = format!(
                "glibc/{}-{v}-{VERSION}-{}",
                target.triple,
                cache::hash(glibc::ABILISTS)
            );
            Some(cache::entry(&key, |out| glibc::build(tc, target, out))?)
        }
        Libc::Musl => None,
        Libc::Darwin => {
            let key = format!("darwin/sdk-{VERSION}-{}", cache::hash(LIBSYSTEM_TBD));
            Some(cache::entry(&key, build_darwin_sdk)?)
        }
        Libc::Mingw => {
            let key = format!("mingw/{}-{}", target.triple, tc.release);
            Some(cache::entry(&key, |out| {
                download::mingw_libs(tc, &target.triple, out)
            })?)
        }
    };
    Ok(Sysroot {
        target: target.clone(),
        dir,
    })
}

/// A minimal macOS SDK: `libSystem.tbd` (from zig) with the aliases rustc
/// and C code link against. Frameworks need a real SDK via `SDKROOT`.
fn build_darwin_sdk(out: &Path) -> Result<()> {
    let lib = out.join("usr/lib");
    fs::create_dir_all(&lib)?;
    fs::write(lib.join("libSystem.tbd"), LIBSYSTEM_TBD)?;
    for alias in [
        "libc",
        "libm",
        "libpthread",
        "libiconv",
        "libdl",
        "libresolv",
    ] {
        fs::write(lib.join(format!("{alias}.tbd")), LIBSYSTEM_TBD)?;
    }
    fs::write(out.join("SDKSettings.json"), SDK_SETTINGS)?;
    Ok(())
}

/// The `SDKSettings.json` version, used as the SDK version for ld64.
pub fn darwin_sdk_version(sdk: &Path) -> Result<String> {
    let s = fs::read_to_string(sdk.join("SDKSettings.json"))?;
    let v = s
        .split("\"Version\"")
        .nth(1)
        .context("no Version in SDKSettings.json")?;
    Ok(v.split('"')
        .nth(1)
        .context("bad SDKSettings.json")?
        .to_string())
}
