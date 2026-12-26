//! `ar` and `ranlib` drivers, written in Rust so no binutils or llvm-ar is
//! needed. They cover what cc-rs, cmake and autotools use: `crs`, `rcs`,
//! `cq`, `q`, `r`, `s`, `t`, `x`, `d`, and plain `ranlib lib.a`.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use cross_sysroot::{Libc, ar};

mod format;
use crate::{Tool, wrapper::Config};
use format::Format;

pub(crate) fn is_bitcode(data: &[u8]) -> bool {
    data.starts_with(b"BC\xc0\xde") || data.starts_with(b"\xde\xc0\x17\x0b")
}

fn probe(tool: &str, args: &[String]) -> bool {
    let [arg] = args else { return false };
    match arg.as_str() {
        // Meson recognizes GNU ar and checks its help for optional modifiers.
        "--version" | "-V" => println!(
            "cargo-portable {tool} {} (GNU {tool} compatible)",
            env!("CARGO_PKG_VERSION")
        ),
        "--help" | "-h" if tool == "ar" => {
            println!("usage: ar <r|q|d|t|x|s>[csDUv] <archive> [files...]")
        }
        "--help" | "-h" => println!("usage: ranlib <archive>..."),
        _ => return false,
    }
    true
}

fn target_kind(libc: Libc) -> ar::Kind {
    match libc {
        Libc::Darwin => ar::Kind::Darwin,
        Libc::Msvc => ar::Kind::Coff,
        _ => ar::Kind::Gnu,
    }
}

pub(crate) fn wrapper(config: &Config, tool: Tool, args: Vec<OsString>) -> Result<ExitCode> {
    let kind = target_kind(config.target.libc);
    let args = crate::link::expand_response_files(args)?;
    if probe(tool.as_str(), &args) {
        return Ok(ExitCode::SUCCESS);
    }
    if tool == Tool::Ranlib {
        return ranlib(Format::Pinned(kind), &args);
    }
    if kind == ar::Kind::Coff && args.iter().any(|a| output(a).is_some()) {
        return lib(Format::Pinned(kind), &args);
    }
    ar(Format::Pinned(kind), &args)
}

pub fn standalone(tool: &str, args: Vec<OsString>) -> Result<ExitCode> {
    run(tool, args, None)
}

pub(crate) fn prefixed(spec: &str, tool: Tool, args: Vec<OsString>) -> Result<ExitCode> {
    let spec = crate::cc::canonical(spec)?;
    let kind = if crate::ios::matches_spec(&spec) {
        crate::ios::Target::parse(&spec)?;
        ar::Kind::Darwin
    } else {
        target_kind(crate::Target::parse(&spec)?.libc)
    };
    run(tool.as_str(), args, Some(kind))
}

fn run(tool: &str, args: Vec<OsString>, inferred: Option<ar::Kind>) -> Result<ExitCode> {
    if tool == "dlltool" {
        return crate::dlltool::run(args);
    }
    let args = crate::link::expand_response_files(args)?;
    if tool == "lib" {
        return lib(Format::Standalone(Some(ar::Kind::Coff)), &args);
    }
    if matches!(tool, "ar" | "ranlib") && probe(tool, &args) {
        return Ok(ExitCode::SUCCESS);
    }
    let mut kind = None;
    let mut rest = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--format" || a.starts_with("--format=") {
            ensure!(kind.is_none(), "pass --format only once");
            let value = a
                .strip_prefix("--format=")
                .map(str::to_owned)
                .or_else(|| it.next())
                .context("missing --format value")?;
            kind = Some(match value.as_str() {
                "gnu" => ar::Kind::Gnu,
                "darwin" => ar::Kind::Darwin,
                "coff" => ar::Kind::Coff,
                _ => bail!("unsupported archive format `{value}`"),
            });
        } else if a != "-D" && a != "-U" {
            ensure!(
                !a.starts_with("--") && (tool == "ar" && rest.is_empty() || !a.starts_with('-')),
                "{tool}: unsupported option `{a}`"
            );
            rest.push(a);
        }
    }
    ensure!(
        inferred.is_none() || kind.is_none() || inferred == kind,
        "--format conflicts with target prefix"
    );
    let kind = kind.or(inferred);
    match tool {
        "ar" => ar(Format::Standalone(kind), &rest),
        "ranlib" => {
            ensure!(!rest.is_empty(), "ranlib: missing archive name");
            ranlib(Format::Standalone(kind), &rest)
        }
        _ => bail!("unknown archive tool `{tool}`"),
    }
}

