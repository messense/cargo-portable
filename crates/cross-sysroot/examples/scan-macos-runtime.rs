//! Index the exports of a read-only macOS system image. See the crate README.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, write::GzEncoder};
use memmap2::Mmap;
use object::macho::*;
use object::read::Bytes;
use object::read::macho::{
    DyldCache, ExportData, FatArch, MachHeader, MachOFatFile32, MachOFatFile64, Segment,
};
use object::{FileKind, LittleEndian as LE, ReadRef};
use serde::Serialize;

#[derive(Default, Serialize)]
struct Image {
    exports: Vec<String>,
    reexports: Vec<String>,
    forwards: BTreeMap<String, (String, String)>,
}

#[derive(Serialize)]
struct Index {
    version: String,
    build: String,
    arch: String,
    aliases: BTreeMap<String, String>,
    images: BTreeMap<String, Image>,
}

fn image<'a>(
    data: &'a [u8],
    offset: u64,
    cache: Option<&DyldCache<'a, LE>>,
) -> Result<(String, Image)> {
    let header = MachHeader64::<LE>::parse(data, offset)?;
    let mut commands = header.load_commands(LE, data, offset)?;
    let mut id = None;
    let mut deps = Vec::new();
    let mut result = Image::default();
    let mut trie = None;
    let mut linkedit = data;
    while let Some(cmd) = commands.next()? {
        if let Some(lib) = cmd.dylib()? {
            let path = str::from_utf8(cmd.string(LE, lib.dylib.name)?)?;
            if cmd.cmd() == LC_REEXPORT_DYLIB
                || cmd.dylib_use_flags(LE, lib)?.unwrap_or(0) & DYLIB_USE_REEXPORT != 0
            {
                result.reexports.push(path.to_owned());
            }
            deps.push(path);
        } else if cmd.cmd() == LC_ID_DYLIB {
            let lib = cmd.data::<DylibCommand<LE>>()?;
            id = Some(str::from_utf8(cmd.string(LE, lib.dylib.name)?)?.to_owned());
        } else if cmd.cmd() == LC_ID_DYLINKER {
            let linker = cmd.data::<DylinkerCommand<LE>>()?;
            id = Some(str::from_utf8(cmd.string(LE, linker.name)?)?.to_owned());
        } else if cmd.cmd() == LC_DYLD_EXPORTS_TRIE {
            trie = Some(*cmd.data::<LinkeditDataCommand<LE>>()?);
        } else if let Some(info) = cmd.dyld_info()? {
            // Older load commands describe the same trie with a different layout.
            if info.export_size.get(LE) != 0 {
                trie = Some(LinkeditDataCommand {
                    cmd: object::U32::new(LE, LC_DYLD_EXPORTS_TRIE),
                    cmdsize: object::U32::new(LE, 16),
                    dataoff: info.export_off,
                    datasize: info.export_size,
                });
            }
        } else if let Some(cache) = cache
            && let Some((seg, _)) = cmd.segment_64()?
            && seg.name() == SEG_LINKEDIT.as_bytes()
        {
            // In split caches the offsets belong to the file containing __LINKEDIT.
            linkedit = cache
                .data_and_offset_for_address(seg.vmaddr.get(LE))
                .context("unmapped __LINKEDIT")?
                .0;
        }
    }
    let id = id.context("missing Mach-O install name")?;
    if let Some(trie) = trie {
        let bytes = linkedit
            .read_bytes_at(trie.dataoff.get(LE).into(), trie.datasize.get(LE).into())
            .ok()
            .context("truncated exports trie")?;
        // object 0.39 restarts iteration at offset zero for a childless root.
        if bytes.is_empty() || bytes.starts_with(&[0, 0]) {
            return Ok((id, result));
        }
        ensure!(bytes[0] == 0, "unexpected empty-name export");
        for symbol in trie.exports_trie(LE, linkedit)? {
            let symbol = symbol?;
            let name = str::from_utf8(symbol.name())?.to_owned();
            if let ExportData::Reexport {
                dylib_ordinal,
                import_name,
            } = symbol.data()
            {
                let index = dylib_ordinal
                    .checked_sub(1)
                    .context("zero re-export ordinal")?;
                let dep = deps
                    .get(usize::try_from(index)?)
                    .context("invalid re-export ordinal")?;
                let target = if import_name.is_empty() {
                    name.clone()
                } else {
                    str::from_utf8(import_name)?.to_owned()
                };
                result.forwards.insert(name, (dep.to_string(), target));
            } else {
                result.exports.push(name);
            }
        }
    }
    Ok((id, result))
}

