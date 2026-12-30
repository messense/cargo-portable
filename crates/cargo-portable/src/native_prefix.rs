//! Content, not installation timestamps, determines the shared wrapper identity.
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::{cache, native::LibraryFormat};
use sha2::{Digest, Sha256};

type Manifest = HashMap<String, [u8; 32]>;

pub(crate) fn lib_dirs(prefix: Option<&Path>) -> impl Iterator<Item = PathBuf> {
    prefix
        .into_iter()
        .flat_map(|p| [p.join("lib"), p.join("lib64")])
}

pub(crate) fn link_search_flags(prefix: Option<&Path>) -> impl Iterator<Item = String> {
    lib_dirs(prefix)
        .filter(|p| p.is_dir())
        .map(|p| format!("-L{}", p.display()))
}

/// The driver and linker inject these flags after wrapper argument inspection.
pub(crate) fn reject_msvc_flags(names: [&str; 2]) -> Result<()> {
    for name in names {
        anyhow::ensure!(
            std::env::var_os(name).is_none_or(|value| value.is_empty()),
            "unset {name} for locked MSVC links; pass flags explicitly instead"
        );
    }
    Ok(())
}

/// Both the translated cc link plan and rustc's expanded response file use
/// link.exe syntax. Do not reinterpret -libpath as a GNU -l request.
pub(crate) fn check_msvc_link(prefix: &Path, args: &[String]) -> Result<()> {
    reject_msvc_flags(crate::env_vars::MSVC_LINK_FLAGS)?;
    // lld-link uses Windows separators even on Unix hosts.
    let lib = std::env::var_os(crate::env_vars::LIB).unwrap_or_default();
    let lib = lib.to_str().context("non-UTF-8 MSVC LIB search path")?;
    let mut dirs: Vec<_> = lib
        .split(';')
        .filter(|s| !s.is_empty())
        .map(Path::new)
        .collect();
    let mut files = Vec::new();
    for arg in args {
        anyhow::ensure!(
            !arg.starts_with('@'),
            "unexpanded response file {arg} in locked MSVC link; flatten nested response files"
        );
        if let Some((flag, value)) = arg.strip_prefix(['/', '-']).and_then(|s| s.split_once(':'))
            && flag.bytes().all(|b| b.is_ascii_alphabetic())
        {
            match flag.to_ascii_lowercase().as_str() {
                "libpath" => dirs.push(Path::new(value)),
                "defaultlib" if Path::new(value).extension().is_none() => {
                    files.push(format!("{value}.lib"))
                }
                "defaultlib" | "wholearchive" => files.push(value.to_owned()),
                _ => (), // /OUT and /IMPLIB name outputs, not providers.
            }
        } else if arg.to_ascii_lowercase().ends_with(".lib") {
            files.push(arg.clone());
        }
    }
    let inputs: Vec<_> = files.iter().map(Path::new).collect();
    let libraries: Vec<_> = inputs
        .iter()
        .filter_map(|p| p.file_name()?.to_str())
        .collect();
    check_inputs(prefix, LibraryFormat::Coff, &dirs, &libraries, &inputs)
}

pub(crate) fn check_elf_link(prefix: &Path, args: &[String]) -> Result<()> {
    let mut dirs = Vec::new();
    let libraries: Vec<_> = crate::link::requested_libraries(args).collect();
    let mut inputs = Vec::new();
    for (arg, value) in crate::link::options(args) {
        let dir = match arg {
            "-L" | "--library-path" => value,
            _ => arg
                .strip_prefix("-L")
                .or_else(|| arg.strip_prefix("--library-path=")),
        };
        if let Some(dir) = dir {
            dirs.push(Path::new(dir));
        } else if !arg.starts_with('-') {
            inputs.push(Path::new(arg));
        }
    }
    check_inputs(prefix, LibraryFormat::Elf, &dirs, &libraries, &inputs)
}

