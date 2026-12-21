//! Apple Software Update catalog parsing, candidate ranking, and range-request version probing.

use std::collections::HashSet;
use std::io::Read;

use anyhow::{Context, Result};
use flate2::read::{GzDecoder, ZlibDecoder};

use super::pbzx::XZ_MAGIC;
use super::xar::{decompress_xar_toc, find_xar_payloads, parse_xar_header};
use super::xml::{XmlCursor, XmlTag, xml_unescape};
use super::{S_IFDIR, S_IFMT, cpio, split_sdk_entry, strip_leading_dot_slash};
use crate::{cache, download};

/// Apple's public merged macOS Software Update catalog URL.
pub const DEFAULT_CATALOG_URL: &str = "https://swscan.apple.com/content/catalogs/others/index-26-15-14-13-12-10.16-10.15-10.14-10.13-10.12-10.11-10.10-10.9-mountainlion-lion-snowleopard-leopard.merged-1.sucatalog";

const PROBE_HEADER_BYTES: u64 = 16 * 1024;
// An LZMA2 compressed chunk is at most 64 KiB (`u16::MAX + 1`); 96 KiB covers
// the PBZX + XZ block header + full first LZMA2 chunk so `XzReader` can decode it.
const PROBE_PAYLOAD_BYTES: u64 = 96 * 1024;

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

/// Skip modern `CLTools_macOS_SDK.pkg` symlink stubs when the same build
/// (`hash_id`) also provides `CLTools_macOSNMOS_SDK` or `CLTools_macOSLMOS_SDK`.
pub(super) fn filter_full_sdk_candidates(packages: &[SdkPackage]) -> Vec<&SdkPackage> {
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

pub(super) fn normalize_sdk_version(raw: &str) -> String {
    let s = raw.trim();
    let s = s.strip_prefix("MacOSX").unwrap_or(s);
    let s = s.strip_suffix(".sdk").unwrap_or(s);
    s.to_string()
}

pub(super) fn sdk_version_matches(actual: &str, requested: &str) -> bool {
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
pub(super) fn probe_sdk_version(agent: &ureq::Agent, url: &str) -> Result<Option<String>> {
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

pub(super) fn probe_sdk_version_from_payload_head(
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
pub(super) fn find_sdk_version_in_cpio_prefix(mut buf: &[u8]) -> Option<String> {
    while let Some(header) = cpio::read_header(&mut buf).ok()? {
        let raw = buf.get(..header.namesize)?;
        let trimmed_nul = raw.strip_suffix(&[0]).unwrap_or(raw);
        let name = std::str::from_utf8(trimmed_nul).ok()?;
        if name == "TRAILER!!!" {
            break;
        }
        if (header.mode & S_IFMT) == S_IFDIR
            && let Some((sdk_dir, _)) = split_sdk_entry(strip_leading_dot_slash(name))
            && let Some(ver) = sdk_dir
                .strip_prefix("MacOSX")
                .and_then(|s| s.strip_suffix(".sdk"))
            && !ver.is_empty()
        {
            return Some(ver.to_string());
        }

        buf = buf.get(header.namesize + header.name_pad..)?;
        buf = buf.get(usize::try_from(header.filesize + header.data_pad).ok()?..)?;
    }
    None
}
