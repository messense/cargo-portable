//! Pure-Rust macOS SDK fetcher from Apple's public Software Update catalog.
//!
//! Discovers `CLTools_macOS*_SDK.pkg` packages in Apple's `.sucatalog` plist,
//! downloads a chosen (or latest) `.pkg`, extracts its `MacOSX*.sdk` payload
//! directly in pure Rust (`xar` -> `pbzx` -> `cpio`) with no external tools,
//! and caches the extracted SDK root under [`crate::cache`].

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::{GzDecoder, ZlibDecoder};

use crate::{cache, darwin_sdk_version, download};

/// Apple's public merged macOS Software Update catalog URL.
pub const DEFAULT_CATALOG_URL: &str = "https://swscan.apple.com/content/catalogs/others/index-26-15-14-13-12-10.16-10.15-10.14-10.13-10.12-10.11-10.10-10.9-mountainlion-lion-snowleopard-leopard.merged-1.sucatalog";

const XZ_MAGIC: &[u8; 6] = &[0xFD, b'7', b'z', b'X', b'Z', 0x00];
const MAX_XAR_TOC_UNCOMPRESSED: usize = 64 * 1024 * 1024;
const MAX_CPIO_NAME_LEN: usize = 65_536;
const PROBE_HEADER_BYTES: u64 = 16 * 1024;
// An LZMA2 compressed chunk is at most 64 KiB (`u16::MAX + 1`); 96 KiB covers
// the PBZX + XZ block header + full first LZMA2 chunk so `XzReader` can decode it.
const PROBE_PAYLOAD_BYTES: u64 = 96 * 1024;
const SDK_DIR_PREFIX: &str = "Library/Developer/CommandLineTools/SDKs/";

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
const S_IFLNK: u32 = 0o120_000;

/// An official Apple Command Line Tools macOS SDK package entry from a `.sucatalog`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdkPackage {
    pub url: String,
    pub package_name: String,
    pub hash_id: String,
}

/// Fetch and parse Apple's `.sucatalog` XML for `CLTools_macOS*_SDK.pkg` entries,
/// ordered newest-first by `PostDate` and deduplicated.
pub fn list_catalog(catalog_url: &str) -> Result<Vec<SdkPackage>> {
    let raw = download::fetch(catalog_url)
        .with_context(|| format!("failed to fetch Apple software catalog from {catalog_url}"))?;
    let xml = String::from_utf8(raw).context("Apple software catalog is not valid UTF-8")?;
    Ok(parse_catalog(&xml))
}

/// Parse a `.sucatalog` plist XML document into deduplicated [`SdkPackage`]s,
/// sorted newest-first by `PostDate` (with `CLTools_macOSNMOS_SDK` preferred
/// over `CLTools_macOSLMOS_SDK` and `CLTools_macOS_SDK` within the same product).
pub fn parse_catalog(xml: &str) -> Vec<SdkPackage> {
    #[derive(Default)]
    struct DictFrame {
        pending_key: Option<String>,
        post_date: Option<String>,
        url: Option<String>,
        packages: Vec<SdkPackage>,
    }

    let mut stack: Vec<DictFrame> = Vec::new();
    let mut entries: Vec<(String, SdkPackage)> = Vec::new();
    let mut cursor = XmlCursor::new(xml);

    while let Some(tok) = cursor.next_tag() {
        match tok {
            XmlTag::Open {
                name: "dict",
                self_closing: false,
                ..
            } => stack.push(DictFrame::default()),
            XmlTag::Close("dict") => {
                let Some(frame) = stack.pop() else {
                    continue;
                };
                if let Some(url) = frame.url
                    && let Some((package_name, hash_id)) = parse_sdk_url(&url)
                {
                    let pkg = SdkPackage {
                        url,
                        package_name,
                        hash_id,
                    };
                    if frame.post_date.is_some() || stack.is_empty() {
                        entries.push((frame.post_date.clone().unwrap_or_default(), pkg));
                    } else if let Some(parent) = stack.last_mut() {
                        parent.packages.push(pkg);
                    }
                }
                if !frame.packages.is_empty() {
                    let post_date = frame.post_date.unwrap_or_default();
                    for pkg in frame.packages {
                        entries.push((post_date.clone(), pkg));
                    }
                }
            }
            XmlTag::Open {
                name: "key",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("key");
                if let Some(frame) = stack.last_mut() {
                    frame.pending_key = Some(text.trim().to_string());
                }
            }
            XmlTag::Open {
                name: "string",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("string");
                if let Some(frame) = stack.last_mut() {
                    if frame.pending_key.as_deref() == Some("URL") {
                        frame.url = Some(xml_unescape(text.trim()));
                    }
                    frame.pending_key = None;
                }
            }
            XmlTag::Open {
                name: "date",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("date");
                if let Some(frame) = stack.last_mut() {
                    if frame.pending_key.as_deref() == Some("PostDate") {
                        frame.post_date = Some(text.trim().to_string());
                    }
                    frame.pending_key = None;
                }
            }
            XmlTag::Open {
                name: "integer" | "real" | "true" | "false" | "data" | "array",
                ..
            } => {
                if let Some(frame) = stack.last_mut() {
                    frame.pending_key = None;
                }
            }
            _ => {}
        }
    }

    entries.sort_by(|(date_a, pkg_a), (date_b, pkg_b)| {
        date_b
            .cmp(date_a)
            .then_with(|| {
                package_priority(&pkg_a.package_name).cmp(&package_priority(&pkg_b.package_name))
            })
            .then_with(|| pkg_a.url.cmp(&pkg_b.url))
    });

    let mut seen_urls = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut result = Vec::with_capacity(entries.len());
    for (_, pkg) in entries {
        let key = (pkg.package_name.clone(), pkg.hash_id.clone());
        if seen_urls.insert(pkg.url.clone()) && seen_ids.insert(key) {
            result.push(pkg);
        }
    }
    result
}

