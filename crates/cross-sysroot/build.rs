//! Hash the sources that generate cached files, so a change to them makes
//! new cache entries even without a version bump.

use std::hash::{DefaultHasher, Hasher};
use std::path::Path;

#[cfg(feature = "embedded-clang")]
#[path = "src/digest/stream.rs"]
mod digest;

/// `embedded` pairs a directory under `src/rt` with the list of its files
/// for `include!`.
fn hash_dir(dir: &Path, h: &mut DefaultHasher, embedded: &mut [(&str, String)]) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort_by_cached_key(|p| p.to_string_lossy().replace('\\', "/"));
    for p in entries {
        if p.is_dir() {
            // Test modules and their fixtures do not affect generated sysroots.
            if p.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            hash_dir(&p, h, embedded);
        } else {
            if p.file_name().is_some_and(|n| n == "tests.rs") {
                continue;
            }
            for (rt, files) in embedded.iter_mut() {
                if let Ok(name) = p.strip_prefix(Path::new("src/rt").join(rt)) {
                    let name = name.to_str().unwrap().replace('\\', "/");
                    files.push_str(&format!(
                        "({name:?}, include_bytes!({:?})),\n",
                        p.canonicalize().unwrap()
                    ));
                }
            }
            let rel = p
                .strip_prefix("src")
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            h.write(rel.as_bytes());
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
        let bytes = std::fs::read(path).unwrap();
        h.write(&bytes);
        println!("cargo:rustc-env=CLANG_ARCHIVE_HASH={:016x}", h.finish());

        // Pin both loadable files. Earlier bundles only have the driver.
        let (driver, library) = match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
            "windows" => ("bin/clang.exe", "bin/libclang.dll"),
            "macos" => ("bin/clang", "lib/libclang.dylib"),
            _ => ("bin/clang", "lib/libclang.so"),
        };
        let mut tar = tar::Archive::new(lzma_rust2::XzReader::new(bytes.as_slice(), false));
        let mut files = [None, None];
        for entry in tar.entries().unwrap().map(Result::unwrap) {
            let path = entry.path().unwrap();
            let Some((index, name)) = [driver, library]
                .into_iter()
                .enumerate()
                .find(|(_, name)| path == Path::new(name))
            else {
                continue;
            };
            assert!(entry.header().entry_type().is_file() && entry.size() > 0);
            let size = entry.size();
            let hash = digest::hash_reader(entry).unwrap();
            files[index] = Some((name, size, digest::hex_encode(&hash)));
        }
        assert!(files[0].is_some(), "missing embedded Clang executable");
        let files: Vec<_> = files.into_iter().flatten().collect();
        let out = std::env::var_os("OUT_DIR").unwrap();
        std::fs::write(Path::new(&out).join("clang.rs"), format!("&{files:?}")).unwrap();
    }
    println!("cargo:rerun-if-changed=src");
    let mut h = DefaultHasher::new();
    let mut embedded = ["builtins", "profile", "sanitizer"].map(|dir| (dir, String::new()));
    hash_dir(Path::new("src"), &mut h, &mut embedded);
    let out = std::env::var_os("OUT_DIR").unwrap();
    for (rt, files) in embedded {
        std::fs::write(
            Path::new(&out).join(format!("{rt}.rs")),
            format!("&[\n{files}]"),
        )
        .unwrap();
    }
    println!("cargo:rustc-env=CROSS_SYSROOT_SRC_HASH={:016x}", h.finish());
}
