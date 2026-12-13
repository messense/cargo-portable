//! `cargo portable`: cross compile with only the rustup toolchain (and a
//! stock clang for C/C++). The same executable is the `cc`, `c++`, `ar` and
//! `ranlib` driver, chosen by the name it is invoked as.

mod archive;
mod cc;
mod link;
mod wrapper;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, bail};
use cross_sysroot::{Libc, Target, Toolchain};

const USAGE: &str = "\
cargo-portable: cross compile Rust with only rustup (and clang for C/C++)

usage:
  cargo portable <build|check|clippy|test|run|rustc|doc|install> --target <target> [cargo args]
  cargo portable env --target <target> [--shell sh|fish|powershell]
  cargo portable sysroot --target <target>

targets: <arch>-unknown-linux-gnu[.<glibc version>], <arch>-unknown-linux-musl,
         <arch>-apple-darwin, x86_64-pc-windows-gnu
";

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
            let (targets, _) = take_targets(&args)?;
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

/// Pull every `--target X` / `--target=X` out of the cargo arguments.
fn take_targets(args: &[String]) -> Result<(Vec<Target>, Vec<String>)> {
    let (mut targets, mut rest) = (Vec::new(), Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            rest.push(a.clone());
            rest.extend(it.by_ref().cloned());
            break;
        } else if a == "--target" {
            let v = it.next().context("--target needs a value")?;
            targets.push(Target::parse(v)?);
        } else if let Some(v) = a.strip_prefix("--target=") {
            targets.push(Target::parse(v)?);
        } else {
            rest.push(a.clone());
        }
    }
    if targets.is_empty() {
        bail!("pass --target, for example --target aarch64-unknown-linux-gnu.2.17");
    }
    Ok((targets, rest))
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
    let mut out = String::new();
    let mut chars = json[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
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
    let (targets, rest) = take_targets(&args)?;
    let tc = Toolchain::detect()?;
    let root = target_dir(manifest_path(&rest).as_deref())?.join("cargo-portable");
    let s = setup(&tc, &targets, &root)?;

    let mut c = Command::new(cargo());
    c.arg(cmd);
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
    let status = c.status().context("failed to run cargo")?;
    Ok(ExitCode::from(
        status.code().unwrap_or(1).clamp(0, 255) as u8
    ))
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
    let (targets, rest) = take_targets(&filtered)?;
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
        let (t, rest) = take_targets(&a).unwrap();
        assert_eq!(t[0].triple, "aarch64-unknown-linux-gnu");
        assert_eq!(rest, ["--release", "--", "--target", "x"]);
    }
}