/// Fetch, extract, and cache an official macOS SDK from Apple's catalog.
///
/// - When `version` is `None`, selects the newest full SDK package in the catalog.
/// - When `version` is `Some(v)` (e.g. `"15.4"`, `"15"`, or `"MacOSX15.4.sdk"`),
///   probes candidate packages via small HTTP range requests to find the newest
///   package matching `v` before downloading the full `.pkg`.
///
/// Returns the cached SDK root directory containing `SDKSettings.json`,
/// `usr/include`, and `System/Library/Frameworks`.
pub fn fetch(version: Option<&str>, catalog_url: Option<&str>) -> Result<PathBuf> {
    let catalog = catalog_url.unwrap_or(DEFAULT_CATALOG_URL);
    let packages = list_catalog(catalog)?;
    if packages.is_empty() {
        bail!("no macOS SDK packages found in catalog {catalog}");
    }

    let candidates = filter_full_sdk_candidates(&packages);
    let want = version.map(normalize_sdk_version);

    if let Some(ref want) = want {
        // Fast path: reuse an already-cached SDK matching the requested version.
        if let Ok(root) = cache::root() {
            for pkg in &candidates {
                let dir = root.join(cache_key(pkg));
                if dir.join("SDKSettings.json").is_file()
                    && let Ok(cached_ver) = darwin_sdk_version(&dir)
                    && sdk_version_matches(&cached_ver, want)
                {
                    return Ok(dir);
                }
            }
        }

        let agent = http_agent();
        for pkg in &candidates {
            match probe_sdk_version(&agent, &pkg.url) {
                Ok(Some(probed)) if sdk_version_matches(&probed, want) => {
                    return download_and_cache(pkg);
                }
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        bail!("no macOS SDK matching version `{want}` found in catalog {catalog}");
    }

    // Latest SDK: pick the first candidate (newest PostDate, NMOS before LMOS).
    let mut last_err = None;
    for pkg in &candidates {
        match download_and_cache(pkg) {
            Ok(dir) => return Ok(dir),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no usable macOS SDK found in {catalog}")))
}

fn cache_key(pkg: &SdkPackage) -> String {
    format!("macos-sdk/{}-{}", pkg.package_name, pkg.hash_id)
}

fn download_and_cache(pkg: &SdkPackage) -> Result<PathBuf> {
    let key = cache_key(pkg);
    cache::entry(&key, |out| {
        let data = download::fetch(&pkg.url)
            .with_context(|| format!("failed to download macOS SDK package {}", pkg.url))?;
        eprintln!(
            "cargo-portable: extracting {} ({:.1} MiB)",
            pkg.package_name,
            data.len() as f64 / (1024.0 * 1024.0)
        );
        extract_pkg_sdk(&data, out)
            .with_context(|| format!("failed to extract macOS SDK from {}", pkg.url))
    })
}

/// Skip modern `CLTools_macOS_SDK.pkg` symlink stubs when the same build
/// (`hash_id`) also provides `CLTools_macOSNMOS_SDK` or `CLTools_macOSLMOS_SDK`.
fn filter_full_sdk_candidates(packages: &[SdkPackage]) -> Vec<&SdkPackage> {
    let split_hashes: HashSet<&str> = packages
        .iter()
        .filter(|p| {
            matches!(
                p.package_name.as_str(),
                "CLTools_macOSNMOS_SDK" | "CLTools_macOSLMOS_SDK"
            )
        })
        .map(|p| p.hash_id.as_str())
        .collect();

    packages
        .iter()
        .filter(|p| {
            !(p.package_name == "CLTools_macOS_SDK" && split_hashes.contains(p.hash_id.as_str()))
        })
        .collect()
}

fn normalize_sdk_version(raw: &str) -> String {
    let s = raw.trim();
    let s = s.strip_prefix("MacOSX").unwrap_or(s);
    let s = s.strip_suffix(".sdk").unwrap_or(s);
    s.to_string()
}

fn sdk_version_matches(actual: &str, requested: &str) -> bool {
    actual == requested || actual.starts_with(&format!("{requested}."))
}

fn package_priority(name: &str) -> u8 {
    match name {
        "CLTools_macOSNMOS_SDK" => 0,
        "CLTools_macOSLMOS_SDK" => 1,
        "CLTools_macOS_SDK" => 2,
        _ => 3,
    }
}

fn parse_sdk_url(url: &str) -> Option<(String, String)> {
    let clean = url.split(['?', '#']).next()?;
    let after_scheme = clean
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(clean);
    let segments: Vec<&str> = after_scheme.split('/').filter(|s| !s.is_empty()).collect();
    let filename = *segments.last()?;
    let package_name = filename.strip_suffix(".pkg")?;
    if !matches!(
        package_name,
        "CLTools_macOS_SDK" | "CLTools_macOSLMOS_SDK" | "CLTools_macOSNMOS_SDK"
    ) {
        return None;
    }
    // Apple URLs look like `swcdn.apple.com/.../<product>/<hash_id>/<pkg>.pkg`.
    // Require at least 3 segments (host, hash_id, filename) to treat the parent as hash_id.
    let hash_id = if segments.len() >= 3 {
        segments[segments.len() - 2].to_string()
    } else {
        cache::hash(url.as_bytes())
    };
    Some((package_name.to_string(), hash_id))
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(ureq::Proxy::try_from_env())
        .build()
        .into()
}

fn fetch_range(agent: &ureq::Agent, url: &str, start: u64, len: u64) -> Result<Vec<u8>> {
    let end = start.saturating_add(len.saturating_sub(1));
    let mut body = agent
        .get(url)
        .header("Range", &format!("bytes={start}-{end}"))
        .call()
        .with_context(|| format!("range request failed for {url}"))?
        .into_body();
    let mut buf = Vec::with_capacity(len.min(64 * 1024) as usize);
    body.as_reader().take(len).read_to_end(&mut buf)?;
    Ok(buf)
}

/// Probe the `MacOSX<ver>.sdk` version inside a remote `.pkg` using two small
/// HTTP Range requests (XAR header/TOC + start of `Payload`), avoiding a full download.
fn probe_sdk_version(agent: &ureq::Agent, url: &str) -> Result<Option<String>> {
    let mut head = fetch_range(agent, url, 0, PROBE_HEADER_BYTES)?;
    let hdr = parse_xar_header(&head)?;
    if head.len() < hdr.heap_offset {
        head = fetch_range(agent, url, 0, hdr.heap_offset as u64)?;
    }
    let toc = decompress_xar_toc(&head, &hdr)?;
    let payloads = find_xar_payloads(&toc)?;
    let Some(payload) = payloads.iter().max_by_key(|p| p.length) else {
        return Ok(None);
    };
    let payload_start = (hdr.heap_offset as u64)
        .checked_add(payload.offset)
        .context("XAR payload offset overflow")?;
    let probe_len = payload.length.min(PROBE_PAYLOAD_BYTES);

    let slice_owned;
    let payload_head: &[u8] = if payload_start
        .checked_add(probe_len)
        .is_some_and(|end| end <= head.len() as u64)
    {
        let s = payload_start as usize;
        &head[s..s + probe_len as usize]
    } else {
        slice_owned = fetch_range(agent, url, payload_start, probe_len)?;
        &slice_owned
    };

    probe_sdk_version_from_payload_head(payload_head, &payload.encoding)
}

fn probe_sdk_version_from_payload_head(
    payload_head: &[u8],
    encoding: &str,
) -> Result<Option<String>> {
    let decoded = if encoding.contains("gzip") {
        read_partial_prefix(GzDecoder::new(payload_head), 4096)
    } else if encoding.contains("zlib") {
        read_partial_prefix(ZlibDecoder::new(payload_head), 4096)
    } else if payload_head.starts_with(b"pbzx") {
        if payload_head.len() < 28 {
            return Ok(None);
        }
        let uncomp_sz = u64::from_be_bytes(payload_head[12..20].try_into().unwrap());
        let comp_sz = u64::from_be_bytes(payload_head[20..28].try_into().unwrap());
        let chunk_head = &payload_head[28..];
        if comp_sz == uncomp_sz {
            chunk_head[..chunk_head.len().min(4096)].to_vec()
        } else {
            read_partial_prefix(lzma_rust2::XzReader::new(chunk_head, false), 4096)
        }
    } else if payload_head.starts_with(&[0x1F, 0x8B]) {
        read_partial_prefix(GzDecoder::new(payload_head), 4096)
    } else if payload_head.starts_with(XZ_MAGIC) {
        read_partial_prefix(lzma_rust2::XzReader::new(payload_head, false), 4096)
    } else {
        payload_head[..payload_head.len().min(4096)].to_vec()
    };

    Ok(find_sdk_version_in_cpio_prefix(&decoded))
}

/// Read up to `limit` bytes from a streaming decompressor backed by a truncated
/// buffer, returning whatever prefix decompressed before hitting EOF.
fn read_partial_prefix(mut reader: impl Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(limit);
    let mut tmp = [0u8; 512];
    while out.len() < limit {
        let want = tmp.len().min(limit - out.len());
        match reader.read(&mut tmp[..want]) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    out
}

/// Scan CPIO headers in a decompressed prefix for the first `MacOSX<ver>.sdk`
/// directory entry.
fn find_sdk_version_in_cpio_prefix(buf: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos + 6 <= buf.len() {
        let magic = &buf[pos..pos + 6];
        let (hdr_len, mode, namesize, filesize, pad4) = if magic == b"070707" {
            if pos + 76 > buf.len() {
                break;
            }
            let h = &buf[pos..pos + 76];
            let mode = parse_octal(&h[18..24]).ok()? as u32;
            let namesize = parse_octal(&h[59..65]).ok()? as usize;
            let filesize = parse_octal(&h[65..76]).ok()? as usize;
            (76usize, mode, namesize, filesize, false)
        } else if magic == b"070701" || magic == b"070702" {
            if pos + 110 > buf.len() {
                break;
            }
            let h = &buf[pos..pos + 110];
            let mode = parse_hex(&h[14..22]).ok()? as u32;
            let filesize = parse_hex(&h[54..62]).ok()? as usize;
            let namesize = parse_hex(&h[94..102]).ok()? as usize;
            (110usize, mode, namesize, filesize, true)
        } else {
            break;
        };

        let name_start = pos + hdr_len;
        let name_end = name_start.checked_add(namesize)?;
        if name_end > buf.len() {
            break;
        }
        let raw = &buf[name_start..name_end];
        let trimmed_nul = raw.strip_suffix(&[0]).unwrap_or(raw);
        let name = std::str::from_utf8(trimmed_nul).ok()?;
        if name == "TRAILER!!!" {
            break;
        }
        if (mode & S_IFMT) == S_IFDIR
            && let Some((sdk_dir, _)) = split_sdk_entry(strip_leading_dot_slash(name))
            && let Some(ver) = sdk_dir
                .strip_prefix("MacOSX")
                .and_then(|s| s.strip_suffix(".sdk"))
            && !ver.is_empty()
        {
            return Some(ver.to_string());
        }

        let name_pad = if pad4 {
            (4 - (hdr_len + namesize) % 4) % 4
        } else {
            0
        };
        let data_pad = if pad4 { (4 - filesize % 4) % 4 } else { 0 };
        pos = name_end
            .checked_add(name_pad)?
            .checked_add(filesize)?
            .checked_add(data_pad)?;
    }
    None
}

// ---------------------------------------------------------------------------
// Pure-Rust XAR -> PBZX -> CPIO extraction pipeline
// ---------------------------------------------------------------------------

/// Extract the `MacOSX*.sdk` tree from a macOS `.pkg` (`xar` + `pbzx` + `cpio`)
/// directly into `out` (stripping `Library/Developer/CommandLineTools/SDKs/MacOSX*.sdk/`).
pub fn extract_pkg_sdk(pkg: &[u8], out: &Path) -> Result<()> {
    let hdr = parse_xar_header(pkg)?;
    let toc_xml = decompress_xar_toc(pkg, &hdr)?;
    let payloads = find_xar_payloads(&toc_xml)?;
    if payloads.is_empty() {
        bail!("XAR package contains no Payload entry");
    }

    // Prefer largest Payload first (handles product archives with small helper components).
    let mut ordered = payloads;
    ordered.sort_by_key(|p| std::cmp::Reverse(p.length));

    let mut last_err = None;
    for payload in ordered {
        let start = hdr
            .heap_offset
            .checked_add(usize::try_from(payload.offset).context("XAR offset overflow")?)
            .context("XAR payload start overflow")?;
        let len = usize::try_from(payload.length).context("XAR length overflow")?;
        let end = start.checked_add(len).context("XAR payload end overflow")?;
        let raw = pkg
            .get(start..end)
            .context("XAR Payload extends past end of .pkg")?;

        match extract_xar_payload_sdk(raw, &payload.encoding, out) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no valid macOS SDK payload found")))
}

fn extract_xar_payload_sdk(raw: &[u8], encoding: &str, out: &Path) -> Result<()> {
    let decoded_storage: Vec<u8>;
    let payload_bytes: &[u8] = if encoding.contains("gzip") {
        decoded_storage = read_all(GzDecoder::new(raw))?;
        &decoded_storage
    } else if encoding.contains("zlib") {
        decoded_storage = read_all(ZlibDecoder::new(raw))?;
        &decoded_storage
    } else if encoding.contains("xz") || encoding.contains("lzma") {
        decoded_storage = read_all(lzma_rust2::XzReader::new(raw, false))?;
        &decoded_storage
    } else {
        raw
    };

    let reader = open_payload_reader(payload_bytes)?;
    extract_cpio_sdk(reader, out)
}

fn read_all(mut r: impl Read) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.read_to_end(&mut buf)?;
    Ok(buf)
}

#[derive(Debug)]
struct XarHeader {
    header_size: usize,
    toc_compressed_len: usize,
    toc_uncompressed_len: usize,
    heap_offset: usize,
}

#[derive(Debug)]
struct XarPayload {
    offset: u64,
    length: u64,
    encoding: String,
}

fn parse_xar_header(data: &[u8]) -> Result<XarHeader> {
    if data.len() < 28 || &data[0..4] != b"xar!" {
        bail!("invalid XAR header: missing `xar!` magic");
    }
    let header_size = u16::from_be_bytes([data[4], data[5]]) as usize;
    if header_size < 28 {
        bail!("invalid XAR header size: {header_size}");
    }
    let version = u16::from_be_bytes([data[6], data[7]]);
    if version != 1 {
        bail!("unsupported XAR version: {version}");
    }
    let toc_compressed_len = usize::try_from(u64::from_be_bytes(data[8..16].try_into().unwrap()))
        .context("XAR compressed TOC length overflow")?;
    let toc_uncompressed_len =
        usize::try_from(u64::from_be_bytes(data[16..24].try_into().unwrap()))
            .context("XAR uncompressed TOC length overflow")?;
    if toc_uncompressed_len > MAX_XAR_TOC_UNCOMPRESSED {
        bail!("XAR uncompressed TOC too large: {toc_uncompressed_len} bytes");
    }
    let heap_offset = header_size
        .checked_add(toc_compressed_len)
        .context("XAR TOC offset overflow")?;
    Ok(XarHeader {
        header_size,
        toc_compressed_len,
        toc_uncompressed_len,
        heap_offset,
    })
}

fn decompress_xar_toc(data: &[u8], hdr: &XarHeader) -> Result<String> {
    let compressed = data
        .get(hdr.header_size..hdr.header_size + hdr.toc_compressed_len)
        .context("truncated XAR TOC")?;
    let mut out = Vec::with_capacity(hdr.toc_uncompressed_len);
    ZlibDecoder::new(compressed)
        .take(hdr.toc_uncompressed_len as u64 + 1)
        .read_to_end(&mut out)
        .context("failed to zlib-decompress XAR TOC")?;
    if out.len() > MAX_XAR_TOC_UNCOMPRESSED {
        bail!("XAR TOC exceeded size limit during decompression");
    }
    String::from_utf8(out).context("XAR TOC is not valid UTF-8")
}

fn find_xar_payloads(toc_xml: &str) -> Result<Vec<XarPayload>> {
    #[derive(Default)]
    struct FileFrame {
        name: Option<String>,
        in_data: bool,
        offset: Option<u64>,
        length: Option<u64>,
        encoding: Option<String>,
    }

    let mut stack: Vec<FileFrame> = Vec::new();
    let mut payloads = Vec::new();
    let mut cursor = XmlCursor::new(toc_xml);

    while let Some(tok) = cursor.next_tag() {
        match tok {
            XmlTag::Open {
                name: "file",
                self_closing: false,
                ..
            } => stack.push(FileFrame::default()),
            XmlTag::Close("file") => {
                let Some(frame) = stack.pop() else {
                    continue;
                };
                if frame.name.as_deref() == Some("Payload")
                    && let (Some(offset), Some(length)) = (frame.offset, frame.length)
                {
                    payloads.push(XarPayload {
                        offset,
                        length,
                        encoding: frame.encoding.unwrap_or_default(),
                    });
                }
            }
            XmlTag::Open {
                name: "data",
                self_closing: false,
                ..
            } => {
                if let Some(frame) = stack.last_mut() {
                    frame.in_data = true;
                }
            }
            XmlTag::Close("data") => {
                if let Some(frame) = stack.last_mut() {
                    frame.in_data = false;
                }
            }
            XmlTag::Open {
                name: "name",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("name");
                if let Some(frame) = stack.last_mut()
                    && !frame.in_data
                {
                    frame.name = Some(text.trim().to_string());
                }
            }
            XmlTag::Open {
                name: "offset",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("offset");
                if let Some(frame) = stack.last_mut()
                    && frame.in_data
                {
                    frame.offset = text.trim().parse().ok();
                }
            }
            XmlTag::Open {
                name: "length",
                self_closing: false,
                ..
            } => {
                let text = cursor.read_text_until_close("length");
                if let Some(frame) = stack.last_mut()
                    && frame.in_data
                {
                    frame.length = text.trim().parse().ok();
                }
            }
            XmlTag::Open {
                name: "encoding",
                attrs,
                ..
            } => {
                if let Some(frame) = stack.last_mut()
                    && frame.in_data
                    && let Some(style) = extract_xml_attr(attrs, "style")
                {
                    frame.encoding = Some(style.to_string());
                }
            }
            _ => {}
        }
    }

    Ok(payloads)
}

fn open_payload_reader<'a>(payload: &'a [u8]) -> Result<Box<dyn Read + 'a>> {
    if payload.starts_with(b"pbzx") {
        Ok(Box::new(PbzxReader::new(payload)?))
    } else if payload.starts_with(&[0x1F, 0x8B]) {
        Ok(Box::new(GzDecoder::new(payload)))
    } else if payload.starts_with(XZ_MAGIC) {
        Ok(Box::new(lzma_rust2::XzReader::new(payload, false)))
    } else if payload.starts_with(b"070707")
        || payload.starts_with(b"070701")
        || payload.starts_with(b"070702")
    {
        Ok(Box::new(payload))
    } else {
        bail!("unrecognized Payload format (expected pbzx, gzip, xz, or cpio)");
    }
}

enum PbzxChunk<'a> {
    None,
    Raw(&'a [u8]),
    Xz(Box<lzma_rust2::XzReader<&'a [u8]>>),
}

struct PbzxReader<'a> {
    data: &'a [u8],
    pos: usize,
    chunk: PbzxChunk<'a>,
}

impl<'a> PbzxReader<'a> {
    fn new(data: &'a [u8]) -> Result<Self> {
        if data.len() < 12 || &data[0..4] != b"pbzx" {
            bail!("invalid pbzx header");
        }
        Ok(Self {
            data,
            pos: 12,
            chunk: PbzxChunk::None,
        })
    }
}

impl Read for PbzxReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match &mut self.chunk {
                PbzxChunk::Raw(slice) => {
                    let n = slice.read(buf)?;
                    if n > 0 {
                        return Ok(n);
                    }
                    self.chunk = PbzxChunk::None;
                }
                PbzxChunk::Xz(xz) => {
                    let n = xz.read(buf)?;
                    if n > 0 {
                        return Ok(n);
                    }
                    self.chunk = PbzxChunk::None;
                }
                PbzxChunk::None => {
                    if self.pos >= self.data.len() {
                        return Ok(0);
                    }
                    if self.pos + 16 > self.data.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated pbzx chunk header",
                        ));
                    }
                    let uncompressed_size =
                        u64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
                    let compressed_size = u64::from_be_bytes(
                        self.data[self.pos + 8..self.pos + 16].try_into().unwrap(),
                    );
                    self.pos += 16;
                    let comp_len = usize::try_from(compressed_size).map_err(|_| {
                        io::Error::new(io::ErrorKind::InvalidData, "pbzx chunk size overflow")
                    })?;
                    let end = self.pos.checked_add(comp_len).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "pbzx chunk offset overflow")
                    })?;
                    if end > self.data.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "truncated pbzx chunk body",
                        ));
                    }
                    let slice = &self.data[self.pos..end];
                    self.pos = end;
                    if compressed_size == uncompressed_size {
                        self.chunk = PbzxChunk::Raw(slice);
                    } else {
                        self.chunk =
                            PbzxChunk::Xz(Box::new(lzma_rust2::XzReader::new(slice, false)));
                    }
                }
            }
        }
    }
}

