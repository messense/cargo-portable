use super::{CHANNEL, DevelopmentInput, Package, Platform, pc};
use crate::digest::{hex_sha256 as hash, is_hex_len};
use anyhow::{Context, Result, ensure};
use object::{Architecture, Object, elf};
use ruzstd::decoding::StreamingDecoder;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read, Write},
    path::Path,
};

const LIBRARIES: &str = ".native-libraries";

/// Projectable manifest paths. Keep no per-header index of parent directories.
pub struct ArchiveInputs(BTreeMap<String, ()>);

impl FromIterator<String> for ArchiveInputs {
    fn from_iter<T: IntoIterator<Item = String>>(paths: T) -> Self {
        Self(paths.into_iter().map(|path| (path, ())).collect())
    }
}

impl ArchiveInputs {
    pub fn has_module(&self, name: &str) -> bool {
        pc::module_paths(name).any(|path| self.0.contains_key(&path))
    }

    pub fn provides(&self, input: &DevelopmentInput) -> bool {
        input.lookup(&self.0).is_some()
    }
}

impl DevelopmentInput {
    fn lookup<'a, T>(&self, paths: &'a BTreeMap<String, T>) -> Option<&'a T> {
        match self {
            Self::Library(path) => paths.get(path),
            Self::Include(dir) => {
                let prefix = format!("{dir}/");
                let (path, value) = paths.range(prefix.clone()..).next()?;
                path.starts_with(&prefix).then_some(value)
            }
        }
    }
}

/// Missing inputs grouped by the archive owning each requesting .pc file.
#[derive(Debug)]
pub struct MissingDevelopment(pub BTreeMap<String, BTreeSet<DevelopmentInput>>);

impl std::fmt::Display for MissingDevelopment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "missing native development inputs: {}",
            self.0
                .values()
                .flatten()
                .map(DevelopmentInput::path)
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}
impl std::error::Error for MissingDevelopment {}

impl Platform {
    // Windows conda packages install development inputs under Library/.
    fn project_path(self, path: &str) -> Option<&str> {
        if matches!(self.abi, super::Abi::Msvc) {
            path.strip_prefix("Library/")
        } else {
            Some(path)
        }
    }

    fn check_library(self, path: &str, bytes: &[u8]) -> Result<()> {
        if matches!(self.abi, super::Abi::Msvc) {
            return super::coff::check(bytes, self.machine)
                .with_context(|| format!("invalid MSVC import library {path}"));
        }
        if let super::Abi::Macos(floor) = self.abi {
            return super::macho::check(bytes, self.machine, floor)
                .with_context(|| format!("invalid macOS library {path}"));
        }
        // A linker script can silently redirect the link outside the prefix.
        let file = object::read::elf::ElfFile64::<object::LittleEndian>::parse(bytes)
            .with_context(|| format!("expected an ELF shared library: {path}"))?;
        ensure!(
            file.architecture() == self.machine && file.kind() == object::ObjectKind::Dynamic,
            "expected a {} shared library: {path}",
            self.archspec
        );
        let flags = file.elf_header().e_flags.get(object::LittleEndian);
        match self.machine {
            Architecture::PowerPc64 => ensure!(
                flags & elf::EF_PPC64_ABI == 2,
                "expected PowerPC64 ELFv2: {path}"
            ),
            Architecture::Riscv64 => ensure!(
                flags & (elf::EF_RISCV_FLOAT_ABI | elf::EF_RISCV_RVE)
                    == elf::EF_RISCV_FLOAT_ABI_DOUBLE,
                "expected RISC-V LP64D: {path}"
            ),
            _ => {}
        }
        Ok(())
    }
}

/// Development link names, including those whose headers are visible but
/// whose shared objects were not requested. Covered by the tree receipt.
pub fn libraries(prefix: &Path) -> Result<BTreeSet<String>> {
    Ok(serde_json::from_slice(&fs::read(prefix.join(LIBRARIES))?)?)
}