/// ld64 reports opened inputs (0x10) separately from failed lookups (0x11).
/// This includes implicit library requests embedded in object files.
pub(crate) fn check_darwin_link(prefix: &Path, records: &[u8]) -> Result<()> {
    let reserved = cross_sysroot::native::libraries(prefix)?;
    'inputs: for record in records.split(|&b| b == 0) {
        let Some(bytes) = record.strip_prefix(&[0x10]) else {
            continue;
        };
        let path = Path::new(std::str::from_utf8(bytes)?);
        let Some((mut name, "dylib" | "tbd" | "a")) = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("lib"))
            .and_then(|s| s.rsplit_once('.'))
        else {
            continue;
        };
        // A versioned backing file may have been pruned after copying its
        // public alias. Prefer an exact projected name, then the ABI family.
        let mut omitted = None;
        loop {
            if reserved.contains(name) {
                let locked = prefix.join("lib").join(format!("lib{name}.dylib"));
                if locked.try_exists()? {
                    anyhow::ensure!(
                        path.canonicalize()? == locked.canonicalize()?,
                        "{} conflicts with locked {}; link with -l{name}",
                        path.display(),
                        locked.display()
                    );
                    continue 'inputs;
                }
                omitted = Some(name);
            }
            let Some((base, version)) = name.rsplit_once('.') else {
                break;
            };
            if version.is_empty() || !version.bytes().all(|c| c.is_ascii_digit()) {
                break;
            }
            name = base;
        }
        if let Some(lib) = omitted {
            anyhow::bail!(
                "{} conflicts with excluded lib{lib}.dylib; declare its pkg-config module and rerun `cargo portable native lock`",
                path.display()
            );
        }
    }
    Ok(())
}

/// Diagnose ordinary search conflicts, including losing directories: a build
/// script may already have taken headers from the other installation.
fn check_inputs(
    prefix: &Path,
    format: LibraryFormat,
    dirs: &[&Path],
    libraries: &[&str],
    inputs: &[&Path],
) -> Result<()> {
    for lib in cross_sysroot::native::libraries(prefix)? {
        let name = format.filename(&lib);
        let archive = format!("lib{lib}.a");
        let versioned = format!("{name}.");
        let matches = |path: &Path| {
            path.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|file| match format {
                    LibraryFormat::Coff => file.eq_ignore_ascii_case(&name),
                    LibraryFormat::Elf => {
                        file == archive || file == name || file.starts_with(&versioned)
                    }
                    LibraryFormat::MachO => unreachable!("Darwin uses linker dependency records"),
                })
        };
        let mut requests = libraries
            .iter()
            .copied()
            .filter(|s| {
                (format == LibraryFormat::Coff && s.eq_ignore_ascii_case(&name))
                    || *s == lib
                    || s.strip_prefix(':')
                        .is_some_and(|file| matches(Path::new(file)))
            })
            .peekable();
        let mut direct = inputs.iter().filter(|path| matches(path)).peekable();
        if requests.peek().is_none() && direct.peek().is_none() {
            continue;
        }
        let locked = prefix.join("lib").join(&name);
        anyhow::ensure!(
            locked.try_exists()?,
            "{name} was excluded from the locked prefix but its package supplies headers; declare its pkg-config module and rerun `cargo portable native lock`"
        );
        let expected = locked.canonicalize()?;
        let check = |candidate: &Path, flag: &Path| -> Result<()> {
            if candidate.is_file() && candidate.canonicalize()? != expected {
                anyhow::bail!(
                    "{} conflicts with locked {}; remove {}",
                    candidate.display(),
                    locked.display(),
                    flag.display()
                );
            }
            Ok(())
        };
        for library in requests {
            for dir in dirs {
                if let Some(file) = library.strip_prefix(':') {
                    check(&dir.join(file), dir)?;
                } else {
                    check(&dir.join(&name), dir)?;
                    if format != LibraryFormat::Coff {
                        check(&dir.join(&archive), dir)?;
                    } else if library.eq_ignore_ascii_case(&name) && library != name {
                        check(&dir.join(library), dir)?;
                    }
                }
            }
        }
        for path in direct {
            check(path, path)?;
        }
    }
    Ok(())
}

pub(super) fn fingerprint(prefix: &Path) -> Result<String> {
    let manifest = cache::root().ok().map(|root| {
        root.join("native-prefix-v1")
            .join(cache::hash(prefix.as_os_str().as_encoded_bytes()))
    });
    scan(prefix, manifest.as_deref())
        .with_context(|| format!("cannot fingerprint --native-prefix {}", prefix.display()))
}