// The cache path trie has image indices as terminals, not Mach-O export records.
fn aliases(data: &[u8], paths: &[String]) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    let mut pending = vec![(0, String::new())];
    let mut visited = BTreeSet::new();
    while let Some((offset, path)) = pending.pop() {
        ensure!(visited.insert(offset), "repeated cache path trie node");
        let mut node = Bytes(data.get(offset..).context("invalid path trie offset")?);
        let size = node.read_uleb128().ok().context("invalid terminal size")?;
        if size != 0 {
            let mut terminal = node
                .read_bytes(size.try_into()?)
                .ok()
                .context("truncated terminal")?;
            let index = terminal
                .read_uleb128()
                .ok()
                .context("invalid image index")?;
            let target = paths
                .get(usize::try_from(index)?)
                .context("unknown image index")?;
            if *target != path {
                result.insert(path.clone(), target.clone());
            }
        }
        let count = *node.read::<u8>().ok().context("missing child count")?;
        for _ in 0..count {
            let edge = str::from_utf8(node.read_string().ok().context("invalid path edge")?)?;
            let child = node.read_uleb128().ok().context("invalid child offset")?;
            pending.push((child.try_into()?, format!("{path}{edge}")));
        }
    }
    Ok(result)
}

fn map(path: &Path) -> Result<Mmap> {
    let file = File::open(path).with_context(|| path.display().to_string())?;
    // SAFETY: the input must be an immutable, read-only system image for the scan.
    Ok(unsafe { Mmap::map(&file)? })
}

fn compatible(cpu: u32, subtype: u32, candidate: u32) -> bool {
    let candidate = candidate & !CPU_SUBTYPE_MASK;
    candidate == subtype
        || matches!(
            (cpu, candidate),
            (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL) | (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL)
        )
}

fn fat_slice<'a>(
    data: &'a [u8],
    arches: &[impl FatArch],
    cpu: u32,
    subtype: u32,
) -> Result<Option<&'a [u8]>> {
    arches
        .iter()
        .filter(|a| a.cputype() == cpu && compatible(cpu, subtype, a.cpusubtype()))
        .max_by_key(|a| a.cpusubtype() & !CPU_SUBTYPE_MASK == subtype)
        .map(|a| a.data(data))
        .transpose()
        .map_err(Into::into)
}

