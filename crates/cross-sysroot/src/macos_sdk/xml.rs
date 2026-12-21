//! Minimal zero-dependency XML scanner for Apple plist & XAR TOC XML.

pub(super) enum XmlTag<'a> {
    Open {
        name: &'a str,
        attrs: &'a str,
        self_closing: bool,
    },
    Close(&'a str),
}

pub(super) struct XmlCursor<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> XmlCursor<'a> {
    pub(super) fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    pub(super) fn next_tag(&mut self) -> Option<XmlTag<'a>> {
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

    pub(super) fn read_text_until_close(&mut self, tag: &str) -> &'a str {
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

pub(super) fn extract_xml_attr<'a>(attrs: &'a str, key: &str) -> Option<&'a str> {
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

pub(super) fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}
