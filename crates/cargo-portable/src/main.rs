//! `cargo portable`: cross compile with only the rustup toolchain (and a
//! stock clang for C/C++). The same executable is the `cc`, `c++`, `ar` and
//! `ranlib` driver, chosen by the name it is invoked as.

mod archive;
mod cc;
mod link;
mod wrapper;

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{Context, Result, bail};
use cross_sysroot::{Libc, Target, Toolchain};

const USAGE: &str = "\
cargo-portable: cross compile Rust with only rustup (and clang for C/C++)

usage:
  cargo portable <build|check|clippy|test|run|rustc|doc|install> --target <target> [cargo args]
  cargo portable env --target <target> [--shell sh|fish|powershell]
  cargo portable sysroot --target <target>

targets: <arch>-unknown-linux-gnu[.<glibc version>], <arch>-unknown-linux-musl,
         <arch>-apple-darwin, x86_64-pc-windows-gnu,
         universal2-apple-darwin (builds both macOS targets; `build` merges
         them into target/universal2-apple-darwin)
";

/// Builds for both macOS architectures, then merges them with `lipo`.
const UNIVERSAL2: &str = "universal2-apple-darwin";

const CARGO_COMMANDS: &[&str] = &[
    "build", "b", "check", "c", "clippy", "test", "t", "run", "r", "rustc", "doc", "install",
    "bench",
];

