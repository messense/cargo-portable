//! SHA-256 measurements for downloads, cached files and inventory evidence.

use std::fs::File;
use std::path::Path;

use sha2::{Digest, Sha256};

mod stream;
pub use stream::hex_encode;

/// Whether `s` consists of exactly `len` ASCII hexadecimal digits.
pub fn is_hex_len(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Stream a file through SHA-256 without reading the entire payload into memory.
pub fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    stream::hash_reader(File::open(path)?)
}

/// Return the lowercase SHA-256 digest of a file on disk.
pub fn hex_sha256_file(path: &Path) -> std::io::Result<String> {
    hash_file(path).map(|digest| hex_encode(&digest))
}

/// Return the lowercase SHA-256 digest used by release checksums and attestations.
pub fn hex_sha256(data: &[u8]) -> String {
    hex_encode(&Sha256::digest(data))
}
