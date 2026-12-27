//! Content, not installation timestamps, determines the shared wrapper identity.
use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use cross_sysroot::cache;
use sha2::{Digest, Sha256};

type Manifest = HashMap<String, [u8; 32]>;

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
    Ok(tree
        .hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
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
                hash_file(path).with_context(|| path.display().to_string())?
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

pub(crate) fn hash_file(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok(hash.finalize().into());
        }
        hash.update(&buf[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