fn main() -> ExitCode {
    match real_main() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cargo-portable: error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn real_main() -> Result<ExitCode> {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    let argv0 = PathBuf::from(args.remove(0));
    let name = argv0
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if wrapper::TOOLS.contains(&name.as_str()) {
        // Resolve the wrapper directory from the link itself, not its target.
        let dir = argv0
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let config = wrapper::Config::read(dir)?;
        return match name.as_str() {
            "cc" => cc::run(&config, args, false),
            "c++" => cc::run(&config, args, true),
            "ar" => archive::ar(&config, args),
            _ => archive::ranlib(&config, args),
        };
    }

    // `cargo portable ...` passes "portable" as the first argument.
    if args.first().is_some_and(|a| a == "portable") {
        args.remove(0);
    }
    let mut args: Vec<String> = args
        .into_iter()
        .map(|a| {
            a.into_string()
                .map_err(|a| anyhow::anyhow!("non-UTF-8 argument {a:?}"))
        })
        .collect::<Result<_>>()?;
    let Some(cmd) = (!args.is_empty()).then(|| args.remove(0)) else {
        eprint!("{USAGE}");
        return Ok(ExitCode::FAILURE);
    };
    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            print!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        "-V" | "--version" => {
            println!("cargo-portable {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        "env" => print_env(args),
        "sysroot" => {
            let (targets, _, _) = take_targets(&args)?;
            let tc = Toolchain::detect()?;
            for t in targets {
                let sr = cross_sysroot::prepare(&tc, &t)?;
                match sr.dir {
                    Some(d) => println!("{}", d.display()),
                    None => println!(
                        "{}",
                        tc.target_libdir(&t.triple).join("self-contained").display()
                    ),
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        c if CARGO_COMMANDS.contains(&c) => run_cargo(c, args),
        other => bail!("unknown command `{other}`\n\n{USAGE}"),
    }
}

/// Pull every `--target X` / `--target=X` out of the cargo arguments, and
/// whether one of them was universal2.
fn take_targets(args: &[String]) -> Result<(Vec<Target>, Vec<String>, bool)> {
    let (mut specs, mut rest) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            rest.push(a.clone());
            rest.extend(it.by_ref().cloned());
            break;
        } else if a == "--target" {
            specs.push(it.next().context("--target needs a value")?.as_str());
        } else if let Some(v) = a.strip_prefix("--target=") {
            specs.push(v);
        } else {
            rest.push(a.clone());
        }
    }
    if specs.is_empty() {
        bail!("pass --target, for example --target aarch64-unknown-linux-gnu.2.17");
    }
    let universal = specs.contains(&UNIVERSAL2);
    let mut targets: Vec<Target> = Vec::new();
    for spec in specs {
        let expanded = if spec == UNIVERSAL2 {
            vec!["aarch64-apple-darwin", "x86_64-apple-darwin"]
        } else {
            vec![spec]
        };
        for s in expanded {
            let t = Target::parse(s)?;
            if !targets.iter().any(|x| x.triple == t.triple) {
                targets.push(t);
            }
        }
    }
    Ok((targets, rest, universal))
}

/// The value of `--manifest-path` among cargo's arguments.
fn manifest_path(args: &[String]) -> Option<String> {
    let mut it = args.iter().take_while(|a| *a != "--");
    while let Some(a) = it.next() {
        if a == "--manifest-path" {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix("--manifest-path=") {
            return Some(v.to_string());
        }
    }
    None
}

fn cargo() -> OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into())
}

/// The cargo target directory, where the wrapper links live.
fn target_dir(manifest: Option<&str>) -> Result<PathBuf> {
    if let Some(d) = std::env::var_os("CARGO_TARGET_DIR") {
        return Ok(std::path::absolute(PathBuf::from(d))?);
    }
    let mut cmd = Command::new(cargo());
    cmd.args(["metadata", "--no-deps", "--format-version", "1"]);
    if let Some(m) = manifest {
        cmd.args(["--manifest-path", m]);
    }
    let out = cmd.output().context("failed to run `cargo metadata`")?;
    if !out.status.success() {
        bail!(
            "`cargo metadata` failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let json = String::from_utf8(out.stdout)?;
    json_string_field(&json, "target_directory")
        .map(PathBuf::from)
        .context("`cargo metadata` printed no target_directory")
}

/// Read a top-level string field from cargo's JSON without a JSON parser.
fn json_string_field(json: &str, key: &str) -> Option<String> {
    let start = json.find(&format!("\"{key}\":\""))? + key.len() + 4;
    json_string(&json[start..]).map(|(s, _)| s)
}

/// Read a string array field, such as a cargo artifact's "filenames".
fn json_string_array(json: &str, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(start) = json.find(&format!("\"{key}\":[")) else {
        return out;
    };
    let mut rest = &json[start + key.len() + 4..];
    while let Some(s) = rest.strip_prefix('"') {
        let Some((v, after)) = json_string(s) else {
            break;
        };
        out.push(v);
        rest = after.strip_prefix(',').unwrap_or(after);
    }
    out
}

/// Decode the JSON string starting just after its opening quote; returns it
/// and the text after its closing quote.
fn json_string(json: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = json.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some((out, chars.as_str())),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                c => out.push(c),
            },
            c => out.push(c),
        }
    }
    None
}

/// Everything plain cargo needs to build for `targets`.
struct Setup {
    env: Vec<(String, String)>,
    rustflags: Vec<String>,
}

fn setup(tc: &Toolchain, targets: &[Target], wrapper_root: &Path) -> Result<Setup> {
    let mut env = Vec::new();
    let mut rustflags = Vec::new();
    for t in targets {
        let sysroot = cross_sysroot::prepare(tc, t)?;
        let dir = wrapper_root.join(t.spec());
        let config = wrapper::Config::new(tc, &sysroot);
        wrapper::create(&dir, &config)?;
        let exe = |tool: &str| {
            dir.join(if cfg!(windows) {
                format!("{tool}.exe")
            } else {
                tool.to_string()
            })
            .display()
            .to_string()
        };
        let upper = t.triple.to_uppercase().replace(['-', '.'], "_");
        let lower = t.triple.replace('-', "_");
        env.push((format!("CARGO_TARGET_{upper}_LINKER"), exe("cc")));
        env.push((format!("CC_{lower}"), exe("cc")));
        env.push((format!("CXX_{lower}"), exe("c++")));
        env.push((format!("AR_{lower}"), exe("ar")));
        env.push((format!("RANLIB_{lower}"), exe("ranlib")));
        // We build and ship libc++ for every target.
        env.push((format!("CXXSTDLIB_{lower}"), "c++".into()));
        match t.libc {
            Libc::Musl | Libc::Mingw => rustflags.push("-Clink-self-contained=yes".to_string()),
            Libc::Darwin if std::env::var_os("SDKROOT").is_none() => {
                // Use the generated SDK on every host. Otherwise rustc asks
                // xcrun, which fails off macOS, and on macOS picks Xcode's
                // SDK, whose .tbd files rust-lld may not be able to read.
                // A user-set SDKROOT (needed for frameworks) wins.
                env.push((
                    "SDKROOT".into(),
                    sysroot.dir.as_ref().unwrap().display().to_string(),
                ));
            }
            _ => {}
        }
    }
    rustflags.dedup();
    Ok(Setup { env, rustflags })
}

/// Existing rustflags from the environment, which ours are appended to.
fn existing_rustflags() -> Vec<String> {
    if let Ok(v) = std::env::var("CARGO_ENCODED_RUSTFLAGS") {
        return v
            .split('\x1f')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    if let Ok(v) = std::env::var("RUSTFLAGS") {
        return v.split_whitespace().map(String::from).collect();
    }
    Vec::new()
}

fn run_cargo(cmd: &str, args: Vec<String>) -> Result<ExitCode> {
    let (targets, rest, universal) = take_targets(&args)?;
    let tc = Toolchain::detect()?;
    let root = target_dir(manifest_path(&rest).as_deref())?.join("cargo-portable");
    let s = setup(&tc, &targets, &root)?;

    // To merge universal2 output we read cargo's artifact messages, which
    // need a JSON message format. The user's own format, if JSON, is echoed.
    let merge = universal && matches!(cmd, "build" | "b");
    let user_format = rest
        .iter()
        .take_while(|a| *a != "--")
        .find_map(|a| a.strip_prefix("--message-format"));
    if merge && user_format.is_some_and(|f| !f.contains("json")) {
        bail!("{UNIVERSAL2} needs a JSON --message-format, or none");
    }

    let mut c = Command::new(cargo());
    c.arg(cmd);
    if merge {
        if user_format.is_none() {
            c.arg("--message-format=json-render-diagnostics");
        }
        c.stdout(Stdio::piped());
    }
    for t in &targets {
        c.args(["--target", &t.triple]);
    }
    c.args(&rest);
    c.envs(s.env.iter().map(|(k, v)| (k, v)));
    if !s.rustflags.is_empty() {
        let mut flags = existing_rustflags();
        flags.extend(s.rustflags);
        c.env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
        c.env_remove("RUSTFLAGS");
    }
    let mut child = c.spawn().context("failed to run cargo")?;
    let mut artifacts = Vec::new();
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines() {
            let line = line?;
            if user_format.is_some() {
                println!("{line}");
            }
            if line.contains("\"reason\":\"compiler-artifact\"") {
                artifacts.extend(json_string_array(&line, "filenames"));
            }
        }
    }
    let status = child.wait().context("failed to run cargo")?;
    if status.success() && merge {
        merge_universal2(&artifacts)?;
    }
    Ok(ExitCode::from(
        status.code().unwrap_or(1).clamp(0, 255) as u8
    ))
}

/// lipo each aarch64-apple-darwin executable, dylib and static library with
/// its x86_64 twin into the same place under `universal2-apple-darwin`.
fn merge_universal2(artifacts: &[String]) -> Result<()> {
    for f in artifacts.iter().map(Path::new) {
        let ext = f.extension().and_then(|e| e.to_str());
        if !matches!(ext, None | Some("dylib" | "a")) || !f.is_file() {
            continue;
        }
        let Some(arm_dir) = f
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "aarch64-apple-darwin"))
        else {
            continue;
        };
        let rel = f.strip_prefix(arm_dir)?;
        let target_dir = arm_dir.parent().context("target dir")?;
        let x86 = target_dir.join("x86_64-apple-darwin").join(rel);
        let out = target_dir.join(UNIVERSAL2).join(rel);
        let mut fat = fat_macho::FatWriter::new();
        fat.add_file(&x86)?;
        fat.add_file(f)?;
        std::fs::create_dir_all(out.parent().context("output dir")?)?;
        fat.write_to_file(&out)?;
        eprintln!("{:>12} {}", "Universal2", out.display());
    }
    Ok(())
}

