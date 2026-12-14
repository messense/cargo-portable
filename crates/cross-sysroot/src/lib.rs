//! Cross-compilation sysroots for Rust, generated from `rustc` and `rust-lld`
//! alone: versioned glibc stubs and startup objects, macOS `.tbd` files, and
//! the mingw import libraries. C and C++ support adds a header pack, a stock
//! clang, and a libc++ built and cached per target.

pub mod ar;
pub mod bsd;
pub mod cache;
pub mod clang;
pub mod data;
mod download;
pub mod glibc;
pub mod libcxx;
pub mod target;
pub mod toolchain;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub use target::{Bsd, GlibcVersion, Libc, Target};
pub use toolchain::Toolchain;

/// The cache layout version: the crate version and a hash of its sources,
/// so changed generators never reuse stale cache entries.
pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    "-",
    env!("CROSS_SYSROOT_SRC_HASH")
);

static LIBSYSTEM_TBD: &[u8] = include_bytes!("../data/libSystem.tbd");
static SDK_SETTINGS: &[u8] = include_bytes!("../data/SDKSettings.json");

/// A prepared sysroot for one target.
#[derive(Clone, Debug)]
pub struct Sysroot {
    pub target: Target,
    /// Directory the linker searches (`-L`), or the SDK root on macOS.
    /// `None` for musl, where rustup's self-contained files are enough,
    /// except on 32-bit ARM (see [`Libc::Musl`]'s case in [`prepare`]).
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
        // rustup's self-contained musl is enough, but C programs for 32-bit
        // ARM need the weak personality routine libc_nonshared.a has for
        // glibc.
        Libc::Musl if target.arch().starts_with("arm") || target.arch().starts_with("thumb") => {
            let key = format!("musl/{}-{VERSION}", target.triple);
            Some(cache::entry(&key, |out| {
                let obj = tc.compile_obj(
                    &target.triple,
                    glibc::ARM_EH_PERSONALITY,
                    out,
                    "eh_personality",
                )?;
                ar::write(
                    &out.join("libc_nonshared.a"),
                    &[("eh_personality.o".into(), fs::read(&obj)?)],
                    ar::Kind::Gnu,
                )?;
                fs::remove_file(obj)?;
                fs::remove_file(out.join("eh_personality.rs"))?;
                Ok(())
            })?)
        }
        Libc::Musl | Libc::Wasi => None,
        Libc::Bsd(os, ..) => {
            let key = format!(
                "{}/{}-{VERSION}-{}",
                target.pack_part(),
                target.spec(),
                cache::hash(bsd::abilists(os))
            );
            Some(cache::entry(&key, |out| bsd::build(tc, target, out))?)
        }
        Libc::Darwin => {
            let tbd = drop_tbd_targets(std::str::from_utf8(LIBSYSTEM_TBD)?, "arm64e.x1-");
            let key = format!("darwin/sdk-{VERSION}-{}", cache::hash(tbd.as_bytes()));
            Some(cache::entry(&key, |out| build_darwin_sdk(&tbd, out))?)
        }
        Libc::Mingw => {
            let key = format!("mingw/{}-{}-{VERSION}", target.triple, tc.release);
            Some(cache::entry(&key, |out| {
                download::mingw_libs(tc, &target.triple, out)?;
                if target.triple == "i686-pc-windows-gnu" {
                    patch_i686_rs_objects(tc, &target.triple, out)?;
                }
                // gnullvm links the UCRT, which has what this adds to msvcrt.
                if !target.is_gnullvm() {
                    add_mingw_compat(tc, &target.triple, out)?;
                } else if !out.join("libuuid.a").exists() {
                    // CMake links every Windows program with -luuid, a static
                    // library of COM GUIDs gnullvm's rust-mingw lacks. Code
                    // that uses one of them fails to link, naming it.
                    ar::write(&out.join("libuuid.a"), &[], ar::Kind::Gnu)?;
                }
                add_imp_pointers(&[out.join("libmsvcrt.a"), out.join("libmingwex.a")])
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
fn build_darwin_sdk(tbd: &str, out: &Path) -> Result<()> {
    let lib = out.join("usr/lib");
    fs::create_dir_all(&lib)?;
    fs::write(lib.join("libSystem.tbd"), tbd)?;
    for alias in [
        "libc",
        "libm",
        "libpthread",
        "libiconv",
        "libdl",
        "libresolv",
    ] {
        fs::write(lib.join(format!("{alias}.tbd")), tbd)?;
    }
    fs::write(out.join("SDKSettings.json"), SDK_SETTINGS)?;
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

/// A directory holding `lib<name>.a`, the import library of a Windows DLL,
/// generated with `rust-lld` from the header pack's mingw-w64 definition, or
/// `None` when the pack has no definition by that name for the target.
pub fn mingw_import_lib(rust_lld: &Path, target: &Target, name: &str) -> Result<Option<PathBuf>> {
    let (arch, machine) = match target.arch() {
        "x86_64" => ("x86_64", "x64"),
        "aarch64" => ("aarch64", "arm64"),
        "i686" | "i586" => ("i686", "x86"),
        _ => return Ok(None),
    };
    let def = data::part("windows")?
        .join("mingw")
        .join(arch)
        .join(format!("{}.def", name.to_ascii_lowercase()));
    let Ok(text) = fs::read(&def) else {
        return Ok(None);
    };
    let key = format!("mingw/implib/{arch}/{name}-{}", cache::hash(&text));
    let dir = cache::entry(&key, |out| {
        toolchain::run(
            std::process::Command::new(rust_lld)
                .args(["-flavor", "link", "/lib", &format!("/machine:{machine}")])
                .arg(format!("/def:{}", def.display()))
                .arg(format!(
                    "/out:{}",
                    out.join(format!("lib{name}.a")).display()
                )),
        )
    })?;
    Ok(Some(dir))
}

/// The header pack's mingw-w64 headers are newer than the mingw-w64 that
/// built rust-mingw's `libmsvcrt.a`. They declare C99 functions such as
/// `mbrtowc` `dllimport`, so callers reference `__imp_mbrtowc`, but the older
/// library defines those functions statically without an import pointer.
/// Newer mingw-w64 ships such pointers; add them, one archive member each,
/// for every function the libraries define that has none.
fn add_imp_pointers(libs: &[PathBuf]) -> Result<()> {
    use object::write::{Object, Relocation, StandardSection, Symbol, SymbolSection};
    use object::{
        Architecture, BinaryFormat, Endianness, Object as _, ObjectSymbol, RelocationFlags,
        SymbolFlags, SymbolKind, SymbolScope,
    };

    let mut all = Vec::new();
    let mut defined = std::collections::BTreeSet::new();
    let mut arch = None;
    for lib in libs {
        let members = ar::read(lib)?;
        let mut own = std::collections::BTreeSet::new();
        for (_, data) in &members {
            let Ok(obj) = object::File::parse(data.as_slice()) else {
                continue;
            };
            arch.get_or_insert(obj.architecture());
            for s in obj.symbols().filter(|s| s.is_global() && s.is_definition()) {
                own.insert(s.name()?.to_string());
            }
        }
        defined.extend(own.iter().cloned());
        all.push((lib, members, own));
    }
    let arch = arch.context("the mingw libraries have no objects")?;
    let (word, reloc) = match arch {
        Architecture::X86_64 => (8, object::pe::IMAGE_REL_AMD64_ADDR64),
        Architecture::Aarch64 => (8, object::pe::IMAGE_REL_ARM64_ADDR64),
        Architecture::I386 => (4, object::pe::IMAGE_REL_I386_DIR32),
        _ => return Ok(()),
    };
    for (lib, mut members, own) in all {
        let missing = own
            .iter()
            .filter(|s| !s.starts_with("__imp_") && !defined.contains(&format!("__imp_{s}")));
        for name in missing {
            let mut obj = Object::new(BinaryFormat::Coff, arch, Endianness::Little);
            // The names come from the objects already mangled (`_foo` on
            // i386); writing them must not add another underscore.
            obj.set_mangling(object::write::Mangling::None);
            let section = obj.section_id(StandardSection::Data);
            let offset = obj.append_section_data(section, &vec![0; word], word as u64);
            let target = obj.add_symbol(Symbol {
                name: name.as_bytes().to_vec(),
                value: 0,
                size: 0,
                kind: SymbolKind::Text,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Undefined,
                flags: SymbolFlags::None,
            });
            obj.add_symbol(Symbol {
                name: format!("__imp_{name}").into_bytes(),
                value: offset,
                size: word as u64,
                kind: SymbolKind::Data,
                scope: SymbolScope::Linkage,
                weak: false,
                section: SymbolSection::Section(section),
                flags: SymbolFlags::None,
            });
            obj.add_relocation(
                section,
                Relocation {
                    offset,
                    symbol: target,
                    addend: 0,
                    flags: RelocationFlags::Coff { typ: reloc },
                },
            )?;
            members.push((format!("imp_{name}.o"), obj.write()?));
        }
        ar::write(lib, &members, ar::Kind::Gnu)?;
    }
    Ok(())
}

/// Functions newer mingw-w64 headers call that rust-mingw's libraries lack,
/// built on the data exports the old import library does have.
fn add_mingw_compat(tc: &Toolchain, triple: &str, dir: &Path) -> Result<()> {
    // On i386 C symbols get a leading underscore, which LLVM adds unless the
    // name starts with \x01: the import pointer of `_sys_nerr` is
    // `__imp___sys_nerr` there.
    let imp = if triple.starts_with("x86_64") || triple.starts_with("aarch64") {
        "__imp_"
    } else {
        "\\u{1}__imp__"
    };
    let src = r#"#![no_std]
unsafe extern "C" {
    #[link_name = "IMP_sys_nerr"] static SYS_NERR: *mut i32;
    #[link_name = "IMP_sys_errlist"] static SYS_ERRLIST: *mut *mut u8;
}
#[unsafe(no_mangle)] pub extern "C" fn __sys_nerr() -> *mut i32 { unsafe { SYS_NERR } }
#[unsafe(no_mangle)] pub extern "C" fn __sys_errlist() -> *mut *mut u8 { unsafe { SYS_ERRLIST } }
"#
    .replace("IMP", imp);
    let work = dir.join("work");
    fs::create_dir_all(&work)?;
    let obj = tc.compile_obj(triple, &src, &work, "mingw_compat")?;
    let lib = dir.join("libmsvcrt.a");
    let mut members = ar::read(&lib)?;
    members.push(("mingw_compat.o".into(), fs::read(obj)?));
    ar::write(&lib, &members, ar::Kind::Gnu)?;
    fs::remove_dir_all(work)?;
    Ok(())
}

/// rustup's `rsbegin.o` and `rsend.o` for i686-pc-windows-gnu, fixed for
/// rust-lld. i686 unwinds with DWARF tables that `rsbegin.o`'s constructor
/// registers, from `__EH_FRAME_BEGIN__` up to the zero `__EH_FRAME_END__`
/// in `rsend.o`. Two things break that with rust-lld:
///
/// - `rsbegin.o`'s `.ctors.65535` is read-only, mingw-w64's `.ctors` is
///   writable, so lld keeps them in different output sections and the
///   constructor never runs;
/// - lld appends archive members (the standard library's objects) after
///   `rsend.o`, so the terminator comes before std's tables. Renaming its
///   section to `.eh_frame$z` makes lld sort it last.
///
/// Either way panics cannot be caught. The fixed copies go in the sysroot,
/// where the link driver uses them in place of rustup's.
fn patch_i686_rs_objects(tc: &Toolchain, triple: &str, out: &Path) -> Result<()> {
    const MEM_WRITE: u32 = 0x8000_0000;
    let libdir = tc.target_libdir(triple);
    let mut begin = fs::read(libdir.join("rsbegin.o"))?;
    for (hdr, name) in coff_sections(&begin)? {
        if name.starts_with(".ctors") || name.starts_with(".dtors") {
            let flags = u32::from_le_bytes(begin[hdr + 36..hdr + 40].try_into()?);
            begin[hdr + 36..hdr + 40].copy_from_slice(&(flags | MEM_WRITE).to_le_bytes());
        }
    }
    fs::write(out.join("rsbegin.o"), begin)?;

    let mut end = fs::read(libdir.join("rsend.o"))?;
    let (hdr, _) = coff_sections(&end)?
        .into_iter()
        .find(|s| s.1 == ".eh_frame")
        .context("rsend.o has no .eh_frame")?;
    // A name longer than 8 bytes lives in the string table, which ends the
    // file: append it there.
    let (strtab, strsize) = coff_strtab(&end)?;
    if strtab + strsize != end.len() {
        bail!("rsend.o's string table does not end the file");
    }
    end.extend_from_slice(b".eh_frame$z\0");
    let new_size = (end.len() - strtab) as u32;
    end[strtab..strtab + 4].copy_from_slice(&new_size.to_le_bytes());
    let mut field = format!("/{strsize}").into_bytes();
    field.resize(8, 0);
    end[hdr..hdr + 8].copy_from_slice(&field);
    fs::write(out.join("rsend.o"), end)?;
    Ok(())
}

/// The offset and size of a COFF object's string table.
fn coff_strtab(d: &[u8]) -> Result<(usize, usize)> {
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(
            d.get(o..o + 4)
                .context("truncated COFF object")?
                .try_into()?,
        ) as usize)
    };
    let strtab = u32_at(8)? + 18 * u32_at(12)?;
    Ok((strtab, u32_at(strtab)?))
}

/// Each section header's offset and name in a COFF object.
fn coff_sections(d: &[u8]) -> Result<Vec<(usize, String)>> {
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(
            d.get(o..o + 2)
                .context("truncated COFF object")?
                .try_into()?,
        ) as usize)
    };
    let (strtab, _) = coff_strtab(d)?;
    let first = 20 + u16_at(16)?;
    (0..u16_at(2)?)
        .map(|i| {
            let hdr = first + 40 * i;
            let raw = d.get(hdr..hdr + 8).context("truncated COFF object")?;
            let raw = &raw[..raw.iter().position(|&b| b == 0).unwrap_or(8)];
            let name = match raw.strip_prefix(b"/") {
                Some(off) => {
                    let off: usize = std::str::from_utf8(off)?.parse()?;
                    let rest = d.get(strtab + off..).context("bad COFF section name")?;
                    &rest[..rest.iter().position(|&b| b == 0).unwrap_or(rest.len())]
                }
                None => raw,
            };
            Ok((hdr, String::from_utf8_lossy(name).into_owned()))
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;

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