impl Index {
    fn framework_aliases(&mut self, root: &Path) -> Result<()> {
        // The binary may exist only in the cache. Resolve the bundle directory
        // instead, then append the suffix of each known image under it.
        let mut pending = vec![root.join("System/Library/Frameworks")];
        let mut found = BTreeMap::new();
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let kind = entry.file_type()?;
                let bundle = path.extension().is_some_and(|ext| ext == "framework");
                if kind.is_dir()
                    && (bundle
                        || dir.ends_with("Versions")
                        || path.ends_with("Versions")
                        || path.ends_with("Frameworks"))
                {
                    pending.push(path);
                    continue;
                }
                if !bundle || !kind.is_symlink() {
                    continue;
                }
                let link = fs::read_link(&path)?;
                let target = match link.strip_prefix("/") {
                    Ok(relative) => root.join(relative),
                    Err(_) => dir.join(link),
                };
                let Ok(real) = target.canonicalize() else {
                    continue;
                };
                let Ok(relative) = real.strip_prefix(root) else {
                    continue;
                };
                let prefix = Path::new("/").join(relative);
                let alias = Path::new("/").join(path.strip_prefix(root)?);
                for (name, id) in self.images.keys().map(|k| (k, k)).chain(&self.aliases) {
                    let Ok(suffix) = Path::new(name).strip_prefix(&prefix) else {
                        continue;
                    };
                    let key = alias.join(suffix).to_string_lossy().into_owned();
                    if !self.images.contains_key(&key) && !self.aliases.contains_key(&key) {
                        found.insert(key, id.clone());
                    }
                }
            }
        }
        self.aliases.extend(found);
        Ok(())
    }

    fn standalone(&mut self, root: &Path) -> Result<()> {
        let (cpu, subtype) = match self.arch.as_str() {
            "arm64e" => (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64E),
            "arm64" => (CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL),
            "x86_64" => (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL),
            "x86_64h" => (CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_H),
            arch => bail!("unsupported cache architecture {arch}"),
        };
        for dir in fs::read_dir(root.join("System/Library/Frameworks"))? {
            let dir = dir?.path();
            if dir.extension().is_none_or(|ext| ext != "framework") {
                continue;
            }
            let path = dir.join(dir.file_stem().unwrap());
            if !path.try_exists()? {
                continue;
            }
            let real = path.canonicalize()?;
            ensure!(
                real.starts_with(root),
                "framework outside system image: {}",
                path.display()
            );
            let data = map(&real)?;
            let slice = match FileKind::parse(&*data)? {
                FileKind::MachOFat32 => {
                    fat_slice(&data, MachOFatFile32::parse(&*data)?.arches(), cpu, subtype)?
                }
                FileKind::MachOFat64 => {
                    fat_slice(&data, MachOFatFile64::parse(&*data)?.arches(), cpu, subtype)?
                }
                FileKind::MachO64 => Some(&*data),
                _ => continue,
            };
            let Some(slice) = slice else { continue };
            let header = MachHeader64::<LE>::parse(slice, 0)?;
            if header.cputype(LE) != cpu || !compatible(cpu, subtype, header.cpusubtype(LE)) {
                continue;
            }
            let (id, image) = image(slice, 0, None).with_context(|| path.display().to_string())?;
            self.images.entry(id).or_insert(image);
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [root, path, version, build] = args.as_slice() else {
        bail!("usage: scan-macos-runtime ROOT CACHE VERSION BUILD > index.json.gz")
    };
    let data = map(Path::new(path))?;
    let header = DyldCacheHeader::<LE>::parse(&*data)?;
    let parts = DyldCache::<LE>::subcache_suffixes(&data)?
        .into_iter()
        .map(|s| map(Path::new(&format!("{path}{s}"))))
        .collect::<Result<Vec<_>>>()?;
    let slices: Vec<&[u8]> = parts.iter().map(|p| &**p).collect();
    let cache = DyldCache::<LE>::parse(&data, &slices)?;
    let arch = str::from_utf8(&header.magic[7..])?
        .trim_end_matches('\0')
        .trim()
        .to_owned();
    let mut index = Index {
        version: version.clone(),
        build: build.clone(),
        arch,
        aliases: BTreeMap::new(),
        images: BTreeMap::new(),
    };
    let mut paths = Vec::new();
    for entry in cache.images() {
        let path = entry.path()?;
        let (file, offset) = entry.image_data_and_offset()?;
        let (id, image) = image(file, offset, Some(&cache)).with_context(|| path.to_owned())?;
        paths.push(id.clone());
        if path != id {
            index.aliases.insert(path.to_owned(), id.clone());
        }
        index.images.insert(id, image);
    }
    ensure!(!paths.is_empty(), "empty dyld cache");
    let size = header.dylibs_trie_size.get(LE);
    if size != 0 {
        let (file, offset) = cache
            .data_and_offset_for_address(header.dylibs_trie_addr.get(LE))
            .context("unmapped path trie")?;
        let end = offset.checked_add(size).context("invalid path trie size")?;
        let trie = file
            .get(usize::try_from(offset)?..usize::try_from(end)?)
            .context("truncated path trie")?;
        index.aliases.extend(aliases(trie, &paths)?);
    }
    let root = Path::new(root).canonicalize()?;
    index.standalone(&root)?;
    index.framework_aliases(&root)?;
    eprintln!(
        "macOS {version} ({build}) {}: {} cached, {} total images",
        index.arch,
        paths.len(),
        index.images.len()
    );
    let mut output = GzEncoder::new(BufWriter::new(io::stdout().lock()), Compression::fast());
    serde_json::to_writer(&mut output, &index)?;
    output.finish()?.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn framework_links_resolve_cache_only_binaries() -> Result<()> {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!("macos-aliases-{}", std::process::id()));
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let base = root.join("System/Library/Frameworks");
        let nested = base.join("Parent.framework/Versions/A/Frameworks");
        fs::create_dir_all(&nested)?;
        fs::create_dir(base.join("Audio.framework"))?;
        symlink(
            "../../../../Audio.framework",
            nested.join("Audio.framework"),
        )?;
        symlink(
            "/System/Library/Frameworks/Audio.framework",
            base.join("Old.framework"),
        )?;
        symlink("Cycle.framework", base.join("Cycle.framework"))?;
        let id = "/System/Library/Frameworks/Audio.framework/Versions/A/Audio";
        let old = "/System/Library/Frameworks/Old.framework/Versions/A/Audio";
        let mut index = Index {
            version: "11.0".into(),
            build: "test".into(),
            arch: "arm64e".into(),
            images: BTreeMap::from([(id.into(), Image::default())]),
            aliases: BTreeMap::from([
                (old.into(), "/cache-wins".into()),
                (
                    "/System/Library/Frameworks/Audio.framework/Audio".into(),
                    id.into(),
                ),
            ]),
        };
        index.framework_aliases(&root)?;
        fs::remove_dir_all(&root)?;
        assert_eq!(index.aliases[old], "/cache-wins");
        assert_eq!(
            index.aliases["/System/Library/Frameworks/Old.framework/Audio"],
            id
        );
        assert_eq!(
            index.aliases["/System/Library/Frameworks/Parent.framework/Versions/A/Frameworks/Audio.framework/Versions/A/Audio"],
            id
        );
        Ok(())
    }

    #[test]
    fn cache_paths_use_image_ordinals() {
        let paths = ["/First".to_owned(), "/Second".to_owned()];
        let trie = b"\0\x01/A\0\x06\x01\x01\0";
        assert_eq!(aliases(trie, &paths).unwrap()["/A"], "/Second");
        assert!(aliases(trie, &paths[..1]).is_err());
        assert!(aliases(b"\0\x01/A\0\0", &paths).is_err());
    }

    #[test]
    fn thin_dylib_exports_and_empty_root() {
        // LC_ID_DYLIB followed by LC_DYLD_EXPORTS_TRIE, with one regular export.
        let mut data = [
            MH_MAGIC_64,
            CPU_TYPE_X86_64,
            3,
            MH_DYLIB,
            2,
            48,
            0,
            0,
            LC_ID_DYLIB,
            32,
            24,
            0,
            0,
            0,
            0,
            0,
            LC_DYLD_EXPORTS_TRIE,
            16,
            80,
            10,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
        data[56..60].copy_from_slice(b"/Lib");
        data.extend_from_slice(b"\0\x01_f\0\x06\x02\0\x01\0");
        let (id, lib) = image(&data, 0, None).unwrap();
        assert_eq!(id, "/Lib");
        assert_eq!(lib.exports, ["_f"]);
        data[80..].fill(0);
        assert!(image(&data, 0, None).unwrap().1.exports.is_empty());
    }
}
