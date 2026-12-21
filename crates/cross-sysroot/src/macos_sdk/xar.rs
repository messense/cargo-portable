//! Pure-Rust XAR header parsing, TOC decompression, and Payload discovery.

use std::io::Read;

use anyhow::{Context, Result, bail};
use flate2::read::ZlibDecoder;

use super::xml::{XmlCursor, XmlTag, extract_xml_attr};

const MAX_XAR_TOC_UNCOMPRESSED: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct XarHeader {
    pub(super) header_size: usize,
    pub(super) toc_compressed_len: usize,
    pub(super) toc_uncompressed_len: usize,
    pub(super) heap_offset: usize,
}

#[derive(Debug)]
pub(super) struct XarPayload {
    pub(super) offset: u64,
    pub(super) length: u64,
    pub(super) encoding: String,
}

pub(super) fn parse_xar_header(data: &[u8]) -> Result<XarHeader> {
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

pub(super) fn decompress_xar_toc(data: &[u8], hdr: &XarHeader) -> Result<String> {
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

pub(super) fn find_xar_payloads(toc_xml: &str) -> Result<Vec<XarPayload>> {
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