fn scan(prefix: &Path, manifest: Option<&Path>) -> Result<String> {
    let mut tree = Tree::default();
    if let Some(mut file) = manifest.and_then(|p| File::open(p).ok()) {
        let mut bytes = Vec::new();
        if let Ok(meta) = file.metadata()
            && file.read_to_end(&mut bytes).is_ok()
            && let Ok(entries) = serde_json::from_slice(&bytes)
        {
            tree.previous = entries;
            tree.published = Some(meta);
        }
    }
    for dir in ["include", "lib", "lib64", "share/pkgconfig", "share/cmake"] {
        tree.visit(&prefix.join(dir))?;
    }
    tree.visit_packages(&prefix.join("share"))?;
    if let Some(path) = manifest
        && (tree.refresh || tree.current.len() != tree.previous.len())
    {
        // Concurrent scans may publish in either order. Every hit is validated
        // against the live file, so a lost update costs only another read.
        let _ = publish(path, &tree.current);
    }
    Ok(cross_sysroot::data::hex_encode(&tree.hash.finalize()))
}

fn publish(path: &Path, entries: &Manifest) -> io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(entries)?)?;
    tmp.persist(path)?;
    Ok(())
}

#[derive(Default)]
struct Tree {
    previous: Manifest,
    published: Option<Metadata>,
    refresh: bool,
    current: Manifest,
    hash: Sha256,
    directories: HashMap<PathBuf, u64>,
    #[cfg(test)]
    visits: usize,
}

impl Tree {
    // find_package also searches share/<name>*/ and its cmake/ or CMake/
    // subdirectory. Do not make arbitrary share data part of the build key.
    fn visit_packages(&mut self, share: &Path) -> Result<()> {
        if !share.try_exists()? {
            return Ok(());
        }
        for package in children(share)? {
            let path = package.path();
            if matches!(package.file_name().to_str(), Some("pkgconfig" | "cmake")) {
                continue;
            }
            for dir in [&path, &path.join("cmake"), &path.join("CMake")] {
                if !dir.is_dir() {
                    continue;
                }
                let mut inputs = children(dir)?
                    .into_iter()
                    .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "cmake"))
                    .peekable();
                if inputs.peek().is_none() {
                    continue;
                }
                self.hash_name(&path);
                if package.file_type()?.is_symlink() {
                    self.hash_link(&path)?;
                }
                if dir != &path {
                    self.hash_name(dir);
                    if dir.symlink_metadata()?.is_symlink() {
                        self.hash_link(dir)?;
                    }
                }
                self.hash.update(b"d");
                for input in inputs {
                    self.visit(&input.path())?;
                }
                self.hash.update([0]);
            }
        }
        Ok(())
    }

    fn hash_name(&mut self, path: &Path) {
        self.hash
            .update(path.file_name().unwrap().as_encoded_bytes());
        self.hash.update([0]);
    }

    fn hash_link(&mut self, path: &Path) -> Result<()> {
        self.hash.update(b"l");
        self.hash
            .update(fs::read_link(path)?.as_os_str().as_encoded_bytes());
        self.hash.update([0]);
        Ok(())
    }

    fn visit(&mut self, path: &Path) -> Result<()> {
        #[cfg(test)]
        {
            self.visits += 1;
        }
        self.hash_name(path);
        let meta = match path.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.hash.update(b"-");
                return Ok(());
            }
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        let meta = if meta.is_symlink() {
            self.hash_link(path)?;
            match path.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.hash.update(b"-");
                    return Ok(());
                }
                Err(e) => return Err(e).with_context(|| path.display().to_string()),
            }
        } else {
            meta
        };
        if meta.is_dir() {
            let real = path.canonicalize()?;
            // Sorted traversal gives each directory a stable first-visit number.
            // Encode aliases and cycles as references, never absolute paths.
            if let Some(index) = self.directories.get(&real) {
                self.hash.update(b"r");
                self.hash.update(index.to_le_bytes());
                return Ok(());
            }
            self.directories
                .insert(real.clone(), self.directories.len() as u64);
            self.hash.update(b"d");
            for child in children(&real)? {
                self.visit(&child.path())?;
            }
            self.hash.update([0]);
        } else if meta.is_file() {
            let id = identity(&meta);
            let digest = if let Some(key) = &id
                && let Some(digest) = self.previous.get(key)
                && self.published.as_ref().is_some_and(|p| predates(&meta, p))
            {
                *digest
            } else {
                self.refresh |= id.is_some();
                cross_sysroot::data::hash_file(path).with_context(|| path.display().to_string())?
            };
            self.hash.update(b"f");
            self.hash.update(digest);
            if let Some(id) = id {
                self.current.insert(id, digest);
            }
        } else {
            self.hash.update(b"other");
        }
        Ok(())
    }
}

