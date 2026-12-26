//! GCC toolchain probes must describe the selected target, not Clang's host.
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::{Libc, Target, toolchain};

use super::{
    Config, args, component_linker,
    link::{self, Linker},
};

pub(super) enum Query<'a> {
    Linker,
    Tool(&'a str),
    Sysroot,
    Builtins,
    SearchDirs,
    File(&'a str),
}

impl<'a> Query<'a> {
    pub(super) fn find(
        target: &Target,
        portable_android: bool,
        args: &'a [String],
    ) -> Option<Self> {
        // NDK Clang owns its sysroot and linker.
        if matches!(target.libc, Libc::Android(_)) && !portable_android {
            return None;
        }
        Self::driver_query(args)
    }

    pub(super) fn driver_query(args: &'a [String]) -> Option<Self> {
        args::groups(args).find_map(|(_, group)| {
            let flag = group[0]
                .strip_prefix("--")
                .or_else(|| group[0].strip_prefix('-'))?;
            match flag {
                "print-prog-name=ld" => Some(Self::Linker),
                "print-sysroot" => Some(Self::Sysroot),
                "print-libgcc-file-name" => Some(Self::Builtins),
                "print-search-dirs" => Some(Self::SearchDirs),
                "print-prog-name=ar" => Some(Self::Tool("ar")),
                "print-prog-name=ranlib" => Some(Self::Tool("ranlib")),
                "print-prog-name=nm" => Some(Self::Tool("nm")),
                _ => flag.strip_prefix("print-file-name=").map(Self::File),
            }
        })
    }

    pub(super) fn print(
        self,
        config: &Config,
        linker: &Linker,
        env: &link::LinkEnv,
        args: &[String],
    ) -> Result<ExitCode> {
        let flags = query_flags(args);
        let body = &linker.plan(env, &flags)?.body;
        let sdk = if config.target.libc == Libc::Darwin {
            config.sdkroot.as_deref().or(config.sysroot.as_deref())
        } else {
            None
        };
        self.print_paths(body, sdk, || {
            linker_path(config, linker, link::is_relocatable(body))
        })
    }

    pub(super) fn print_standalone(
        self,
        spec: &str,
        sdk: Option<&Path>,
        args: &[String],
    ) -> Result<ExitCode> {
        let wasm = spec == super::DriverArgs::WASM;
        match self {
            Self::Tool(tool) => return print_tool(spec, tool),
            Self::Sysroot => return print_root(sdk),
            _ => {}
        }
        self.print_paths(&query_flags(&args::link_args(args.to_vec())), sdk, || {
            let rust = cross_sysroot::Toolchain::probe_for_driver()?;
            Ok(lld_path(
                &rust.toolchain().rust_lld(),
                if wasm { &Libc::Wasi } else { &Libc::Darwin },
            ))
        })
    }
}

#[allow(clippy::print_stdout)]
pub(super) fn print_tool(spec: &str, tool: &str) -> Result<ExitCode> {
    // Target parsing recognizes some families by suffix. Never interpret a
    // user-supplied target as a path, even on hosts with different separators.
    anyhow::ensure!(
        spec.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "invalid tool target `{spec}`"
    );
    if spec == super::DriverArgs::WASM || spec.starts_with("wasm32-wasip") {
        let name = format!("llvm-{tool}");
        let path = crate::wrapper::llvm_tool(&name)?
            .with_context(|| format!("WebAssembly objects require {name} on PATH"))?;
        println!("{}", path.display());
        return Ok(ExitCode::SUCCESS);
    }
    let exe = std::env::current_exe()?;
    let id = cross_sysroot::cache::hash(exe.as_os_str().as_encoded_bytes());
    let dir = cross_sysroot::cache::root()?.join("driver-tools").join(id);
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{spec}-{tool}{}", std::env::consts::EXE_SUFFIX));
    crate::wrapper::link_exe(&exe, &path)?;
    println!("{}", path.display());
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::print_stdout)]
pub(super) fn print_root(root: Option<&Path>) -> Result<ExitCode> {
    println!("{}", root.unwrap_or(Path::new("")).display());
    Ok(ExitCode::SUCCESS)
}