#[derive(Deserialize)]
struct Paths {
    paths_version: u32,
    paths: Vec<Row>,
}
#[derive(Deserialize)]
struct Row {
    _path: String,
    path_type: String,
    prefix_placeholder: Option<String>,
    file_mode: Option<String>,
}
#[derive(Deserialize)]
struct Identity {
    name: String,
    version: String,
    build: String,
    subdir: String,
}
pub(super) fn safe(p: &str) -> bool {
    p.split('/').all(|s| {
        !s.is_empty()
            && !s.ends_with('.')
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
    })
}
fn link(p: &str, raw: &str) -> Result<String> {
    let mut parts: Vec<_> = p.split('/').collect();
    parts.pop();
    for x in raw.split('/') {
        match x {
            ".." => {
                parts.pop().context("escape")?;
            }
            "." => {}
            _ => {
                ensure!(safe(x));
                parts.push(x)
            }
        }
    }
    Ok(parts.join("/"))
}

#[derive(PartialEq, Eq)]
enum Input {
    Header,
    Module,
    Library,
}

fn input(path: &str, format: super::LibraryFormat) -> Option<Input> {
    if path.starts_with("include/") {
        return Some(Input::Header);
    }
    if pc::module_name(path).is_some() {
        return Some(Input::Module);
    }
    let lib = path.strip_prefix("lib/")?;
    match lib.split_once('/') {
        Some((_, rest)) if rest.starts_with("include/") => Some(Input::Header),
        None if lib.ends_with(format.suffix())
            || (format == super::LibraryFormat::Elf && lib.contains(".so.")) =>
        {
            Some(Input::Library)
        }
        _ => None,
    }
}