fn ar(mut format: Format, args: &[String]) -> Result<ExitCode> {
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
    let standalone = matches!(format, Format::Standalone(_));
    let op = if standalone {
        let mut actions = ops.chars().filter(|c| "rqdtx".contains(*c));
        let action = actions.next().or_else(|| ops.contains('s').then_some('s'));
        ensure!(
            actions.next().is_none() && ops.chars().all(|c| "rqdtxscDUv".contains(c)),
            "ar: unsupported operation `{ops}`"
        );
        action.context("ar: missing operation")?
    } else {
        // Meson uses `csr`: s modifies r, even when it precedes it.
        ops.chars().find(|c| "rqdtxm".contains(*c)).unwrap_or('s')
    };
    let mut members = if (matches!(op, 'r' | 'q') || !standalone && matches!(op, 's' | 'd'))
        && !path.try_exists()?
    {
        vec![]
    } else {
        format.read(path)?
    };
    match op {
        'r' | 'q' => {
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
            format.write(path, &members)?;
        }
        'd' => {
            members.retain(|m| !files.contains(&&m.0));
            format.write(path, &members)?;
        }
        't' => {
            for (name, _) in members {
                if files.is_empty() || files.contains(&&name) {
                    println!("{name}");
                }
            }
        }
        'x' => {
            for (name, data) in members {
                if files.is_empty() || files.iter().any(|f| **f == name) {
                    // Members are plain file names; refuse any path.
                    if Path::new(&name).file_name() != Some(name.as_ref()) {
                        bail!("ar: refusing to extract member `{name}`");
                    }
                    if standalone {
                        use std::io::Write;
                        fs::File::create_new(&name)
                            .with_context(|| format!("ar: extracting {name}"))?
                            .write_all(&data)?;
                    } else {
                        fs::write(&name, data)?;
                    }
                }
            }
        }
        's' => format.write(path, &members)?,
        _ => bail!("ar: unsupported operation `{ops}`"),
    }
    Ok(ExitCode::SUCCESS)
}

fn output(arg: &str) -> Option<&str> {
    let prefix = arg.get(..5)?;
    (prefix.eq_ignore_ascii_case("-out:") || prefix.eq_ignore_ascii_case("/out:"))
        .then(|| &arg[5..])
}

/// `lib.exe -out:<archive> [options] <inputs>`, the form cc-rs uses for
/// MSVC targets with any archiver not named `llvm-ar`. Inputs are objects
/// and archives, whose members are added, as when cc-rs passes the
/// archive it is appending to. Options start with `-`, or with `/` (and do
/// not name an existing file, since Unix paths start with `/` too).
fn lib(format: Format, args: &[String]) -> Result<ExitCode> {
    let mut out = None;
    let mut members = Vec::new();
    for a in args {
        if let Some(value) = output(a) {
            ensure!(
                !value.is_empty() && out.replace(Path::new(value)).is_none(),
                "lib: expected one /out:<archive>"
            );
            continue;
        }
        let path = Path::new(a);
        if a.starts_with('-') || a.starts_with('/') && !path.is_file() {
            ensure!(
                matches!(format, Format::Pinned(_)) || a[1..].eq_ignore_ascii_case("nologo"),
                "lib: unsupported option or missing file `{a}`"
            );
            continue;
        }
        let data = fs::read(path).with_context(|| format!("lib: {a}"))?;
        if data.starts_with(&object::archive::MAGIC) {
            members.extend(format.parse(&data).with_context(|| format!("lib: {a}"))?);
        } else {
            let name = path.file_name().context("bad member path")?;
            members.push((name.to_string_lossy().into_owned(), data));
        }
    }
    let out = out.context("lib: missing /out:<archive>")?;
    ensure!(
        !members.is_empty() || matches!(format, Format::Pinned(_)),
        "lib: missing inputs"
    );
    format.write(out, &members)?;
    Ok(ExitCode::SUCCESS)
}

/// Rewrite each archive with a fresh symbol index.
fn ranlib(format: Format, args: &[String]) -> Result<ExitCode> {
    for a in args.iter().filter(|a| !a.starts_with('-')) {
        let path = Path::new(a);
        let mut format = format;
        let members = format.read(path)?;
        format.write(path, &members)?;
    }
    Ok(ExitCode::SUCCESS)
}
