//! CPIO (`odc` / `newc`) header parsing and safe macOS SDK tree extraction.

use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

const MAX_CPIO_NAME_LEN: usize = 65_536;
const SDK_DIR_PREFIX: &str = "Library/Developer/CommandLineTools/SDKs/";

pub(super) const S_IFMT: u32 = 0o170_000;
pub(super) const S_IFDIR: u32 = 0o040_000;
pub(super) const S_IFREG: u32 = 0o100_000;
pub(super) const S_IFLNK: u32 = 0o120_000;

pub(super) struct Header {
    pub mode: u32,
    pub namesize: usize,
    pub filesize: u64,
    pub name_pad: usize,
    pub data_pad: u64,
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        match reader.read(&mut buf[read..])? {
            0 if read == 0 => return Ok(false),
            0 => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "unexpected EOF in CPIO archive",
                ));
            }
            n => read += n,
        }
    }
    Ok(true)
}

fn parse_octal(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII octal field in CPIO header")?;
    u64::from_str_radix(s.trim(), 8).with_context(|| format!("invalid CPIO octal field `{s}`"))
}

fn parse_hex(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII hex field in CPIO header")?;
    u64::from_str_radix(s.trim(), 16).with_context(|| format!("invalid CPIO hex field `{s}`"))
}

pub(super) fn read_header(reader: &mut impl Read) -> Result<Option<Header>> {
    let mut magic = [0; 6];
    if !read_exact_or_eof(reader, &mut magic)? {
        return Ok(None);
    }
    let header = if &magic == b"070707" {
        let mut rest = [0u8; 70];
        reader
            .read_exact(&mut rest)
            .context("truncated odc CPIO header")?;
        let mode = parse_octal(&rest[12..18])? as u32;
        let namesize = parse_octal(&rest[53..59])? as usize;
        let filesize = parse_octal(&rest[59..70])?;
        Header {
            mode,
            namesize,
            filesize,
            name_pad: 0,
            data_pad: 0,
        }
    } else if &magic == b"070701" || &magic == b"070702" {
        let mut rest = [0u8; 104];
        reader
            .read_exact(&mut rest)
            .context("truncated newc CPIO header")?;
        let mode = parse_hex(&rest[8..16])? as u32;
        let filesize = parse_hex(&rest[48..56])?;
        let namesize = parse_hex(&rest[88..96])?;
        Header {
            mode,
            namesize: namesize as usize,
            filesize,
            name_pad: ((4 - (110 + namesize) % 4) % 4) as usize,
            data_pad: (4 - filesize % 4) % 4,
        }
    } else {
        bail!("unsupported CPIO header magic: {:?}", magic);
    };
    Ok(Some(header))
}

pub(super) fn extract_cpio_sdk(reader: impl Read, out: &Path) -> Result<()> {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let mut matched_sdk: Option<String> = None;
    let mut deferred_symlinks: Vec<(PathBuf, String)> = Vec::new();

    while let Some(Header {
        mode,
        namesize,
        filesize,
        name_pad,
        data_pad,
    }) = read_header(&mut reader)?
    {
        if namesize == 0 || namesize > MAX_CPIO_NAME_LEN {
            bail!("invalid CPIO entry name length: {namesize}");
        }
        let mut name_buf = vec![0u8; namesize];
        reader
            .read_exact(&mut name_buf)
            .context("truncated CPIO entry name")?;
        skip_exact(&mut reader, name_pad as u64)?;

        let raw_name_bytes = name_buf.strip_suffix(&[0]).unwrap_or(&name_buf);
        let raw_name =
            std::str::from_utf8(raw_name_bytes).context("CPIO entry name is not valid UTF-8")?;
        if raw_name == "TRAILER!!!" {
            break;
        }

        let clean = validate_and_clean_cpio_path(raw_name)?;
        let file_type = mode & S_IFMT;

        let target_rel = match split_sdk_entry(clean) {
            Some((sdk_dir, rel)) => {
                // Skip top-level `MacOSX.sdk` symlink stubs; require a real SDK directory
                // or a file/dir inside it.
                if rel.is_empty() && file_type != S_IFDIR {
                    None
                } else {
                    match &matched_sdk {
                        Some(existing) if existing != sdk_dir => None,
                        None => {
                            matched_sdk = Some(sdk_dir.to_string());
                            Some(rel)
                        }
                        Some(_) => Some(rel),
                    }
                }
            }
            None => None,
        };

        let Some(rel) = target_rel else {
            skip_exact(&mut reader, filesize + data_pad)?;
            continue;
        };

        match file_type {
            S_IFDIR => {
                if filesize > 0 {
                    skip_exact(&mut reader, filesize)?;
                }
                if !rel.is_empty() {
                    fs::create_dir_all(out.join(rel))?;
                }
            }
            S_IFREG => {
                if rel.is_empty() {
                    bail!("unexpected regular file at SDK root");
                }
                let dest = out.join(rel);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let mut file = File::create(&dest)
                    .with_context(|| format!("failed to create {}", dest.display()))?;
                let mut limited = (&mut reader).take(filesize);
                let copied = io::copy(&mut limited, &mut file)?;
                if copied != filesize {
                    bail!("truncated CPIO file payload for {raw_name}");
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let perms = (mode & 0o777) | 0o600;
                    let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(perms));
                }
            }
            S_IFLNK => {
                if rel.is_empty() {
                    skip_exact(&mut reader, filesize)?;
                } else {
                    if filesize > MAX_CPIO_NAME_LEN as u64 {
                        bail!("CPIO symlink target too long for {raw_name}");
                    }
                    let mut link_buf = vec![0u8; filesize as usize];
                    reader
                        .read_exact(&mut link_buf)
                        .context("truncated CPIO symlink target")?;
                    let target = String::from_utf8(link_buf)
                        .with_context(|| format!("non-UTF-8 symlink target for {raw_name}"))?;
                    validate_symlink_target(rel, &target)?;
                    deferred_symlinks.push((PathBuf::from(rel), target));
                }
            }
            _ => {
                skip_exact(&mut reader, filesize)?;
            }
        }
        if data_pad > 0 {
            skip_exact(&mut reader, data_pad)?;
        }
    }

    materialize_symlinks(out, &deferred_symlinks)?;

    if !out.join("SDKSettings.json").is_file() {
        bail!("extracted macOS SDK is missing SDKSettings.json");
    }
    Ok(())
}

