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
    #[cfg(feature = "embedded-clang")]
    {
        println!("cargo:rerun-if-env-changed=CARGO_PORTABLE_CLANG_ARCHIVE");
        let archive = std::env::var_os("CARGO_PORTABLE_CLANG_ARCHIVE")
            .expect("set CARGO_PORTABLE_CLANG_ARCHIVE to the absolute path of clang.tar.xz");
        let path = Path::new(&archive)
            .canonicalize()
            .expect("cannot locate clang archive");
        println!("cargo:rerun-if-changed={}", path.display());
        println!("cargo:rustc-env=CLANG_ARCHIVE={}", path.display());
        let mut h = DefaultHasher::new();
        h.write(&std::fs::read(path).unwrap());
        println!("cargo:rustc-env=CLANG_ARCHIVE_HASH={:016x}", h.finish());
    }
    println!("cargo:rerun-if-changed=src");
    let mut h = DefaultHasher::new();
    hash_dir(Path::new("src"), &mut h);
    println!("cargo:rustc-env=CROSS_SYSROOT_SRC_HASH={:016x}", h.finish());
}
