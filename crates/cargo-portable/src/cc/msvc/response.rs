//! rustc may put the linker selector in its UTF-16 response file. Keep
//! the other tokens quoted as written and never edit the caller's file.

use std::ffi::OsString;
use std::io::Write;

use anyhow::Result;
use tempfile::NamedTempFile;

use crate::link;

/// Keep rewritten files alive through the link. Process selectors in order
/// so --ld-path and -fuse-ld have the same precedence inside and outside @files.
pub(super) fn extract(
    args: &mut Vec<OsString>,
    selectors: &mut Vec<String>,
    mut inputs: Option<&mut Vec<String>>,
) -> Result<Vec<NamedTempFile>> {
    let mut files = Vec::new();
    for arg in args.iter_mut() {
        let Some(a) = arg.to_str() else {
            anyhow::ensure!(inputs.is_none(), "non-UTF-8 argument in locked MSVC link");
            continue;
        };
        if link::selects_linker(a) {
            selectors.push(a.to_owned());
        } else if let Some(path) = a.strip_prefix('@') {
            if let Some(file) = filter(path, selectors, inputs.as_deref_mut())? {
                *arg = OsString::from("@");
                arg.push(file.path());
                files.push(file);
            }
        } else if let Some(inputs) = &mut inputs {
            inputs.push(a.to_owned());
        }
    }
    args.retain(|a| !a.to_str().is_some_and(link::selects_linker));
    Ok(files)
}

pub(super) fn words(text: &str) -> impl Iterator<Item = &str> {
    // In Windows quoting only an even run of backslashes before a quote
    // changes whether whitespace separates arguments.
    let mut quoted = false;
    let mut escaped = false;
    text.trim_start_matches('\u{feff}')
        .split(move |c: char| {
            if c == '"' && !escaped {
                quoted = !quoted;
            }
            escaped = c == '\\' && !escaped;
            !quoted && c.is_ascii_whitespace()
        })
        .filter(|s| !s.is_empty())
}

fn filter(
    path: &str,
    selectors: &mut Vec<String>,
    mut inputs: Option<&mut Vec<String>>,
) -> Result<Option<NamedTempFile>> {
    let text = link::response_text(path)?;
    if inputs.is_none()
        && !text.contains("-fuse-ld=")
        && !text.contains("--ld-path=")
        && !text.contains("-flavor")
    {
        return Ok(None);
    }
    let words: Vec<_> = words(&text).collect();
    let (words, mut changed) = match words.as_slice() {
        [f, l, rest @ ..] if f.trim_matches('"') == "-flavor" && l.trim_matches('"') == "link" => {
            (rest, true)
        }
        rest => (rest, false),
    };
    let mut body = String::new();
    for raw in words {
        let arg = raw.trim_matches('"');
        if link::selects_linker(arg) {
            selectors.push(arg.replace('"', ""));
            changed = true;
        } else {
            if let Some(inputs) = &mut inputs {
                inputs.push(raw.replace('"', ""));
            }
            body.push_str(raw);
            body.push('\n');
        }
    }
    if !changed {
        return Ok(None);
    }
    let mut file = NamedTempFile::new()?;
    file.write_all(body.as_bytes())?;
    Ok(Some(file))
}