fn children(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    let mut entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by_cached_key(|child| child.file_name());
    Ok(entries)
}

// Multiple edits can share a filesystem clock tick, even with nanosecond
// fields. Rehash files from the manifest's own tick and refresh the manifest.
#[cfg(unix)]
fn predates(file: &Metadata, manifest: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (file.ctime(), file.ctime_nsec()) < (manifest.mtime(), manifest.mtime_nsec())
}

#[cfg(not(unix))]
fn predates(_: &Metadata, _: &Metadata) -> bool {
    false
}

// Size and mtime alone miss same-size replacements and restored timestamps.
#[cfg(unix)]
fn identity(m: &Metadata) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    if m.ino() == 0 || m.ctime_nsec() == 0 {
        return None;
    }
    Some(format!(
        "{}:{}:{}:{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec()
    ))
}

#[cfg(not(unix))]
fn identity(_: &Metadata) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_links_allow_unrelated_inputs_but_reject_losing_providers() -> Result<()> {
        use super::check_elf_link as check_link;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let lib = root.join("lib");
        let other = root.join("other build");
        fs::create_dir(&lib)?;
        fs::create_dir(&other)?;
        fs::write(root.join(".native-libraries"), r#"["ssl","crypto"]"#)?;
        for arg in ["-lcrypto", "-Wl,-l:libcrypto.so.3", "other/libcrypto.a"] {
            assert!(
                check_link(root, &[arg.into()])
                    .unwrap_err()
                    .to_string()
                    .contains("pkg-config")
            );
        }
        fs::write(lib.join("libssl.so"), [])?;
        fs::write(other.join("liblocal.so"), [])?;
        let args = [
            format!("-L{}", lib.display()),
            "--library-path".into(),
            other.display().to_string(),
            "-lssl".into(),
            "-llocal".into(),
        ];
        check_link(root, &args)?;
        let versioned = other.join("libssl.so.3").display().to_string();
        fs::write(&versioned, [])?;
        check_link(root, &["-o".into(), versioned.clone()])?;
        assert!(check_link(root, &[versioned]).is_err());
        check_link(root, &args)?;
        let mut exact = args.to_vec();
        exact.push("-l:libssl.so.3".into());
        assert!(check_link(root, &exact).is_err());
        for name in ["libssl.a", "libssl.so"] {
            let path = other.join(name);
            fs::write(&path, [])?;
            check_link(
                root,
                &[
                    args[0].clone(),
                    args[1].clone(),
                    args[2].clone(),
                    "-llocal".into(),
                ],
            )?;
            assert!(
                check_link(
                    root,
                    &[args[1].clone(), args[2].clone(), "-Wl,-lssl".into()]
                )
                .is_err()
            );
            assert!(
                check_link(root, &args)
                    .unwrap_err()
                    .to_string()
                    .contains(name)
            );
            fs::remove_file(path)?;
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(lib.join("libssl.so"), other.join("libssl.so"))?;
            check_link(root, &args)?;
        }
        Ok(())
    }

    #[test]
    fn msvc_checks_requested_imports_but_ignores_outputs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir(root.join("lib"))?;
        fs::write(root.join(".native-libraries"), r#"["libssl","libcrypto"]"#)?;
        fs::write(root.join("lib/libssl.lib"), [])?;
        let other = root.join("libssl.lib");
        fs::write(&other, [])?;
        let check = |args: &[String]| check_msvc_link(root, args);
        let dir = format!("-LIBPATH:{}", root.display());
        check(&[
            dir.clone(),
            format!("/IMPLIB:{}", other.display()),
            "kernel32.lib".into(),
        ])?;
        for arg in [
            "LIBSSL.LIB",
            "/defaultlib:libssl",
            "-wholearchive:libssl.lib",
        ] {
            assert!(check(&[dir.clone(), arg.into()]).is_err());
        }
        let default = format!("/DEFAULTLIB:{}", root.join("libssl").display());
        assert!(
            check(&[default])
                .unwrap_err()
                .to_string()
                .contains("conflicts")
        );
        assert!(
            check(&["@inner.rsp".into()])
                .unwrap_err()
                .to_string()
                .contains("nested response")
        );
        assert!(check(&[other.display().to_string()]).is_err());
        assert!(check(&["libcrypto.lib".into()]).is_err());
        check(&["libssl.lib".into()])
    }

    #[test]
    fn darwin_checks_only_opened_providers_and_numeric_aliases() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        fs::create_dir(root.join("lib"))?;
        fs::write(root.join(".native-libraries"), r#"["ssl","ssl.3","z"]"#)?;
        let locked = root.join("lib/libssl.dylib");
        fs::write(&locked, [])?;
        check_darwin_link(
            root,
            format!(
                "\x10{}\0\x11libssl.tbd\0\x10libssl.extra.dylib\0\x40libz.dylib\0",
                locked.display()
            )
            .as_bytes(),
        )?;
        for file in ["libssl.3.dylib", "libssl.3.1.tbd", "libssl.a", "libz.1.tbd"] {
            let other = root.join(file);
            fs::write(&other, [])?;
            let err = check_darwin_link(root, format!("\x10{}\0", other.display()).as_bytes())
                .unwrap_err();
            assert!(
                err.to_string().contains(if file.starts_with("libssl") {
                    "conflicts with locked"
                } else {
                    "excluded"
                }),
                "{err}"
            );
        }
        Ok(())
    }

    #[test]
    fn cache_is_optional_and_concurrent_scans_agree() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let cache = root.join("manifest");
        fs::create_dir_all(root.join("share/pkgconfig"))?;
        let pc = root.join("share/pkgconfig/test.pc");
        fs::write(&pc, "Version: 1")?;
        let expected = scan(root, None)?;
        fs::write(&cache, "truncated")?;
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| assert_eq!(scan(root, Some(&cache)).unwrap(), expected));
            }
        });
        if identity(&pc.metadata()?).is_some() {
            let entries: Manifest = serde_json::from_slice(&fs::read(&cache)?)?;
            assert_eq!(entries.len(), 1);
        }
        fs::remove_file(&cache)?;
        assert_eq!(scan(root, Some(&cache))?, expected);
        assert_eq!(scan(root, Some(&pc.join("unwritable")))?, expected);
        let modified = pc.metadata()?.modified()?;
        fs::write(&pc, "Version: 2")?;
        File::options()
            .write(true)
            .open(&pc)?
            .set_modified(modified)?;
        assert_ne!(scan(root, Some(&cache))?, expected);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn shared_directories_expand_once_but_each_link_matters() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let levels = 12;
        for i in 0..=levels {
            let dir = root.join(i.to_string());
            fs::create_dir(&dir)?;
            if i < levels {
                for alias in ["a", "b"] {
                    symlink(format!("../{}", i + 1), dir.join(alias))?;
                }
            }
        }
        let leaf = root.join(levels.to_string()).join("probe.h");
        fs::write(&leaf, "1")?;
        let fingerprint = || -> Result<_> {
            let mut tree = Tree::default();
            tree.visit(&root.join("0"))?;
            assert_eq!(tree.visits, 1 + 2 * levels + 1);
            Ok(tree.hash.finalize())
        };
        let first = fingerprint()?;
        assert_eq!(fingerprint()?, first);
        fs::remove_file(root.join("0/b"))?;
        symlink("1", root.join("redirect"))?;
        symlink("../redirect", root.join("0/b"))?;
        let second = fingerprint()?;
        assert_ne!(first, second);
        // Same link text, different destination already visited through 0/a.
        fs::remove_file(root.join("redirect"))?;
        symlink("2", root.join("redirect"))?;
        let third = fingerprint()?;
        assert_ne!(second, third);
        fs::write(leaf, "2")?;
        assert_ne!(fingerprint()?, third);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn tracks_link_text_and_external_contents_without_recursing_forever() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let link = root.join("include");
        symlink("external", &link)?;
        let dangling = scan(root, None)?;
        fs::create_dir(root.join("external"))?;
        symlink(".", link.join("loop"))?;
        fs::write(link.join("probe.h"), "1")?;
        let first = scan(root, None)?;
        assert_ne!(first, dangling);
        fs::remove_file(&link)?;
        symlink("./external", &link)?;
        let second = scan(root, None)?;
        assert_ne!(first, second);
        fs::write(link.join("probe.h"), "2")?;
        assert_ne!(scan(root, None)?, second);
        Ok(())
    }
}
