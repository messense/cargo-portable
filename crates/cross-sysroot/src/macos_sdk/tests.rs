use super::catalog::{
    filter_full_sdk_candidates, find_sdk_version_in_cpio_prefix, normalize_sdk_version,
    probe_sdk_version, probe_sdk_version_from_payload_head, sdk_version_matches,
};
use super::cpio::{S_IFDIR, S_IFLNK, S_IFREG, extract_cpio_sdk};
use super::pbzx::XZ_MAGIC;
use super::*;
use flate2::{Compression, Crc, write::GzEncoder, write::ZlibEncoder};
use std::fs;
use std::io::{self, Write};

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
    let toc_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><xar><toc>{body}</toc></xar>");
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

    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    extract_pkg_sdk(&pkg, out).unwrap();

    assert_eq!(darwin_sdk_version(out).unwrap(), "15.0");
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
        let cur = out.join("System/Library/Frameworks/CoreFoundation.framework/Versions/Current");
        assert_eq!(fs::read_link(&cur).unwrap(), Path::new("A"));
        let hdrs = out.join("System/Library/Frameworks/CoreFoundation.framework/Headers");
        assert_eq!(
            fs::read_link(&hdrs).unwrap(),
            Path::new("Versions/Current/Headers")
        );
    }
    assert!(!out.join("usr/bin/outside").exists());
    assert!(!out.join("Library").exists());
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

    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    extract_pkg_sdk(&pkg, out).unwrap();
    assert_eq!(darwin_sdk_version(out).unwrap(), "14.5");
    assert_eq!(
        fs::read_to_string(out.join("usr/lib/libSystem.tbd")).unwrap(),
        "--- !tapi-tbd\n"
    );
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
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    let err = extract_pkg_sdk(&pkg, out).unwrap_err();
    assert!(
        err.to_string().contains("unsafe path"),
        "unexpected error: {err:#}"
    );

    // 2. Entry with absolute path
    let mut cpio = Vec::new();
    push_cpio_odc(&mut cpio, "/etc/passwd", S_IFREG | 0o644, b"pwn");
    push_cpio_odc(&mut cpio, "TRAILER!!!", 0, b"");
    let pkg = build_xar(&build_pbzx(&[(&cpio, false)]), false);
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    let err = extract_pkg_sdk(&pkg, out).unwrap_err();
    assert!(
        err.to_string().contains("unsafe absolute path"),
        "unexpected error: {err:#}"
    );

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
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    let err = extract_pkg_sdk(&pkg, out).unwrap_err();
    assert!(
        err.to_string().contains("escaping symlink"),
        "unexpected error: {err:#}"
    );
}

#[test]
fn cpio_probe_accepts_a_complete_name_before_padding_or_payload() {
    for (append, header_len) in [push_cpio_odc, push_cpio_newc].into_iter().zip([76, 110]) {
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path();
        let mut buf = Vec::new();
        append(&mut buf, "skip", S_IFREG, b"abc");
        let start = buf.len();
        let name = "./Library/Developer/CommandLineTools/SDKs/MacOSX15.4.sdk";
        append(&mut buf, name, S_IFDIR, b"");
        let end = start + header_len + name.len() + 1;
        assert_eq!(
            find_sdk_version_in_cpio_prefix(&buf[..end]).as_deref(),
            Some("15.4")
        );
        for n in [start + 3, start + 10, end - 1] {
            assert_eq!(find_sdk_version_in_cpio_prefix(&buf[..n]), None);
            let err = extract_cpio_sdk(&buf[..n], out).unwrap_err();
            assert_eq!(
                err.downcast_ref::<io::Error>().unwrap().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        append(
            &mut buf,
            &format!("{name}/SDKSettings.json"),
            S_IFREG,
            b"{}",
        );
        extract_cpio_sdk(&buf[..], out).unwrap();
        assert_eq!(fs::read(out.join("SDKSettings.json")).unwrap(), b"{}");
    }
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
    let agent = http_agent().unwrap();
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
    let agent = http_agent().unwrap();
    let probed = probe_sdk_version(&agent, &pkg.url).unwrap().unwrap();
    let data = download::fetch(&pkg.url).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path();
    let res = extract_pkg_sdk(&data, out);
    if let Err(e) = &res {
        panic!("failed to extract real Apple pkg {}: {e:#}", pkg.url);
    }
    let actual = darwin_sdk_version(out).unwrap();
    assert_eq!(actual, probed);
    assert!(out.join("usr/include/stdio.h").is_file());
    assert!(out.join("usr/lib/libSystem.tbd").is_file());
    assert!(
        out.join("System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.h")
            .is_file()
    );
}