fn print_env(args: Vec<String>) -> Result<ExitCode> {
    let mut shell = "sh".to_string();
    let mut filtered = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--shell" {
            shell = it.next().context("--shell needs a value")?;
        } else if let Some(v) = a.strip_prefix("--shell=") {
            shell = v.into();
        } else {
            filtered.push(a);
        }
    }
    let (targets, rest, _) = take_targets(&filtered)?;
    let tc = Toolchain::detect()?;
    let root = target_dir(manifest_path(&rest).as_deref())?.join("cargo-portable");
    let s = setup(&tc, &targets, &root)?;
    let mut vars = s.env;
    if !s.rustflags.is_empty() {
        let mut flags = existing_rustflags();
        flags.extend(s.rustflags);
        vars.push(("CARGO_ENCODED_RUSTFLAGS".into(), flags.join("\x1f")));
    }
    for (k, v) in vars {
        match shell.as_str() {
            "fish" => println!("set -gx {k} {};", sh_quote(&v)),
            "powershell" | "pwsh" => println!(
                "$env:{k} = \"{}\"",
                v.replace('`', "``")
                    .replace('"', "`\"")
                    .replace('$', "`$")
                    .replace('\x1f', "`u{1f}")
            ),
            _ => println!("export {k}={}", sh_quote(&v)),
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn sh_quote(s: &str) -> String {
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./=:+,@".contains(c))
    {
        s.to_string()
    } else if s.contains('\x1f') {
        // POSIX shells cannot write \x1f literally in a readable way.
        format!(
            "\"$(printf '{}')\"",
            s.replace('\\', "\\\\")
                .replace('\'', "'\\''")
                .replace('%', "%%")
                .replace('\x1f', "\\037")
        )
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cargo_metadata_target_dir() {
        let json = r#"{"packages":[],"target_directory":"C:\\work\\t \"x\"\u00e9","version":1}"#;
        assert_eq!(
            json_string_field(json, "target_directory").unwrap(),
            "C:\\work\\t \"x\"é"
        );
    }

    #[test]
    fn targets_are_split_from_cargo_args() {
        let a: Vec<String> = [
            "--release",
            "--target",
            "aarch64-unknown-linux-gnu.2.28",
            "--",
            "--target",
            "x",
        ]
        .map(String::from)
        .into();
        let (t, rest, universal) = take_targets(&a).unwrap();
        assert_eq!(t[0].triple, "aarch64-unknown-linux-gnu");
        assert_eq!(rest, ["--release", "--", "--target", "x"]);
        assert!(!universal);
    }

    #[test]
    fn universal2_builds_both_macos_targets_once() {
        let a: Vec<String> = [
            "--target=universal2-apple-darwin",
            "--target",
            "x86_64-apple-darwin",
        ]
        .map(String::from)
        .into();
        let (t, _, universal) = take_targets(&a).unwrap();
        let triples: Vec<_> = t.iter().map(|t| t.triple.as_str()).collect();
        assert_eq!(triples, ["aarch64-apple-darwin", "x86_64-apple-darwin"]);
        assert!(universal);
    }

    #[test]
    fn reads_artifact_filenames() {
        let line = r#"{"reason":"compiler-artifact","filenames":["/t/a b/lib\"x\".a","/t/libx.rlib"],"executable":null}"#;
        assert_eq!(
            json_string_array(line, "filenames"),
            ["/t/a b/lib\"x\".a", "/t/libx.rlib"]
        );
    }
}
