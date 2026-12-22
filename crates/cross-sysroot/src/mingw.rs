//! MinGW sysroot preparation, import libraries, and COFF object patching.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::{ATOMIC_RT, Target, Toolchain, VERSION, ar, cache, clang, data, download, toolchain};

pub(crate) fn cache_key(tc: &Toolchain, target: &Target) -> String {
    format!(
        "mingw/{}-{}-{VERSION}",
        target.triple,
        crate::rust_version(tc)
    )
}

/// Check whether preparation can use cached or local imports without downloading.
/// Missing sources are errors offline; archive contents are checked at build time.
pub fn imports_available(tc: &Toolchain, target: &Target) -> Result<bool> {
    if cache::root()?.join(cache_key(tc, target)).is_dir() {
        return Ok(true);
    }
    let (libs, crt) = download::mingw_sources(&target.triple)?;
    Ok(libs.is_some() && (target.triple != "i686-pc-windows-gnu" || crt.is_some()))
}

pub(crate) fn build(
    tc: &Toolchain,
    target: &Target,
    out: &Path,
    personality: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    download::mingw_libs(tc, &target.triple, out)?;
    crate::runtime_archive(tc, target, out, "atomic", ATOMIC_RT)?;
    if target.is_gnullvm() {
        personality(out)?;
    }
    if target.triple == "i686-pc-windows-gnu" {
        patch_i686_rs_objects(tc, &target.triple, out)?;
    }
    // gnullvm links the UCRT, which has what this adds to msvcrt.
    if !target.is_gnullvm() {
        add_mingw_compat(tc, &target.triple, out)?;
        // MSYS2 names winpthreads libwinpthread; rust-mingw ships it as libpthread.
        fs::copy(out.join("libpthread.a"), out.join("libwinpthread.a"))?;
    } else if !out.join("libuuid.a").exists() {
        // CMake links every Windows program with -luuid, a static
        // library of COM GUIDs gnullvm's rust-mingw lacks. Code
        // that uses one of them fails to link, naming it.
        ar::write(&out.join("libuuid.a"), &[], ar::Kind::Gnu)?;
    }
    // The pinned LLVM-MinGW archives already supply import pointers. Adding
    // one for the _fpreset wrapper shadows its UCRT import and recurses.
    if target.triple == "i686-pc-windows-gnullvm" {
        return Ok(());
    }
    add_imp_pointers(&[out.join("libmsvcrt.a"), out.join("libmingwex.a")])
}

/// Unlike a DLL import library, libdxguid.a contains data. Instantiate the
/// DirectX GUIDs from the same mingw-w64 headers used to compile the caller.
pub fn mingw_dxguid(clang: &clang::Clang, target: &Target) -> Result<PathBuf> {
    let headers = data::part_for(target, "windows")?;
    let key = format!(
        "mingw/dxguid/{}-{VERSION}-{}-{}",
        target.spec(),
        data::id(&headers, "windows"),
        cache::hash(clang.version()?.as_bytes())
    );
    cache::entry(&key, |out| {
        let src = out.join("dxguid.c");
        let obj = out.join("dxguid.o");
        fs::write(
            &src,
            "\
#define INITGUID
#include <windows.h>
#include <dinput.h>
#include <ddraw.h>
#include <dsound.h>
#include <d3d9.h>
#include <d3d10.h>
#include <d3d11_4.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <dxgidebug.h>
",
        )?;
        toolchain::run(
            clang
                .compile_command(target, false)?
                .arg("-c")
                .arg(&src)
                .arg("-o")
                .arg(&obj),
        )?;
        ar::write(
            &out.join("libdxguid.a"),
            &[("dxguid.o".into(), fs::read(&obj)?)],
            ar::Kind::Gnu,
        )?;
        fs::remove_file(src)?;
        fs::remove_file(obj)?;
        Ok(())
    })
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
    let def = data::part_for(target, "windows")?
        .join("mingw")
        .join(arch)
        .join(format!("{}.def", name.to_ascii_lowercase()));
    let Ok(text) = fs::read(&def) else {
        return Ok(None);
    };
    let key = format!("mingw/implib/{arch}/{name}-{}", cache::hash(&text));
    let dir = cache::entry(&key, |out| {
        toolchain::run(
            toolchain::lld_command(rust_lld)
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

/// Functions newer mingw-w64 headers call that rust-mingw's libraries lack.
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
    let lib = dir.join("libmsvcrt.a");
    let mut members = ar::read(&lib)?;
    for (name, source) in [
        ("mingw_compat", src.as_str()),
        ("mingw_stat", include_str!("rt/mingw_stat.rs")),
    ] {
        let obj = tc.compile_obj(triple, source, &work, name)?;
        members.push((format!("{name}.o"), fs::read(obj)?));
    }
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
