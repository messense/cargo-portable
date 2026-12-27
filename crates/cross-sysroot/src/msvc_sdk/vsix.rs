//! Pure-Rust VSIX (zip archive with percent-encoded paths) extraction.

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};

/// Extract the entries of a VSIX (a zip archive) that `dest` maps to a
/// path; an absolute one is written there, and a relative one returned.
pub(super) fn extract_vsix(
    data: &[u8],
    dest: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut kept = Vec::new();
    for (name, contents) in zip_entries(data, |name| dest(name).is_some())? {
        let path = dest(&name).unwrap();
        if path.is_absolute() {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(&path, contents)?;
        } else {
            kept.push((path, contents));
        }
    }
    Ok(kept)
}

/// The entries of a zip archive whose names pass `keep`, inflated.
fn zip_entries(data: &[u8], keep: impl Fn(&str) -> bool) -> Result<Vec<(String, Vec<u8>)>> {
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(data.get(o..o + 2).context("truncated zip")?.try_into()?) as usize)
    };
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(data.get(o..o + 4).context("truncated zip")?.try_into()?) as usize)
    };
    // The end of central directory record: the last PK\5\6, followed by a
    // comment of at most 64 KiB.
    let eocd = (0..data.len().saturating_sub(21))
        .rev()
        .take(65_557)
        .find(|&i| data[i..].starts_with(b"PK\x05\x06"))
        .context("not a zip archive")?;
    let count = u16_at(eocd + 10)?;
    let mut at = u32_at(eocd + 16)?;
    let mut out = Vec::new();
    for _ in 0..count {
        ensure!(
            data[at..].starts_with(b"PK\x01\x02"),
            "bad zip central directory"
        );
        let (method, csize, usize_) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (nlen, xlen, clen) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        // VSIX entry names are percent-encoded (`c%2B%2B` for `c++`).
        let name = percent_decode(data.get(at + 46..at + 46 + nlen).context("truncated zip")?);
        at += 46 + nlen + xlen + clen;
        if name.ends_with('/') || !keep(&name) {
            continue;
        }
        ensure!(
            data[local..].starts_with(b"PK\x03\x04"),
            "bad zip entry {name}"
        );
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let raw = data.get(start..start + csize).context("truncated zip")?;
        let contents = match method {
            0 => raw.to_vec(),
            8 => {
                let mut v = Vec::with_capacity(usize_);
                flate2::read::DeflateDecoder::new(raw).read_to_end(&mut v)?;
                v
            }
            m => bail!("zip entry {name} uses unsupported compression {m}"),
        };
        ensure!(
            contents.len() == usize_,
            "zip entry {name} has the wrong size"
        );
        out.push((name, contents));
    }
    Ok(out)
}

fn percent_decode(raw: &[u8]) -> String {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = raw
            .get(i + 1..i + 3)
            .and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (raw[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
