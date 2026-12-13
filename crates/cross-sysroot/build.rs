//! Hash the sources that generate cached files, so a change to them makes
//! new cache entries even without a version bump.

use std::hash::{DefaultHasher, Hasher};
use std::path::Path;

fn hash_dir(dir: &Path, h: &mut DefaultHasher) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            hash_dir(&p, h);
        } else {
            h.write(p.strip_prefix("src").unwrap().to_string_lossy().as_bytes());
            h.write(&std::fs::read(&p).unwrap());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=src");
    let mut h = DefaultHasher::new();
    hash_dir(Path::new("src"), &mut h);
    println!("cargo:rustc-env=CROSS_SYSROOT_SRC_HASH={:016x}", h.finish());
}