fn extract_cpio_sdk(reader: impl Read, out: &Path) -> Result<()> {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    let mut magic = [0u8; 6];
    let mut matched_sdk: Option<String> = None;
    let mut deferred_symlinks: Vec<(PathBuf, String)> = Vec::new();

    loop {
        if !read_exact_or_eof(&mut reader, &mut magic)? {
            break;
        }
        let (hdr_len, mode, namesize, filesize, pad4) = if &magic == b"070707" {
            let mut rest = [0u8; 70];
            reader
                .read_exact(&mut rest)
                .context("truncated odc CPIO header")?;
            let mode = parse_octal(&rest[12..18])? as u32;
            let namesize = parse_octal(&rest[53..59])? as usize;
            let filesize = parse_octal(&rest[59..70])?;
            (76usize, mode, namesize, filesize, false)
        } else if &magic == b"070701" || &magic == b"070702" {
            let mut rest = [0u8; 104];
            reader
                .read_exact(&mut rest)
                .context("truncated newc CPIO header")?;
            let mode = parse_hex(&rest[8..16])? as u32;
            let filesize = parse_hex(&rest[48..56])?;
            let namesize = parse_hex(&rest[88..96])? as usize;
            (110usize, mode, namesize, filesize, true)
        } else {
            bail!("unsupported CPIO header magic: {:?}", magic);
        };

        if namesize == 0 || namesize > MAX_CPIO_NAME_LEN {
            bail!("invalid CPIO entry name length: {namesize}");
        }
        let mut name_buf = vec![0u8; namesize];
        reader
            .read_exact(&mut name_buf)
            .context("truncated CPIO entry name")?;
        if pad4 {
            let name_pad = (4 - (hdr_len + namesize) % 4) % 4;
            skip_exact(&mut reader, name_pad as u64)?;
        }

        let raw_name_bytes = name_buf.strip_suffix(&[0]).unwrap_or(&name_buf);
        let raw_name =
            std::str::from_utf8(raw_name_bytes).context("CPIO entry name is not valid UTF-8")?;
        if raw_name == "TRAILER!!!" {
            break;
        }

        let data_pad = if pad4 { (4 - (filesize % 4)) % 4 } else { 0 };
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

fn strip_leading_dot_slash(path: &str) -> &str {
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

fn split_sdk_entry(clean: &str) -> Option<(&str, &str)> {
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

fn parse_octal(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII octal field in CPIO header")?;
    u64::from_str_radix(s.trim(), 8).with_context(|| format!("invalid CPIO octal field `{s}`"))
}

fn parse_hex(bytes: &[u8]) -> Result<u64> {
    let s = std::str::from_utf8(bytes).context("non-ASCII hex field in CPIO header")?;
    u64::from_str_radix(s.trim(), 16).with_context(|| format!("invalid CPIO hex field `{s}`"))
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency XML scanner for Apple plist & XAR TOC XML
// ---------------------------------------------------------------------------

enum XmlTag<'a> {
    Open {
        name: &'a str,
        attrs: &'a str,
        self_closing: bool,
    },
    Close(&'a str),
}

struct XmlCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlCursor<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn next_tag(&mut self) -> Option<XmlTag<'a>> {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            let rel_lt = self.src[self.pos..].find('<')?;
            self.pos += rel_lt;
            let rest = &self.src[self.pos..];
            if rest.starts_with("<!--") {
                if let Some(end) = rest.find("-->") {
                    self.pos += end + 3;
                    continue;
                }
                self.pos = bytes.len();
                return None;
            }
            if rest.starts_with("<![CDATA[") {
                if let Some(end) = rest.find("]]>") {
                    self.pos += end + 3;
                    continue;
                }
                self.pos = bytes.len();
                return None;
            }
            if rest.starts_with("<?") {
                if let Some(end) = rest.find("?>") {
                    self.pos += end + 2;
                    continue;
                }
                self.pos = bytes.len();
                return None;
            }
            if rest.starts_with("<!") {
                if let Some(end) = rest.find('>') {
                    self.pos += end + 1;
                    continue;
                }
                self.pos = bytes.len();
                return None;
            }
            let end = rest.find('>')?;
            let inside = &rest[1..end];
            self.pos += end + 1;
            let trimmed = inside.trim();
            if let Some(name) = trimmed.strip_prefix('/') {
                return Some(XmlTag::Close(name.trim()));
            }
            let (body, self_closing) = match trimmed.strip_suffix('/') {
                Some(b) => (b.trim_end(), true),
                None => (trimmed, false),
            };
            let (name, attrs) = match body.find(|c: char| c.is_ascii_whitespace()) {
                Some(idx) => (&body[..idx], body[idx..].trim()),
                None => (body, ""),
            };
            return Some(XmlTag::Open {
                name,
                attrs,
                self_closing,
            });
        }
        None
    }

    fn read_text_until_close(&mut self, tag: &str) -> &'a str {
        let start = self.pos;
        let close = format!("</{tag}>");
        if let Some(rel) = self.src[self.pos..].find(&close) {
            let text = &self.src[start..self.pos + rel];
            self.pos += rel + close.len();
            text
        } else {
            let text = &self.src[start..];
            self.pos = self.src.len();
            text
        }
    }
}

fn extract_xml_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while !rest.is_empty() {
        rest = rest.trim_start();
        let eq = rest.find('=')?;
        let name = rest[..eq].trim();
        rest = rest[eq + 1..].trim_start();
        let quote = rest.as_bytes().first().copied()?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        rest = &rest[1..];
        let end = rest.find(quote as char)?;
        let val = &rest[..end];
        rest = &rest[end + 1..];
        if name == key {
            return Some(val);
        }
    }
    None
}

fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, Crc, write::GzEncoder, write::ZlibEncoder};
    use std::io::Write;

    fn temp_test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cp-macos-sdk-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn push_cpio_odc(buf: &mut Vec<u8>, name: &str, mode: u32, data: &[u8]) {
        let name_bytes = name.as_bytes();
        let namesize = name_bytes.len() + 1; // including trailing NUL
        let hdr = format!(
            "070707000000000000{mode:06o}00000000000000000100000000000000000{namesize:06o}{:011o}",
            data.len()
        );
        assert_eq!(hdr.len(), 76);
        buf.extend_from_slice(hdr.as_bytes());
        buf.extend_from_slice(name_bytes);
        buf.push(0);
        buf.extend_from_slice(data);
    }

    fn push_cpio_newc(buf: &mut Vec<u8>, name: &str, mode: u32, data: &[u8]) {
        let name_bytes = name.as_bytes();
        let namesize = name_bytes.len() + 1;
        let hdr = format!(
            "07070100000001{mode:08x}00000000000000000000000100000000{:08x}00000000000000000000000000000000{namesize:08x}00000000",
            data.len()
        );
        assert_eq!(hdr.len(), 110);
        buf.extend_from_slice(hdr.as_bytes());
        buf.extend_from_slice(name_bytes);
        buf.push(0);
        while !(110 + namesize).is_multiple_of(4) && !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        buf.extend_from_slice(data);
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }

    fn encode_vli(mut val: u64, out: &mut Vec<u8>) {
        loop {
            let mut byte = (val & 0x7F) as u8;
            val >>= 7;
            if val != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if val == 0 {
                break;
            }
        }
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = Crc::new();
        crc.update(data);
        crc.sum()
    }

    /// Build a spec-compliant XZ stream (CRC32 check + LZMA2 uncompressed chunks)
    /// in pure Rust so tests exercise `lzma_rust2::XzReader` without external tools.
    fn wrap_xz(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        // Stream Header (12 bytes)
        out.extend_from_slice(XZ_MAGIC);
        let flags = [0x00u8, 0x01u8]; // CRC32
        out.extend_from_slice(&flags);
        out.extend_from_slice(&crc32(&flags).to_le_bytes());

        // Block Header (12 bytes): 1 filter = LZMA2 (id 0x21, props_len 1, dict 0)
        let mut block_hdr = vec![0x02, 0x00, 0x21, 0x01, 0x00, 0x00, 0x00, 0x00];
        let bh_crc = crc32(&block_hdr);
        block_hdr.extend_from_slice(&bh_crc.to_le_bytes());
        assert_eq!(block_hdr.len(), 12);
        out.extend_from_slice(&block_hdr);

        // LZMA2 payload (uncompressed chunks, max 65536 bytes each)
        let mut lzma2 = Vec::new();
        let mut first = true;
        for chunk in input.chunks(65_536) {
            lzma2.push(if first { 0x01 } else { 0x02 });
            first = false;
            lzma2.extend_from_slice(&((chunk.len() - 1) as u16).to_be_bytes());
            lzma2.extend_from_slice(chunk);
        }
        lzma2.push(0x00); // end of LZMA2 stream
        let unpadded_block_size = (block_hdr.len() + lzma2.len() + 4) as u64;
        out.extend_from_slice(&lzma2);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        out.extend_from_slice(&crc32(input).to_le_bytes());

        // Index
        let mut index = Vec::new();
        index.push(0x00); // index indicator
        encode_vli(1, &mut index); // 1 record
        encode_vli(unpadded_block_size, &mut index);
        encode_vli(input.len() as u64, &mut index);
        while !index.len().is_multiple_of(4) {
            index.push(0);
        }
        let idx_crc = crc32(&index);
        index.extend_from_slice(&idx_crc.to_le_bytes());
        let backward_size = ((index.len() / 4) - 1) as u32;
        out.extend_from_slice(&index);

        // Stream Footer (12 bytes)
        let mut footer_body = Vec::new();
        footer_body.extend_from_slice(&backward_size.to_le_bytes());
        footer_body.extend_from_slice(&flags);
        out.extend_from_slice(&crc32(&footer_body).to_le_bytes());
        out.extend_from_slice(&footer_body);
        out.extend_from_slice(b"YZ");
        out
    }

    fn build_pbzx(chunks: &[(&[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"pbzx");
        out.extend_from_slice(&0x0100_0000u64.to_be_bytes());
        for &(raw, compress_xz) in chunks {
            let uncomp = raw.len() as u64;
            if compress_xz {
                let xz = wrap_xz(raw);
                assert_ne!(xz.len() as u64, uncomp);
                out.extend_from_slice(&uncomp.to_be_bytes());
                out.extend_from_slice(&(xz.len() as u64).to_be_bytes());
                out.extend_from_slice(&xz);
            } else {
                out.extend_from_slice(&uncomp.to_be_bytes());
                out.extend_from_slice(&uncomp.to_be_bytes());
                out.extend_from_slice(raw);
            }
        }
        out
    }

    fn build_xar(payload: &[u8], component_nested: bool) -> Vec<u8> {
        let heap_pad = 32usize;
        let payload_len = payload.len();
        let file_xml = format!(
            "<file id=\"1\"><name>Payload</name><type>file</type><data><offset>{heap_pad}</offset><length>{payload_len}</length><size>{payload_len}</size><encoding style=\"application/octet-stream\"/></data></file>"
        );
        let body = if component_nested {
            format!(
                "<file id=\"0\"><name>CLTools_macOSNMOS_SDK.pkg</name><type>directory</type>{file_xml}</file>"
            )
        } else {
            file_xml
        };
        let toc_xml =
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc>{body}</toc></xar>");
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(toc_xml.as_bytes()).unwrap();
        let toc_comp = enc.finish().unwrap();

        let mut xar = Vec::new();
        xar.extend_from_slice(b"xar!");
        xar.extend_from_slice(&28u16.to_be_bytes());
        xar.extend_from_slice(&1u16.to_be_bytes());
        xar.extend_from_slice(&(toc_comp.len() as u64).to_be_bytes());
        xar.extend_from_slice(&(toc_xml.len() as u64).to_be_bytes());
        xar.extend_from_slice(&1u32.to_be_bytes()); // sha1
        xar.extend_from_slice(&toc_comp);
        xar.resize(xar.len() + heap_pad, 0);
        xar.extend_from_slice(payload);
        xar
    }

    #[test]
    fn parse_catalog_orders_newest_first_prefers_nmos_and_deduplicates() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Products</key>
  <dict>
    <key>052-59890</key>
    <dict>
      <key>PostDate</key>
      <date>2024-03-05T21:14:36Z</date>
      <key>Packages</key>
      <array>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/14/48/052-59890/hash2024/CLTools_macOSLMOS_SDK.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/14/48/052-59890/hash2024/CLTools_macOSNMOS_SDK.pkg</string>
        </dict>
      </array>
    </dict>
    <key>140-17812</key>
    <dict>
      <key>Packages</key>
      <array>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_macOS_DevSDK_Remove_macOS14.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_Executables_Universal.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_macOS_SDK.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_macOSLMOS_SDK.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_macOSNMOS_SDK.pkg</string>
        </dict>
      </array>
      <key>PostDate</key>
      <date>2026-06-26T16:11:21Z</date>
    </dict>
    <key>082-41241-dup</key>
    <dict>
      <key>Packages</key>
      <array>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/33/19/140-17812/hash2026/CLTools_macOSNMOS_SDK.pkg</string>
        </dict>
        <dict>
          <key>URL</key>
          <string>https://swcdn.apple.com/content/downloads/52/01/082-41241/hash2025/CLTools_macOSNMOS_SDK.pkg</string>
        </dict>
      </array>
      <key>PostDate</key>
      <date>2025-05-28T17:21:50Z</date>
    </dict>
  </dict>
</dict>
</plist>"#;

        let pkgs = parse_catalog(xml);
        let summary: Vec<(&str, &str)> = pkgs
            .iter()
            .map(|p| (p.hash_id.as_str(), p.package_name.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("hash2026", "CLTools_macOSNMOS_SDK"),
                ("hash2026", "CLTools_macOSLMOS_SDK"),
                ("hash2026", "CLTools_macOS_SDK"),
                ("hash2025", "CLTools_macOSNMOS_SDK"),
                ("hash2024", "CLTools_macOSNMOS_SDK"),
                ("hash2024", "CLTools_macOSLMOS_SDK"),
            ]
        );

        let full_only: Vec<(&str, &str)> = filter_full_sdk_candidates(&pkgs)
            .into_iter()
            .map(|p| (p.hash_id.as_str(), p.package_name.as_str()))
            .collect();
        assert!(!full_only.contains(&("hash2026", "CLTools_macOS_SDK")));
        assert_eq!(full_only[0], ("hash2026", "CLTools_macOSNMOS_SDK"));
    }

    #[test]
    fn extract_pkg_sdk_xar_pbzx_xz_and_raw_chunks_with_symlinks() {
        let mut cpio = Vec::new();
        push_cpio_odc(&mut cpio, "./Library", S_IFDIR | 0o755, b"");
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/usr/bin/outside",
            S_IFREG | 0o755,
            b"do-not-extract",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
            S_IFLNK | 0o755,
            b"MacOSX15.0.sdk",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk",
            S_IFDIR | 0o755,
            b"",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/SDKSettings.json",
            S_IFREG | 0o644,
            br#"{"Version":"15.0","CanonicalName":"macosx15.0"}"#,
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/usr/include/stdio.h",
            S_IFREG | 0o644,
            b"int printf(const char *, ...);\n",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/System/Library/Frameworks/CoreFoundation.framework/Versions/A/Headers/CoreFoundation.h",
            S_IFREG | 0o644,
            b"#define CF_VERSION 15\n",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/System/Library/Frameworks/CoreFoundation.framework/Versions/Current",
            S_IFLNK | 0o755,
            b"A",
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/System/Library/Frameworks/CoreFoundation.framework/Headers",
            S_IFLNK | 0o755,
            b"Versions/Current/Headers",
        );
        push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");

        // Split the CPIO stream mid-archive across one XZ chunk and one raw chunk.
        let split = cpio.len() / 2;
        let pbzx = build_pbzx(&[(&cpio[..split], true), (&cpio[split..], false)]);
        let pkg = build_xar(&pbzx, false);

        // Verify probe sees version 15.0 right from the payload head.
        assert_eq!(
            probe_sdk_version_from_payload_head(&pbzx, "application/octet-stream").unwrap(),
            Some("15.0".to_string())
        );

        let out = temp_test_dir("e2e-odc");
        extract_pkg_sdk(&pkg, &out).unwrap();

        assert_eq!(darwin_sdk_version(&out).unwrap(), "15.0");
        assert_eq!(
            fs::read_to_string(out.join("usr/include/stdio.h")).unwrap(),
            "int printf(const char *, ...);\n"
        );
        let cf_via_symlink =
            out.join("System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.h");
        assert_eq!(
            fs::read_to_string(&cf_via_symlink).unwrap(),
            "#define CF_VERSION 15\n"
        );
        #[cfg(unix)]
        {
            let cur =
                out.join("System/Library/Frameworks/CoreFoundation.framework/Versions/Current");
            assert_eq!(fs::read_link(&cur).unwrap(), Path::new("A"));
            let hdrs = out.join("System/Library/Frameworks/CoreFoundation.framework/Headers");
            assert_eq!(
                fs::read_link(&hdrs).unwrap(),
                Path::new("Versions/Current/Headers")
            );
        }
        assert!(!out.join("usr/bin/outside").exists());
        assert!(!out.join("Library").exists());

        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn extract_pkg_sdk_supports_component_xar_gzip_payload_and_newc_cpio() {
        let mut cpio = Vec::new();
        push_cpio_newc(
            &mut cpio,
            "Library/Developer/CommandLineTools/SDKs/MacOSX14.5.sdk",
            S_IFDIR | 0o755,
            b"",
        );
        push_cpio_newc(
            &mut cpio,
            "Library/Developer/CommandLineTools/SDKs/MacOSX14.5.sdk/SDKSettings.json",
            S_IFREG | 0o644,
            br#"{"Version":"14.5"}"#,
        );
        push_cpio_newc(
            &mut cpio,
            "Library/Developer/CommandLineTools/SDKs/MacOSX14.5.sdk/usr/lib/libSystem.tbd",
            S_IFREG | 0o644,
            b"--- !tapi-tbd\n",
        );
        push_cpio_newc(&mut cpio, "TRAILER!!!", 0, b"");

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&cpio).unwrap();
        let gz_payload = gz.finish().unwrap();
        let pkg = build_xar(&gz_payload, true);

        let out = temp_test_dir("newc-gz");
        extract_pkg_sdk(&pkg, &out).unwrap();
        assert_eq!(darwin_sdk_version(&out).unwrap(), "14.5");
        assert_eq!(
            fs::read_to_string(out.join("usr/lib/libSystem.tbd")).unwrap(),
            "--- !tapi-tbd\n"
        );
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn extract_pkg_sdk_rejects_path_traversal_and_escaping_symlinks() {
        // 1. Entry with `..` path traversal
        let mut cpio = Vec::new();
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/../../escape.txt",
            S_IFREG | 0o644,
            b"pwn",
        );
        push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");
        let pkg = build_xar(&build_pbzx(&[(&cpio, false)]), false);
        let out = temp_test_dir("traversal");
        let err = extract_pkg_sdk(&pkg, &out).unwrap_err();
        assert!(
            err.to_string().contains("unsafe path"),
            "unexpected error: {err:#}"
        );
        let _ = fs::remove_dir_all(&out);

        // 2. Entry with absolute path
        let mut cpio = Vec::new();
        push_cpio_odc(&mut cpio, "/etc/passwd", S_IFREG | 0o644, b"pwn");
        push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");
        let pkg = build_xar(&build_pbzx(&[(&cpio, false)]), false);
        let out = temp_test_dir("abs");
        let err = extract_pkg_sdk(&pkg, &out).unwrap_err();
        assert!(
            err.to_string().contains("unsafe absolute path"),
            "unexpected error: {err:#}"
        );
        let _ = fs::remove_dir_all(&out);

        // 3. Symlink escaping out of SDK root
        let mut cpio = Vec::new();
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/SDKSettings.json",
            S_IFREG | 0o644,
            br#"{"Version":"15.0"}"#,
        );
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX15.0.sdk/usr/badlink",
            S_IFLNK | 0o755,
            b"../../outside",
        );
        push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");
        let pkg = build_xar(&build_pbzx(&[(&cpio, false)]), false);
        let out = temp_test_dir("escape-symlink");
        let err = extract_pkg_sdk(&pkg, &out).unwrap_err();
        assert!(
            err.to_string().contains("escaping symlink"),
            "unexpected error: {err:#}"
        );
        let _ = fs::remove_dir_all(&out);
    }

    #[test]
    fn probe_ignores_symlink_stub_package() {
        let mut cpio = Vec::new();
        push_cpio_odc(
            &mut cpio,
            "./Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
            S_IFLNK | 0o755,
            b"MacOSX26.5.sdk",
        );
        push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");
        let pbzx = build_pbzx(&[(&cpio, true)]);
        assert_eq!(
            probe_sdk_version_from_payload_head(&pbzx, "application/octet-stream").unwrap(),
            None
        );
    }

    #[test]
    fn sdk_version_matching_accepts_major_exact_and_sdk_name() {
        assert_eq!(normalize_sdk_version("MacOSX15.4.sdk"), "15.4");
        assert_eq!(normalize_sdk_version(" 15 "), "15");
        assert!(sdk_version_matches("15.4", "15.4"));
        assert!(sdk_version_matches("15.4", "15"));
        assert!(!sdk_version_matches("15.4", "1"));
        assert!(!sdk_version_matches("15.4", "15.5"));
    }

    #[test]
    #[ignore = "requires live network access to Apple's swscan/swcdn servers"]
    fn live_catalog_and_range_probe_smoke_test() {
        let pkgs = list_catalog(DEFAULT_CATALOG_URL).unwrap();
        assert!(
            !pkgs.is_empty(),
            "expected macOS SDK packages in Apple catalog"
        );
        let candidates = filter_full_sdk_candidates(&pkgs);
        assert!(!candidates.is_empty());
        let agent = http_agent();
        let ver = probe_sdk_version(&agent, &candidates[0].url).unwrap();
        assert!(
            ver.as_deref().is_some_and(|v| v.contains('.')),
            "expected dotted macOS SDK version from {}, got {ver:?}",
            candidates[0].url
        );
    }

    #[test]
    #[ignore = "downloads a ~55 MiB Apple SDK .pkg over the network"]
    fn live_fetch_and_extract_real_apple_pkg() {
        let pkgs = list_catalog(DEFAULT_CATALOG_URL).unwrap();
        let candidates = filter_full_sdk_candidates(&pkgs);
        // Pick the smallest full SDK package in the newest product to exercise full extraction.
        let pkg = candidates
            .iter()
            .find(|p| p.package_name == "CLTools_macOSLMOS_SDK")
            .copied()
            .unwrap_or(candidates[0]);
        let agent = http_agent();
        let probed = probe_sdk_version(&agent, &pkg.url).unwrap().unwrap();
        let data = download::fetch(&pkg.url).unwrap();
        let out = temp_test_dir("live-extract");
        let res = extract_pkg_sdk(&data, &out);
        if let Err(e) = &res {
            let _ = fs::remove_dir_all(&out);
            panic!("failed to extract real Apple pkg {}: {e:#}", pkg.url);
        }
        let actual = darwin_sdk_version(&out).unwrap();
        assert_eq!(actual, probed);
        assert!(out.join("usr/include/stdio.h").is_file());
        assert!(out.join("usr/lib/libSystem.tbd").is_file());
        assert!(
            out.join("System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.h")
                .is_file()
        );
        let _ = fs::remove_dir_all(&out);
    }
}