fn relocate(bytes: Vec<u8>, row: Row, kind: Input, prefix: &Path) -> Result<Vec<u8>> {
    let Some(mut ph) = row.prefix_placeholder else {
        return Ok(bytes);
    };
    // Libraries are link inputs only. Never patch binary bytes.
    if kind == Input::Library {
        return Ok(bytes);
    }
    ensure!(
        row.file_mode.as_deref() == Some("text") && ph.len() >= 20,
        "unsupported relocation: {}",
        row._path
    );
    let text = String::from_utf8(bytes)?;
    if row._path.starts_with("Library/") {
        // Only Library/ is projected. A second, bare installation prefix
        // would otherwise survive replacement in the published header.
        ensure!(
            text.split(&ph)
                .skip(1)
                .all(|rest| rest.starts_with("/Library")),
            "unsupported Windows prefix relocation: {}",
            row._path
        );
        ph.push_str("/Library");
    }
    ensure!(text.contains(&ph) && !text.contains('\0'));
    if kind == Input::Module {
        return Ok(text.replace(&ph, "${pcfiledir}/../..").into_bytes());
    }
    // Headers can embed the installation directory in C string literals. Use
    // the published path, not the temporary extraction directory.
    let path = prefix.to_str().context("non-UTF-8 native prefix")?;
    #[cfg(windows)]
    let path = path.trim_start_matches(r"\\?\").replace('\\', "/");
    #[cfg(windows)]
    let path = path.as_str();
    ensure!(
        prefix.is_absolute()
            && path.chars().all(|c| {
                if c.is_ascii() {
                    c.is_ascii_alphanumeric() || " _.-+/:~".contains(c)
                } else {
                    !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
                }
            }),
        "unsafe native prefix for header relocation"
    );
    let growth = path.len().saturating_sub(ph.len());
    ensure!(
        text.len()
            .saturating_add(text.matches(&ph).count().saturating_mul(growth))
            < 48 << 20,
        "oversized relocated header"
    );
    Ok(text.replace(&ph, path).into_bytes())
}

/// One source for manifest probes and full projection. Only lock updates need
/// to reuse downloaded archives between passes.
pub struct Archives {
    pub(super) platform: Platform,
    agent: ureq::Agent,
    scratch: Option<tempfile::TempDir>,
}

impl Archives {
    pub fn for_lock(platform: Platform, agent: ureq::Agent) -> Result<Self> {
        Ok(Self {
            platform,
            agent,
            scratch: Some(tempfile::tempdir()?),
        })
    }

    pub(super) fn replay(platform: Platform) -> Result<Self> {
        Ok(Self {
            platform,
            agent: crate::download::http_agent()?,
            scratch: None,
        })
    }

    fn fetch(&self, pin: &Package) -> Result<Vec<u8>> {
        let verify = |blob: &[u8]| -> Result<()> {
            ensure!(
                blob.len() as u64 == pin.size && hash(blob) == pin.sha256,
                "package hash: {}",
                pin.filename
            );
            Ok(())
        };
        let cached = self
            .scratch
            .as_ref()
            .map(|dir| dir.path().join(&pin.sha256));
        if let Some(path) = &cached
            && path.try_exists()?
        {
            let blob = fs::read(path)?;
            verify(&blob)?;
            return Ok(blob);
        }
        let mut blob = Vec::new();
        self.agent
            .get(format!("{CHANNEL}/{}/{}", pin.subdir, pin.filename))
            .call()
            .with_context(|| format!("fetch {}", pin.filename))?
            .into_body()
            .as_reader()
            .take(pin.size + 1)
            .read_to_end(&mut blob)?;
        verify(&blob)?;
        if let Some(path) = cached {
            fs::write(path, &blob)?;
        }
        Ok(blob)
    }

    /// Probe only the authenticated manifest. A selected provider must still
    /// pass the full payload checks in the combined projection.
    pub fn modules(&self, pin: &Package) -> Result<BTreeSet<String>> {
        Ok(self
            .inputs(pin)?
            .0
            .keys()
            .filter_map(|p| pc::module_name(p).map(str::to_owned))
            .collect())
    }

    pub fn inputs(&self, pin: &Package) -> Result<ArchiveInputs> {
        Ok(self
            .open(pin)?
            .rows
            .keys()
            .filter_map(|path| self.platform.project_path(path))
            .filter(|path| input(path, self.platform.format()).is_some())
            .map(str::to_owned)
            .collect())
    }
}

type Zip = zip::ZipArchive<Cursor<Vec<u8>>>;

struct Archive {
    zip: Zip,
    name: String,
    rows: BTreeMap<String, Row>,
}

fn part(
    zip: &mut Zip,
    name: &str,
    mut visit: impl FnMut(String, tar::Entry<'_, &mut dyn Read>) -> Result<()>,
) -> Result<()> {
    let entry = zip.by_name(name)?;
    ensure!(entry.compression() == zip::CompressionMethod::Stored && !entry.encrypted());
    let mut tail = StreamingDecoder::new_with_max_window_size(entry, 16 << 20)?.take(64 << 20);
    // A capped reader can look like a truncated tar entry, even while
    // skipping an unselected file. Check the budget before propagating EOF.
    let result = tar::Archive::new(&mut tail as &mut dyn Read)
        .entries()?
        .try_for_each(|e| {
            let e = e?;
            let p = String::from_utf8(e.path_bytes().into_owned())?;
            // Some conda writers put unlisted licenses in the payload.
            if e.header().entry_type().is_dir() || p.starts_with("info/licenses/") {
                return Ok(());
            }
            ensure!(e.size() < 48 << 20, "{name}: {p} must be under 48 MiB");
            visit(p, e)
        });
    if result.is_ok() {
        std::io::copy(&mut tail, &mut std::io::sink())?;
    }
    ensure!(
        tail.limit() > 0,
        "{name}: unpacked archive stream must be under 64 MiB"
    );
    result?;
    let mut inner = tail.into_inner().into_inner();
    ensure!(inner.read(&mut [0])? == 0, "extra frame");
    Ok(())
}

impl Package {
    pub(super) fn validate(&self) -> Result<()> {
        let file = &self.filename;
        ensure!(
            safe(file)
                && file.ends_with(".conda")
                && is_hex_len(&self.sha256, 64)
                && !file.contains('/'),
            "invalid native package pin: {file}"
        );
        ensure!(
            (1..32 << 20).contains(&self.size),
            "{file}: compressed archive must be under 32 MiB"
        );
        Ok(())
    }
}

impl Archives {
    fn open(&self, pin: &Package) -> Result<Archive> {
        let Package {
            subdir: sub,
            filename: file,
            ..
        } = pin;
        self.platform.check_packages(std::slice::from_ref(pin))?;
        let id = file.strip_suffix(".conda").context("format")?;
        let blob = self.fetch(pin)?;
        let mut zip = zip::ZipArchive::new(Cursor::new(blob))?;
        ensure!(zip.len() == 3 && !zip.has_overlapping_entries()?);
        let meta: serde_json::Value =
            serde_json::from_reader(zip.by_name("metadata.json")?.take(4096))?;
        ensure!(meta["conda_pkg_format_version"] == 2);
        let mut rows = BTreeMap::new();
        let mut identity = None;
        let mut paths = false;
        part(&mut zip, &format!("info-{id}.tar.zst"), |p, e| {
            if p == "info/index.json" {
                let x: Identity = serde_json::from_reader(e)?;
                ensure!(
                    identity.is_none()
                        && x.subdir == *sub
                        && format!("{}-{}-{}", x.name, x.version, x.build) == id,
                    "identity {id}"
                );
                identity = Some(x.name);
            } else if p == "info/paths.json" {
                let x: Paths = serde_json::from_reader(e)?;
                ensure!(!paths && x.paths_version == 1);
                paths = true;
                for r in x.paths {
                    ensure!(rows.insert(r._path.clone(), r).is_none())
                }
            }
            Ok(())
        })?;
        ensure!(paths, "missing paths metadata");
        Ok(Archive {
            zip,
            name: identity.context("missing identity")?,
            rows,
        })
    }

    // Never unpack an archive path directly or create symlinks on disk. Resolve
    // aliases only after verifying all packages and their file manifests.
    pub(super) fn project(
        &self,
        out: &Path,
        prefix: &Path,
        pins: &[Package],
        modules: &[String],
    ) -> Result<()> {
        let mut names = BTreeSet::new();
        // Each projected path belongs to the archive declaring it, even for
        // an alias whose backing file comes from another package.
        let mut tree = BTreeMap::new();
        let mut packages = BTreeSet::new();
        let format = self.platform.format();
        let input = |path: &str| input(path, format);
        let library = |p: &str| {
            if input(p) != Some(Input::Library) {
                return None;
            }
            Some(
                p.strip_prefix("lib/")?
                    .strip_prefix(format.prefix())?
                    .strip_suffix(format.suffix())?
                    .to_owned(),
            )
        };
        for pin in pins {
            let Archive {
                mut zip,
                name,
                mut rows,
            } = self.open(pin)?;
            let file = &pin.filename;
            ensure!(packages.insert(name), "duplicate package: {file}");
            let id = file.strip_suffix(".conda").context("format")?;
            part(&mut zip, &format!("pkg-{id}.tar.zst"), |p, mut e| {
                let ty = e.header().entry_type();
                let row = rows.remove(&p).with_context(|| format!("unlisted {p}"))?;
                let Some(p) = self.platform.project_path(&p) else {
                    return Ok(());
                };
                let Some(kind) = input(p) else { return Ok(()) };
                ensure!(
                    safe(p) && names.insert(p.to_ascii_lowercase()),
                    "bad path {p}"
                );
                let p = p.to_owned();
                if ty.is_symlink() {
                    ensure!(row.path_type == "softlink");
                    let target = link(
                        &p,
                        std::str::from_utf8(&e.link_name_bytes().context("link")?)?,
                    )?;
                    tree.insert(p, (file, Some(target)));
                    return Ok(());
                }
                ensure!(ty.is_file() && row.path_type == "hardlink");
                let mut bytes = Vec::new();
                e.read_to_end(&mut bytes)?;
                let bytes = relocate(bytes, row, kind, prefix)?;
                let path = out.join(&p);
                fs::create_dir_all(path.parent().unwrap())?;
                fs::File::create_new(path)?.write_all(&bytes)?;
                tree.insert(p, (file, None));
                Ok(())
            })?;
            ensure!(rows.is_empty(), "missing paths {file}");
        }
        let resolve = |k: &str| {
            let (mut v, mut entry) = tree.get_key_value(k).context("missing input")?;
            let mut seen = BTreeSet::new();
            while let Some(next) = &entry.1 {
                ensure!(
                    seen.insert(v) && input(next) == input(k),
                    "invalid alias {k} -> {next}"
                );
                (v, entry) = tree
                    .get_key_value(next)
                    .with_context(|| format!("dangling {k} -> {next}"))?;
            }
            Ok((v, entry.0))
        };
        let materialize = |k: &str| -> Result<()> {
            let (v, _) = resolve(k)?;
            if v == k {
                return Ok(());
            }
            let p = out.join(k);
            fs::create_dir_all(p.parent().unwrap())?;
            fs::copy(out.join(v), p)?;
            Ok(())
        };
        for (path, (_, alias)) in &tree {
            if alias.is_some() && input(path) != Some(Input::Library) {
                materialize(path)?;
            }
        }
        let selected = pc::select(out, modules, format)?;
        // Reachable modules (including Requires.private) and public link
        // inputs bring their headers. Runtime dependencies must not shadow
        // the SDK, e.g. libxml2's transitive iconv.h on macOS.
        let mut owners = BTreeSet::new();
        let mut missing = MissingDevelopment(BTreeMap::new());
        let mut includes = BTreeSet::new();
        let mut libraries = BTreeSet::new();
        for (module, inputs) in &selected.modules {
            let &(provider, _) = tree.get(module).context("missing pkg-config provider")?;
            owners.insert(provider);
            for needed in inputs {
                let Some((owner, _)) = needed.lookup(&tree) else {
                    missing
                        .0
                        .entry(provider.clone())
                        .or_default()
                        .insert(needed.clone());
                    continue;
                };
                match needed {
                    DevelopmentInput::Include(dir) => {
                        includes.insert(format!("{dir}/"));
                    }
                    DevelopmentInput::Library(path) => {
                        owners.insert(*owner);
                        libraries.insert(path.clone());
                    }
                }
            }
        }
        if !missing.0.is_empty() {
            return Err(missing.into());
        }
        for path in &libraries {
            materialize(path)?;
            self.platform
                .check_library(path, &fs::read(out.join(path))?)?;
        }
        let mut header_owners = BTreeSet::new();
        for (path, (owner, alias)) in &tree {
            if input(path) == Some(Input::Header)
                && (owners.contains(owner)
                    || includes.iter().any(|dir| path.starts_with(dir.as_str())))
            {
                header_owners.insert(*owner);
            } else if selected.modules.contains_key(path)
                || libraries.contains(path)
                || (alias.is_some() && input(path) == Some(Input::Library))
            {
                // Unselected library aliases were never materialized.
                continue;
            } else {
                fs::remove_file(out.join(path))?;
            }
        }
        // Split packages can put the unversioned alias in a tools archive
        // while its backing library and headers belong to the runtime.
        let reserved: BTreeSet<_> = tree
            .iter()
            .filter_map(|(path, (owner, alias))| {
                let name = library(path)?;
                (header_owners.contains(owner)
                    || libraries.contains(path)
                    || (alias.is_some()
                        && resolve(path).is_ok_and(|(_, backing)| header_owners.contains(backing))))
                .then_some(name)
            })
            .collect();
        fs::write(out.join(LIBRARIES), serde_json::to_vec(&reserved)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};
    use serde_json::json;

    fn source(pin: &Package, blob: &[u8]) -> Result<Archives> {
        let platform = Platform::for_target(&crate::Target::parse("aarch64-unknown-linux-gnu")?)?;
        let archives = Archives::for_lock(platform, ureq::Agent::new_with_defaults())?;
        fs::write(
            archives.scratch.as_ref().unwrap().path().join(&pin.sha256),
            blob,
        )?;
        Ok(archives)
    }

    const PH: &str = "/opt/conda/placeholder";

    fn fixture(alias: &str, library: &[u8]) -> Result<(Package, Vec<u8>)> {
        let module = format!(
            "prefix={PH}\nVersion: 1\nCflags: -I${{prefix}}/lib/demo/include\nLibs: -ldemo -ldl -lpthread\n"
        );
        let header = format!("#define PREFIX \"{PH}\"\n");
        package(
            "demo",
            &[
                ("share/pkgconfig/demo.pc", module.as_bytes()),
                ("lib/demo/include/config.h", header.as_bytes()),
                ("lib/libdemo.so.1", library),
            ],
            &[
                ("share/pkgconfig/alias.pc", alias),
                ("lib/libdemo.so", "libdemo.so.1"),
                ("lib/libunused.so", "missing.so"),
            ],
        )
    }

    fn package(
        name: &str,
        files: &[(&str, &[u8])],
        aliases: &[(&str, &str)],
    ) -> Result<(Package, Vec<u8>)> {
        let mut pkg = tar::Builder::new(Vec::new());
        let mut paths = Vec::new();
        for &(path, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            pkg.append_data(&mut h, path, data)?;
            let mut row = json!({"_path": path, "path_type": "hardlink"});
            if path.ends_with(".pc") || path.ends_with(".h") {
                row["prefix_placeholder"] = json!(PH);
                row["file_mode"] = json!("text");
            }
            paths.push(row);
        }
        for &(path, target) in aliases {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            pkg.append_link(&mut h, path, target)?;
            paths.push(json!({"_path": path, "path_type": "softlink"}));
        }
        let mut info = tar::Builder::new(Vec::new());
        for (path, value) in [
            (
                "info/index.json",
                json!({"name":name,"version":"1","build":"0","subdir":"linux-aarch64"}),
            ),
            ("info/paths.json", json!({"paths_version":1,"paths":paths})),
        ] {
            let mut h = tar::Header::new_gnu();
            let bytes = serde_json::to_vec(&value)?;
            h.set_size(bytes.len() as u64);
            info.append_data(&mut h, path, bytes.as_slice())?;
        }
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("metadata.json", options)?;
        zip.write_all(br#"{"conda_pkg_format_version":2}"#)?;
        for (kind, tar) in [("info", info), ("pkg", pkg)] {
            zip.start_file(format!("{kind}-{name}-1-0.tar.zst"), options)?;
            zip.write_all(&compress_to_vec(
                tar.into_inner()?.as_slice(),
                CompressionLevel::Fastest,
            ))?;
        }
        let blob = zip.finish()?.into_inner();
        let pin = Package {
            subdir: "linux-aarch64".into(),
            filename: format!("{name}-1-0.conda"),
            size: blob.len() as u64,
            sha256: hash(&blob),
        };
        Ok((pin, blob))
    }

    #[test]
    fn shared_missing_inputs_keep_both_requesters_in_either_order() -> Result<()> {
        let pc = format!("Cflags: -I{PH}/lib/base/include\nLibs: -lbase\n");
        let (base, bytes) = package("base", &[("lib/pkgconfig/base.pc", pc.as_bytes())], &[])?;
        let archives = source(&base, &bytes)?;
        let (client, bytes) =
            package("client", &[("lib/pkgconfig/client.pc", pc.as_bytes())], &[])?;
        fs::write(
            archives
                .scratch
                .as_ref()
                .unwrap()
                .path()
                .join(&client.sha256),
            bytes,
        )?;
        let pins = [base, client];
        for names in [["base", "client"], ["client", "base"]] {
            let out = tempfile::tempdir()?;
            let missing = archives
                .project(out.path(), out.path(), &pins, &names.map(String::from))
                .unwrap_err()
                .downcast::<MissingDevelopment>()?;
            for pin in &pins {
                assert_eq!(
                    missing.0[&pin.filename],
                    BTreeSet::from([
                        DevelopmentInput::Library("lib/libbase.so".into()),
                        DevelopmentInput::Include("lib/base/include".into()),
                    ])
                );
            }
        }
        Ok(())
    }

    #[test]
    fn shared_libraries_must_match_the_target_calling_convention() -> Result<()> {
        let mut header = [0; 64];
        header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        header[16..18].copy_from_slice(&elf::ET_DYN.to_le_bytes());
        for (triple, machine, valid, invalid) in [
            (
                "powerpc64le-unknown-linux-gnu",
                elf::EM_PPC64,
                2u32,
                [0u32, 1, 3],
            ),
            (
                "riscv64gc-unknown-linux-gnu.2.39",
                elf::EM_RISCV,
                5,
                [1, 3, 7],
            ),
        ] {
            let platform = Platform::for_target(&crate::Target::parse(triple)?)?;
            header[18..20].copy_from_slice(&machine.to_le_bytes());
            header[48..52].copy_from_slice(&valid.to_le_bytes());
            platform.check_library("libdemo.so", &header)?;
            for flags in invalid {
                header[48..52].copy_from_slice(&flags.to_le_bytes());
                assert!(
                    platform.check_library("libdemo.so", &header).is_err(),
                    "{triple}: {flags}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn projects_public_aliases_and_relocates_after_publish() -> Result<()> {
        // Minimal sectionless ELF64 ET_DYN, EM_AARCH64.
        let mut elf = [0; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16..20].copy_from_slice(&[3, 0, 183, 0]);
        let (pin, blob) = fixture("demo.pc", &elf)?;
        let root = tempfile::tempdir()?;
        let out = root.path().join("staging");
        let prefix = root.path().join("RUNNER~1 José 東京");
        let archives = source(&pin, &blob)?;
        let inputs = archives.inputs(&pin)?;
        assert!(inputs.has_module("demo"));
        assert!(!inputs.has_module("dem"));
        assert!(inputs.provides(&DevelopmentInput::Include("lib/demo/include".into())));
        assert!(!inputs.provides(&DevelopmentInput::Include("lib/demo/inc".into())));
        assert!(inputs.provides(&DevelopmentInput::Library("lib/libdemo.so".into())));
        assert!(!inputs.provides(&DevelopmentInput::Library("lib/libdemo.so.2".into())));
        assert_eq!(
            archives.modules(&pin)?,
            BTreeSet::from(["alias".into(), "demo".into()])
        );
        let (tools, bytes) = package(
            "tools",
            &[],
            &[
                ("lib/libsibling.so", "libsibling.so.1"),
                ("lib/libsibling.so.1", "libdemo.so.1"),
                ("lib/libunrelated.so", "missing.so"),
            ],
        )?;
        fs::write(
            archives
                .scratch
                .as_ref()
                .unwrap()
                .path()
                .join(&tools.sha256),
            bytes,
        )?;
        archives.project(&out, &prefix, &[pin, tools], &["alias".into()])?;
        fs::rename(out, &prefix)?;
        assert_eq!(
            pc::query(
                &prefix,
                &["alias".into(), "--libs".into()],
                archives.platform.format()
            )?
            .output,
            "-ldemo -ldl -lpthread"
        );
        assert_eq!(fs::read(prefix.join("lib/libdemo.so"))?, elf);
        assert_eq!(
            libraries(&prefix)?,
            BTreeSet::from(["demo".into(), "sibling".into(), "unused".into()])
        );
        for path in [
            "lib/libdemo.so.1",
            "lib/libsibling.so",
            "lib/libunused.so",
            "share/pkgconfig/demo.pc",
        ] {
            assert!(!prefix.join(path).exists());
        }
        assert_eq!(
            fs::read_to_string(prefix.join("lib/demo/include/config.h"))?,
            format!(
                "#define PREFIX \"{}\"\n",
                prefix.display().to_string().replace('\\', "/")
            )
        );
        Ok(())
    }

    #[test]
    fn windows_relocation_rejects_partial_replacement() -> Result<()> {
        let ph = "C:/build/placeholder";
        let row = || Row {
            _path: "Library/lib/pkgconfig/demo.pc".into(),
            path_type: "hardlink".into(),
            prefix_placeholder: Some(ph.into()),
            file_mode: Some("text".into()),
        };
        let module = |s: String| relocate(s.into_bytes(), row(), Input::Module, Path::new("."));
        assert_eq!(
            module(format!("prefix={ph}/Library"))?,
            b"prefix=${pcfiledir}/../.."
        );
        assert!(module(format!("prefix={ph}/Library\nother={ph}/bin")).is_err());
        Ok(())
    }

    #[test]
    fn rejects_unsafe_header_prefix_and_tampered_package() -> Result<()> {
        let (pin, mut blob) = fixture("demo.pc", &[])?;
        let out = tempfile::tempdir()?;
        let prefix = out.path().join("bad\"\n#define INJECTED");
        let replay = |data: &[u8]| {
            source(&pin, data)
                .unwrap()
                .project(
                    out.path(),
                    &prefix,
                    std::slice::from_ref(&pin),
                    &["alias".into()],
                )
                .unwrap_err()
        };
        assert!(replay(&blob).to_string().contains("unsafe native prefix"));
        blob[0] ^= 1;
        assert!(replay(&blob).to_string().contains("package hash"));
        Ok(())
    }

    #[test]
    fn rejects_escaping_alias_and_linker_script() -> Result<()> {
        for (alias, message) in [
            ("../../../outside.pc", "escape"),
            ("alias.pc", "invalid alias"),
            ("demo.pc", "expected an ELF"),
        ] {
            let (pin, blob) = fixture(alias, b"INPUT(/tmp/lib.so)")?;
            let out = tempfile::tempdir()?;
            let err = source(&pin, &blob)?
                .project(out.path(), out.path(), &[pin], &["alias".into()])
                .unwrap_err();
            assert!(err.to_string().contains(message), "{err:#}");
        }
        Ok(())
    }
}