pub(super) fn strip_leading_dot_slash(path: &str) -> &str {
    let mut s = path;
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s
}

fn validate_and_clean_cpio_path(raw: &str) -> Result<&str> {
    if raw == "." {
        return Ok("");
    }
    let clean = strip_leading_dot_slash(raw);
    if clean.starts_with('/') || clean.starts_with('\\') {
        bail!("refusing to unpack unsafe absolute path: {raw}");
    }
    for comp in Path::new(clean).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("refusing to unpack unsafe path: {raw}");
            }
        }
    }
    Ok(clean)
}

pub(super) fn split_sdk_entry(clean: &str) -> Option<(&str, &str)> {
    let rest = clean.strip_prefix(SDK_DIR_PREFIX)?;
    let (sdk_dir, inner) = match rest.split_once('/') {
        Some((dir, inner)) => (dir, inner),
        None => (rest, ""),
    };
    if !sdk_dir.starts_with("MacOSX") || !sdk_dir.ends_with(".sdk") {
        return None;
    }
    Some((sdk_dir, inner))
}

fn validate_symlink_target(rel_link: &str, target: &str) -> Result<()> {
    if target.is_empty() || target.starts_with('/') || target.starts_with('\\') {
        bail!("refusing to create unsafe symlink `{rel_link}` -> `{target}`");
    }
    let mut depth: i32 = Path::new(rel_link)
        .parent()
        .map(|p| p.components().count() as i32)
        .unwrap_or(0);
    for comp in Path::new(target).components() {
        match comp {
            Component::Normal(_) => depth += 1,
            Component::CurDir => {}
            Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    bail!("refusing to create escaping symlink `{rel_link}` -> `{target}`");
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!("refusing to create unsafe symlink `{rel_link}` -> `{target}`");
            }
        }
    }
    Ok(())
}

fn materialize_symlinks(out: &Path, symlinks: &[(PathBuf, String)]) -> Result<()> {
    #[cfg(unix)]
    {
        for (rel, target) in symlinks {
            let dest = out.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            if dest.symlink_metadata().is_ok() {
                let _ = fs::remove_file(&dest);
            }
            std::os::unix::fs::symlink(target, &dest).with_context(|| {
                format!("failed to create symlink {} -> {target}", dest.display())
            })?;
        }
        Ok(())
    }

    #[cfg(windows)]
    {
        // Resolve symlinks in passes so chained framework symlinks (e.g.
        // `Headers -> Versions/Current/Headers` after `Versions/Current -> A`)
        // see their target type before falling back.
        let mut pending: Vec<(&PathBuf, &String)> = symlinks.iter().map(|(r, t)| (r, t)).collect();
        for _ in 0..4 {
            if pending.is_empty() {
                break;
            }
            let mut next = Vec::new();
            let mut progressed = false;
            for (rel, target) in pending {
                let dest = out.join(rel);
                let resolved = dest.parent().unwrap_or(out).join(target.replace('/', "\\"));
                if resolved.exists() {
                    create_windows_link_or_copy(&dest, target, &resolved)?;
                    progressed = true;
                } else {
                    next.push((rel, target));
                }
            }
            pending = next;
            if !progressed {
                break;
            }
        }
        for (rel, target) in pending {
            let dest = out.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            let _ = std::os::windows::fs::symlink_file(target.replace('/', "\\"), &dest);
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (out, symlinks);
        Ok(())
    }
}

#[cfg(windows)]
fn create_windows_link_or_copy(dest: &Path, target: &str, resolved: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let win_target = target.replace('/', "\\");
    let res = if resolved.is_dir() {
        std::os::windows::fs::symlink_dir(&win_target, dest)
    } else {
        std::os::windows::fs::symlink_file(&win_target, dest)
    };
    if res.is_ok() {
        return Ok(());
    }
    // Without Developer Mode / SeCreateSymbolicLinkPrivilege on Windows,
    // fall back to copying the resolved target so the SDK stays usable.
    if resolved.is_dir() {
        copy_dir_recursive(resolved, dest)?;
    } else {
        fs::copy(resolved, dest)?;
    }
    Ok(())
}

#[cfg(windows)]
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            fs::copy(entry.path(), &dst_path)?;
        }
    }
    Ok(())
}

fn skip_exact(reader: &mut impl Read, mut n: u64) -> io::Result<()> {
    let mut discard = [0u8; 8192];
    while n > 0 {
        let want = (n as usize).min(discard.len());
        let got = reader.read(&mut discard[..want])?;
        if got == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while skipping CPIO entry",
            ));
        }
        n -= got as u64;
    }
    Ok(())
}