fn query_flags(args: &[String]) -> Vec<String> {
    // Don't mistake user inputs or outputs for toolchain files, even
    // when they arrive via -Wl or -Xlinker.
    let mut flags = Vec::new();
    for (a, value) in link::options(args) {
        match a {
            "-L" | "--library-path" => flags.extend(value.map(|v| format!("-L{v}"))),
            "-shared" | "-static" | "-static-pie" | "-pie" | "-no-pie" | "-dynamiclib"
            | "-bundle" => flags.push(a.to_owned()),
            _ if a.starts_with("-L")
                || link::suppresses_link_defaults(a)
                || link::relocatable_flag(a) =>
            {
                flags.push(a.to_owned())
            }
            _ => {}
        }
    }
    flags
}

impl Query<'_> {
    #[allow(clippy::print_stdout)]
    fn print_paths(
        self,
        body: &[String],
        sdk: Option<&Path>,
        linker: impl FnOnce() -> Result<PathBuf>,
    ) -> Result<ExitCode> {
        let mut dirs = Vec::new();
        let mut it = body.iter();
        while let Some(arg) = it.next() {
            if arg == "-L" {
                dirs.extend(it.next().map(PathBuf::from));
            } else if let Some(path) = arg
                .strip_prefix("-L")
                .or_else(|| arg.strip_prefix("/libpath:"))
            {
                dirs.push(PathBuf::from(path));
            }
        }
        if let Some(sdk) = sdk {
            dirs.push(sdk.join("usr/lib"));
        }
        match self {
            Self::Sysroot | Self::Tool(_) => unreachable!(),
            Self::Builtins => {
                let path = body.iter().map(Path::new).find(|p| {
                    (link::is_compiler_builtins(p) || p.ends_with("libcompiler_rt.a"))
                        && p.is_file()
                });
                println!("{}", path.unwrap_or(Path::new("libgcc.a")).display());
            }
            Self::File(name) => {
                // The configured linker may inject its own version of a
                // startup file that also exists in a search directory.
                let path = body
                    .iter()
                    .map(Path::new)
                    .find(|p| {
                        p.is_absolute() && p.file_name().is_some_and(|n| n == name) && p.is_file()
                    })
                    .map(Path::to_owned)
                    .or_else(|| dirs.iter().map(|d| d.join(name)).find(|p| p.is_file()))
                    .unwrap_or_else(|| name.into());
                println!("{}", path.display());
            }
            Self::SearchDirs => {
                let ld = linker()?;
                println!(
                    "programs: ={}",
                    ld.parent().unwrap_or(Path::new("")).display()
                );
                println!(
                    "libraries: ={}",
                    std::env::join_paths(dirs)?.to_string_lossy()
                );
            }
            Self::Linker => println!("{}", linker()?.display()),
        }
        Ok(ExitCode::SUCCESS)
    }
}

pub(super) fn linker_command(config: &Config, linker: &Linker, partial: bool) -> Result<Command> {
    Ok(match *linker {
        Linker::RustLld => if config.target.libc == Libc::Wasi && !partial {
            component_linker(config)
        } else {
            None
        }
        .unwrap_or_else(|| toolchain::lld_command(&config.rust_lld)),
        Linker::Mold(program) => link::mold_command(program, &config.target.libc)?,
        Linker::Wild(program, _) | Linker::Bfd(Some(program), _) => Command::new(program),
        Linker::Bfd(None, emulation) => Command::new(
            toolchain::find_bfd(emulation).with_context(|| format!("{}", config.target))?,
        ),
    })
}

fn linker_path(config: &Config, linker: &Linker, partial: bool) -> Result<PathBuf> {
    let cmd = linker_command(config, linker, partial)?;
    let program = Path::new(cmd.get_program());
    if program == config.rust_lld {
        return Ok(lld_path(program, &config.target.libc));
    }
    if program.components().count() == 1
        && let Some(path) = program.to_str().and_then(toolchain::which)
    {
        return Ok(path);
    }
    Ok(program.to_owned())
}

fn lld_path(program: &Path, libc: &Libc) -> PathBuf {
    // rust-lld needs -flavor; the sibling gcc-ld launchers select it by name.
    let name = match libc {
        Libc::Darwin => "ld64.lld",
        Libc::Msvc => "lld-link",
        Libc::Wasi => "wasm-ld",
        _ => "ld.lld",
    };
    let path = program
        .with_file_name("gcc-ld")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if path.is_file() {
        return path;
    }
    program.to_owned()
}

#[allow(clippy::print_stdout)]
pub(super) fn print_linker(config: &Config, linker: &Linker, partial: bool) -> Result<ExitCode> {
    println!("{}", linker_path(config, linker, partial)?.display());
    Ok(ExitCode::SUCCESS)
}
