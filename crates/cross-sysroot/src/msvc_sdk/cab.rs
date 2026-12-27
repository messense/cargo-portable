//! MSZIP cabinet extraction and case-insensitive `.lib` hard-linking.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

/// Write a library under its own name and the spellings `#pragma
/// comment(lib, ...)` and MSVC-built objects ask for (`kernel32.lib`,
/// `Kernel32.lib`, `KERNEL32.lib`), since lld-link looks them up as given
/// and other hosts' file systems tell case apart.
pub(super) fn write_lib(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    fs::create_dir_all(dir)?;
    let lower = name.to_ascii_lowercase();
    let main = dir.join(&lower);
    fs::write(&main, data)?;
    let Some(stem) = lower.strip_suffix(".lib").filter(|_| !cfg!(windows)) else {
        return Ok(());
    };
    let main_meta = fs::metadata(&main)?;
    let capital = format!("{}{}", stem[..1].to_ascii_uppercase(), &lower[1..]);
    let names: BTreeSet<String> = [
        name.to_string(),
        capital,
        format!("{}.lib", stem.to_ascii_uppercase()),
    ]
    .into_iter()
    .filter(|n| *n != lower)
    .collect();
    for n in names {
        let link = dir.join(n);
        if same_file(&main_meta, &link) {
            continue;
        }
        let _ = fs::remove_file(&link);
        if fs::hard_link(&main, &link).is_err() {
            fs::write(&link, data)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(b).is_ok_and(|m| m.dev() == a.dev() && m.ino() == a.ino())
}

#[cfg(not(unix))]
fn same_file(_a: &fs::Metadata, _b: &Path) -> bool {
    false
}

/// Extract `files` (cabinet file id, destination under `out`) from a
/// cabinet. The Windows SDK's are MSZIP: each data block is a deflate
/// stream that may refer back into the blocks before it, so each folder is
/// inflated once, front to back, into one buffer (the `cab` crate restarts
/// a folder for every file, which takes minutes for the SDK's headers).
pub(super) fn extract_cab(data: &[u8], files: &[(String, PathBuf)], out: &Path) -> Result<()> {
    use miniz_oxide::inflate::TINFLStatus;
    use miniz_oxide::inflate::core::{
        DecompressorOxide, decompress, inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    };
    let u16_at = |o: usize| -> Result<usize> {
        Ok(u16::from_le_bytes(
            data.get(o..o + 2)
                .context("truncated cabinet")?
                .try_into()?,
        ) as usize)
    };
    let u32_at = |o: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(
            data.get(o..o + 4)
                .context("truncated cabinet")?
                .try_into()?,
        ) as usize)
    };
    ensure!(data.starts_with(b"MSCF"), "not a cabinet");
    let (files_at, n_folders, n_files, flags) =
        (u32_at(16)?, u16_at(26)?, u16_at(28)?, u16_at(30)?);
    ensure!(
        flags & 3 == 0,
        "cabinets that span several files are not supported"
    );
    let (mut at, mut folder_reserve, mut data_reserve) = (36, 0, 0);
    if flags & 4 != 0 {
        folder_reserve = data[38] as usize;
        data_reserve = data[39] as usize;
        at = 40 + u16_at(36)?;
    }
    // (first data block, block count, compression) per folder.
    let mut folders = Vec::new();
    for _ in 0..n_folders {
        folders.push((u32_at(at)?, u16_at(at + 4)?, u16_at(at + 6)? & 0xf));
        at += 8 + folder_reserve;
    }
    let dest: HashMap<&str, &Path> = files
        .iter()
        .map(|(id, p)| (id.as_str(), p.as_path()))
        .collect();
    // (offset in folder, size, destination) of the wanted files, per folder.
    let mut wanted: Vec<Vec<(usize, usize, &Path)>> = vec![Vec::new(); n_folders];
    at = files_at;
    for _ in 0..n_files {
        let (size, offset, folder) = (u32_at(at)?, u32_at(at + 4)?, u16_at(at + 8)?);
        let name_end = data[at + 16..]
            .iter()
            .position(|&b| b == 0)
            .context("truncated cabinet")?;
        let name = String::from_utf8_lossy(&data[at + 16..at + 16 + name_end]);
        at += 17 + name_end;
        if let Some(to) = dest.get(name.as_ref()) {
            ensure!(folder < n_folders, "{name} continues in another cabinet");
            wanted[folder].push((offset, size, to));
        }
    }
    let inflate = |(first, blocks, kind): (usize, usize, usize), need: usize| -> Result<Vec<u8>> {
        let mut buf = Vec::with_capacity(need);
        let mut at = first;
        for _ in 0..blocks {
            if buf.len() >= need {
                break;
            }
            let (len, ulen) = (u16_at(at + 4)?, u16_at(at + 6)?);
            let start = at + 8 + data_reserve;
            let block = data.get(start..start + len).context("truncated cabinet")?;
            at = start + len;
            match kind {
                0 => buf.extend_from_slice(block),
                1 => {
                    let block = block.strip_prefix(b"CK").context("bad MSZIP block")?;
                    let pos = buf.len();
                    buf.resize(pos + ulen, 0);
                    let mut state = DecompressorOxide::new();
                    let (status, _, n) = decompress(
                        &mut state,
                        block,
                        &mut buf,
                        pos,
                        TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
                    );
                    ensure!(status == TINFLStatus::Done && n == ulen, "bad MSZIP block");
                }
                k => bail!("cabinet compression {k} is not supported"),
            }
        }
        ensure!(buf.len() >= need, "truncated cabinet folder");
        Ok(buf)
    };
    let tasks: Vec<_> = wanted
        .iter()
        .zip(&folders)
        .filter(|(w, _)| !w.is_empty())
        .collect();
    crate::parallel::try_map(tasks, |(w, &folder)| {
        let need = w.iter().map(|(o, n, _)| o + n).max().unwrap_or(0);
        let buf = inflate(folder, need)?;
        for &(offset, size, to) in w {
            let contents = &buf[offset..offset + size];
            if to.starts_with("sdk/lib") {
                let file = to.file_name().unwrap().to_string_lossy();
                write_lib(&out.join(to.parent().unwrap()), &file, contents)?;
            } else {
                let to = out.join(to);
                fs::create_dir_all(to.parent().unwrap())?;
                fs::write(to, contents)?;
            }
        }
        Ok(())
    })?;
    Ok(())
}
