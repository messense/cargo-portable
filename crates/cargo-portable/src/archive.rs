//! `ar` and `ranlib` drivers, written in Rust so no binutils or llvm-ar is
//! needed. They cover what cc-rs, cmake and autotools use: `crs`, `rcs`,
//! `cq`, `q`, `r`, `s`, `t`, `x`, `d`, and plain `ranlib lib.a`.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use cross_sysroot::{Libc, ar};

use crate::wrapper::Config;

fn kind(config: &Config) -> ar::Kind {
    match config.target.libc {
        Libc::Darwin => ar::Kind::Darwin,
        Libc::Msvc => ar::Kind::Coff,
        _ => ar::Kind::Gnu,
    }
}

pub fn ar(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    // CMake passes long member lists in @response files.
    let args = crate::link::expand_response_files(args)?;
    if config.target.libc == Libc::Msvc
        && let Some(out) = args.iter().find_map(|a| {
            let lower = a.to_ascii_lowercase();
            (lower.starts_with("-out:") || lower.starts_with("/out:")).then(|| &a[5..])
        })
    {
        return lib(config, Path::new(out), &args);
    }
    // Skip llvm-ar style options such as --format=gnu or -D before the op.
    let mut it = args
        .iter()
        .filter(|a| !a.starts_with("--") && *a != "-D" && *a != "-U");
    let ops = it
        .next()
        .context("usage: ar <operation>[modifiers] archive [files...]")?;
    let ops = ops.trim_start_matches('-');
    let archive = it.next().context("ar: missing archive name")?;
    let files: Vec<&String> = it.collect();
    let path = Path::new(archive);
    let existing = || -> Result<Vec<(String, Vec<u8>)>> {
        if path.exists() {
            ar::read(path)
        } else {
            Ok(vec![])
        }
    };

    let op = ops.chars().find(|c| "rqdtxsm".contains(*c)).unwrap_or('s');
    match op {
        'r' | 'q' => {
            let mut members = existing()?;
            for f in files {
                let name = Path::new(f)
                    .file_name()
                    .context("bad member path")?
                    .to_string_lossy()
                    .into_owned();
                let data = fs::read(f).with_context(|| format!("ar: {f}"))?;
                match members.iter_mut().find(|m| op == 'r' && m.0 == name) {
                    Some(m) => m.1 = data,
                    None => members.push((name, data)),
                }
            }
            ar::write(path, &members, kind(config))?;
        }
        'd' => {
            let mut members = existing()?;
            members.retain(|m| !files.contains(&&m.0));
            ar::write(path, &members, kind(config))?;
        }
        't' => {
            for (name, _) in ar::read(path)? {
                println!("{name}");
            }
        }
        'x' => {
            for (name, data) in ar::read(path)? {
                if files.is_empty() || files.iter().any(|f| **f == name) {
                    // Members are plain file names; refuse any path.
                    if Path::new(&name).file_name() != Some(name.as_ref()) {
                        bail!("ar: refusing to extract member `{name}`");
                    }
                    fs::write(&name, data)?;
                }
            }
        }
        's' => ar::write(path, &existing()?, kind(config))?,
        _ => bail!("ar: unsupported operation `{ops}`"),
    }
    Ok(ExitCode::SUCCESS)
}

/// `lib.exe -out:<archive> [options] <inputs>`, the form cc-rs uses for
/// MSVC targets with any archiver not named `llvm-ar`. Inputs are objects
/// and archives, whose members are added, as when cc-rs passes the
/// archive it is appending to. Options start with `-`, or with `/` (and do
/// not name an existing file, since Unix paths start with `/` too).
fn lib(config: &Config, out: &Path, args: &[String]) -> Result<ExitCode> {
    let inputs = args
        .iter()
        .filter(|a| !a.starts_with('-') && (!a.starts_with('/') || Path::new(a).is_file()));
    combine(out, inputs, kind(config))
}

/// Linux fallback for `xcrun libtool -static` on single-architecture inputs.
#[cfg(target_os = "linux")]
pub fn libtool(args: Vec<OsString>) -> Result<ExitCode> {
    let args = crate::link::expand_response_files(args)?;
    let mut args = args.iter();
    let mut out = None;
    let mut inputs = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => {
                anyhow::ensure!(out.is_none(), "libtool: multiple outputs");
                out = Some(args.next().context("libtool: missing argument to -o")?);
            }
            "-no_warning_for_no_symbols" => {}
            flag if flag.starts_with('-') => {
                bail!("libtool: install llvm-libtool-darwin for `{flag}`")
            }
            _ => inputs.push(arg),
        }
    }
    anyhow::ensure!(!inputs.is_empty(), "libtool: no inputs");
    let out = out.context("libtool: missing -o output")?;
    combine(Path::new(out), inputs, ar::Kind::Darwin)
}

fn combine<'a>(
    out: &Path,
    inputs: impl IntoIterator<Item = &'a String>,
    kind: ar::Kind,
) -> Result<ExitCode> {
    let mut members = Vec::new();
    for a in inputs {
        let path = Path::new(a);
        let data = fs::read(path).with_context(|| format!("lib: {a}"))?;
        if data.starts_with(b"!<arch>\n") {
            members.extend(ar::read(path)?);
        } else {
            let name = path.file_name().context("bad member path")?;
            members.push((name.to_string_lossy().into_owned(), data));
        }
    }
    if kind == ar::Kind::Darwin {
        use object::Object;
        let mut arch = None;
        for (name, data) in &members {
            let file = object::File::parse(data.as_slice())
                .with_context(|| format!("libtool: expected a thin Mach-O object: {name}"))?;
            anyhow::ensure!(
                file.format() == object::BinaryFormat::MachO
                    && file.kind() == object::ObjectKind::Relocatable,
                "libtool: expected a Mach-O object: {name}"
            );
            anyhow::ensure!(
                *arch.get_or_insert(file.architecture()) == file.architecture(),
                "libtool: install llvm-libtool-darwin for multiple architectures"
            );
        }
    }
    ar::write(out, &members, kind)?;
    Ok(ExitCode::SUCCESS)
}

/// Rewrite each archive with a fresh symbol index.
pub fn ranlib(config: &Config, args: Vec<OsString>) -> Result<ExitCode> {
    for a in crate::link::expand_response_files(args)?
        .iter()
        .filter(|a| !a.starts_with('-'))
    {
        let path = Path::new(a);
        ar::write(path, &ar::read(path)?, kind(config))?;
    }
    Ok(ExitCode::SUCCESS)
}
