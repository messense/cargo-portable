//! The `cc`/`c++` driver. Link lines go to `rust-lld`; anything that
//! compiles goes to clang with the header pack's include directories.

mod args;
mod diagnostics;
mod ios;
mod msvc;
mod query;
mod standalone;
mod wasi;
mod wasm;

pub(crate) use args::is_compile_only_flag;
pub use diagnostics::warn_fallback;
pub use msvc::{run_clang_cl, run_lld_link};
pub use standalone::DriverArgs;
pub(crate) use standalone::canonical;
pub use wasi::run_wasm_ld;

use std::ffi::OsString;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result};
use cross_sysroot::clang::Clang;
use cross_sysroot::toolchain::Probe;
use cross_sysroot::{Libc, Target, Toolchain, cache, compiler_rt};

use args::{
    OneStep, clang_args, defer_host_headers, is_compile_only, link_args, no_object, one_step,
    raw_assembly, requests_libcxx, take_stdlib,
};
use diagnostics::{MACOS_SDK_HINT, exec_compile, exec_lld};
use msvc::msvc_runtime;
use wasi::component_linker;

use crate::link::{self, LinkEnv};
use crate::wrapper::Config;

struct CompileSettings<'a> {
    target: &'a Target,
    android_root: Option<&'a Path>,
    sdkroot: Option<&'a Path>,
    native_prefix: Option<&'a Path>,
    libstdcxx: Option<&'a crate::Libstdcxx>,
    wrapper: Option<&'a Config>,
    runtime_root: Option<&'a Path>,
}

impl Config {
    fn runtime_root(&self) -> Result<PathBuf> {
        #[cfg(feature = "embedded-clang")]
        if let Some(bundle) = &self.embedded {
            return Ok(bundle.root.clone());
        }
        cache::root()
    }

    fn pinned_driver(&self) -> Option<(&Path, &str)> {
        self.clang
            .as_ref()
            .map(|(exe, _, version)| (exe.as_path(), version.as_str()))
    }

    fn link_runtime(
        &self,
        root: Option<&Path>,
        args: &[String],
        prepared: Option<PathBuf>,
    ) -> Option<PathBuf> {
        if link::is_relocatable(args) {
            return None;
        }
        prepared.or_else(|| compiler_rt::cached(root?, &self.target, self.pinned_driver()))
    }

    fn compile_settings<'a>(&'a self, runtime_root: Option<&'a Path>) -> CompileSettings<'a> {
        CompileSettings {
            target: &self.target,
            android_root: self.sysroot.as_deref().filter(|_| self.portable_android),
            sdkroot: self.sdkroot.as_deref(),
            native_prefix: self.native_prefix.as_deref(),
            libstdcxx: self.libstdcxx.as_ref(),
            wrapper: Some(self),
            runtime_root,
        }
    }
}

pub fn standalone(
    tc: Option<&Toolchain>,
    target: &Target,
    mut args: Vec<String>,
    cxx: bool,
    prefix: Option<&Path>,
    replace_process: bool,
) -> Result<ExitCode> {
    let warn: fn(&anyhow::Error, &Path) = if replace_process {
        warn_fallback
    } else {
        |_, _| {}
    };
    let mut libstdcxx = crate::Libstdcxx::from_env(target)?;
    let native_prefix = prefix.map(crate::resolve_native_prefix).transpose()?;
    normalize(target, &mut args, &mut libstdcxx)?;
    let rust = tc.map(Probe::from);
    let portable_android =
        matches!(target.libc, Libc::Android(_)) && cross_sysroot::android::portable_for(target)?;
    let query = query::Query::find(target, portable_android, &args);
    if let Some(query::Query::Tool(tool)) = query {
        return query::print_tool(&target.spec(), tool);
    }
    let compile_only = query.is_none() && is_compile_only(&args);
    let without_runtime = compile_only
        || matches!(query, Some(query::Query::Linker))
        || (query.is_none()
            && (target.is_elf() || target.libc == Libc::Wasi || portable_android)
            && args::runtime_free_link(target, &args));
    if target.triple == cross_sysroot::musl::HEXAGON
        && !compile_only
        && !matches!(query, Some(query::Query::Linker))
    {
        standalone::check_hexagon_link(target, &link_args(args.clone()), cxx && !without_runtime)?;
    }
    let mut android_root = None;
    if without_runtime {
        match target.libc {
            Libc::Glibc(_) => cross_sysroot::glibc::check_native_version(target)?,
            Libc::Bsd(..) => cross_sysroot::bsd::check_native_target(target)?,
            Libc::Android(api)
                if portable_android
                    && query.is_none()
                    && (compile_only || !one_step(&args).sources.is_empty()) =>
            {
                android_root = Some(cross_sysroot::android::portable_root(target, api)?);
            }
            _ => {}
        }
    }
    if compile_only {
        let sdkroot = crate::wrapper::sdkroot(target);
        let settings = CompileSettings {
            target,
            android_root: android_root.as_deref(),
            sdkroot: sdkroot.as_deref(),
            native_prefix: native_prefix.as_deref(),
            libstdcxx: libstdcxx.as_ref(),
            wrapper: None,
            runtime_root: None,
        };
        let clang = cross_sysroot::clang::for_driver(target, rust.as_ref(), warn)?;
        return compile(&settings, &clang, &args, cxx, replace_process);
    }
    let rust = match rust {
        Some(rust) => rust,
        None => Toolchain::probe_for_driver()?,
    };
    let tc = rust.toolchain();
    let sysroot = if without_runtime {
        cross_sysroot::Sysroot {
            target: target.clone(),
            portable_android,
            rust_sysroot: tc.sysroot.clone(),
            dir: android_root,
        }
    } else {
        cross_sysroot::prepare_native(tc, target)?
    };
    let mut config = Config::new(tc, &sysroot, None);
    config.libstdcxx = libstdcxx;
    config.native_prefix = native_prefix;
    drive_link(&config, None, Some(tc), false, args, cxx, || {
        cross_sysroot::clang::for_driver(target, Some(&rust), warn)
    })
}

pub fn run(
    mut config: Config,
    root: Option<&Path>,
    locked: bool,
    args: Vec<OsString>,
    cxx: bool,
    replace_process: bool,
) -> Result<ExitCode> {
    let mut args = link::expand_args(args, config.target.libc == Libc::Darwin)?;
    normalize(&config.target, &mut args, &mut config.libstdcxx)?;
    if is_compile_only(&args)
        && query::Query::find(&config.target, config.portable_android, &args).is_none()
    {
        return compile(
            &config.compile_settings(root),
            &config.clang_for_driver()?,
            &args,
            cxx,
            replace_process,
        );
    }
    if locked
        && config.target.is_elf()
        && let Some(prefix) = &config.native_prefix
    {
        crate::native_prefix::check_elf_link(prefix, &args)?;
    }
    drive_link(&config, root, None, locked, args, cxx, || {
        config.clang_for_driver()
    })
}

fn normalize(
    target: &Target,
    args: &mut Vec<String>,
    libstdcxx: &mut Option<crate::Libstdcxx>,
) -> Result<()> {
    args::end_options(args);
    for (_, group) in args::groups(args) {
        args::check_operands(group)?;
    }
    match take_stdlib(args).as_deref() {
        Some("libstdc++") if libstdcxx.is_none() => {
            *libstdcxx = Some(crate::Libstdcxx::automatic(target)?);
        }
        Some("libc++") if libstdcxx.is_some() => {
            anyhow::bail!("-stdlib=libc++ conflicts with CARGO_PORTABLE_GXX");
        }
        None | Some("libc++" | "libstdc++" | "platform") => {}
        Some(name) => anyhow::bail!("unsupported C++ standard library: {name}"),
    }
    if target.libc == Libc::Darwin {
        // The target triple already includes the pin, environment or arch default.
        // cc-rs can also pass its own, conflicting default (10.7 on Intel).
        args::retain_flags(args, |a| {
            !a.starts_with("-mmacosx-version-min=") && !a.starts_with("-mmacos-version-min=")
        });
    }
    if matches!(target.libc, Libc::Glibc(_) | Libc::Musl | Libc::Ohos) {
        defer_host_headers(args);
    }
    if matches!(target.libc, Libc::Solarish(_)) {
        // Solaris has no .note.GNU-stack. Older Clang assemblers crash
        // when OpenSSL asks them to emit it.
        args::retain_flags(args, |arg| {
            if arg.starts_with("-Wa,") && arg.contains("--noexecstack") {
                *arg = arg
                    .split(',')
                    .filter(|a| *a != "--noexecstack")
                    .collect::<Vec<_>>()
                    .join(",");
                return arg != "-Wa";
            }
            true
        });
    }
    Ok(())
}

fn prepare_runtime(settings: &CompileSettings<'_>, clang: &Clang) -> Result<Option<PathBuf>> {
    if matches!(settings.target.libc, Libc::Android(_)) && settings.android_root.is_none() {
        return Ok(None);
    }
    let root = settings.runtime_root.map_or_else(
        || {
            settings
                .wrapper
                .map_or_else(cache::root, Config::runtime_root)
        },
        |p| Ok(p.to_owned()),
    )?;
    compiler_rt::prepare_archive(
        &root,
        settings.target,
        settings.wrapper.and_then(Config::pinned_driver),
        clang,
    )
}

fn compile(
    settings: &CompileSettings<'_>,
    clang: &Clang,
    args: &[String],
    cxx: bool,
    replace_process: bool,
) -> Result<ExitCode> {
    let sources = one_step(args).sources;
    let assembly = !sources.is_empty()
        && sources
            .iter()
            .all(|&(i, lang)| raw_assembly(settings.target, &args[i], lang));
    let mut cmd = compile_command(settings, clang, cxx, assembly)?;
    if args::groups(args).any(|(_, g)| g[0] == "-c")
        && !args::groups(args).any(|(_, g)| no_object(&g[0]))
        && !sources.is_empty()
    {
        prepare_runtime(settings, clang)?;
    }
    cmd.args(msvc_runtime(settings.target, args));
    cmd.args(clang_args(args, false));
    exec_compile(cmd, settings, replace_process)
}

fn drive_link(
    config: &Config,
    runtime_root: Option<&Path>,
    standalone: Option<&Toolchain>,
    locked: bool,
    mut args: Vec<String>,
    cxx: bool,
    resolve: impl Fn() -> Result<Clang>,
) -> Result<ExitCode> {
    // Object-only links may need neither libc++ nor MinGW's dxguid.
    let resolved = std::cell::OnceCell::new();
    let compiler = || -> Result<&Clang> {
        if let Some(clang) = resolved.get() {
            return Ok(clang);
        }
        let clang = resolve()?;
        Ok(resolved.get_or_init(|| clang))
    };
    let settings = config.compile_settings(runtime_root);
    if matches!(config.target.libc, Libc::Android(_)) && !config.portable_android {
        // Keep the NDK driver in charge of CRT objects, unwind and page alignment.
        let mut cmd = compile_command(&settings, compiler()?, cxx, false)?;
        cmd.args(clang_args(&args, true));
        // rustc's -nodefaultlibs omits NDK helpers needed by native objects.
        // Keep Rust's builtins first and let the archive fill only missing symbols.
        if args::groups(&args).any(|(_, group)| group[0] == "-nodefaultlibs")
            && !args::no_stdlib(&args)
            && args
                .iter()
                .any(|a| link::is_compiler_builtins(Path::new(a)))
        {
            cmd.arg(cross_sysroot::android::ndk_builtins(
                compiler()?,
                &config.target,
            )?);
        }
        for dir in config.native_lib_dirs() {
            cmd.arg("-L").arg(dir);
        }
        cmd.arg("-Wl,-z,defs");
        return crate::run_child(&mut cmd, false);
    }
    let root = runtime_root
        .map(Path::to_owned)
        .or_else(|| config.runtime_root().ok());
    let runtime_root = root.as_deref();
    // Keep explicit -L options ahead of the prefix on every driver link.
    args.extend(crate::native_prefix::link_search_flags(
        config.native_prefix.as_deref(),
    ));
    let step = one_step(&args);
    if step.sources.is_empty()
        || query::Query::find(&config.target, config.portable_android, &args).is_some()
    {
        let runtime = standalone
            .and_then(|tc| compiler_rt::cached_for_toolchain(runtime_root?, &config.target, tc));
        return link(
            config,
            locked,
            &link_args(args),
            cxx,
            compiler,
            runtime_root,
            runtime,
        );
    }
    // `cc x.c -o x`, as autoconf and CMake's compiler checks run it: compile
    // each source to a temporary object, then link those with our linker.
    let clang = compiler()?;
    let runtime = if args::no_stdlib(&args) {
        None
    } else {
        prepare_runtime(&settings, clang)?
    };
    compile_and_link(
        &args,
        step,
        |source, language| {
            let assembly = raw_assembly(settings.target, source, language);
            let mut cmd = compile_command(&settings, clang, cxx, assembly)?;
            cmd.args(msvc_runtime(settings.target, &args));
            Ok(cmd)
        },
        |cmd| exec_compile(cmd, &settings, false),
        |objects| {
            link(
                config,
                locked,
                &objects,
                cxx,
                compiler,
                runtime_root,
                runtime,
            )
        },
    )
}

fn drive_standalone_link<'a>(
    args: &'a [String],
    step: OneStep<'a>,
    compile: impl Fn() -> Result<Command> + Sync,
    link_objects: impl FnOnce(Vec<String>) -> Result<ExitCode>,
) -> Result<ExitCode> {
    if step.sources.is_empty() {
        return link_objects(link_args(args.to_vec()));
    }
    compile_and_link(
        args,
        step,
        |_, _| compile(),
        |mut cmd| crate::run_child(&mut cmd, false),
        link_objects,
    )
}

fn compile_and_link(
    args: &[String],
    step: OneStep<'_>,
    command: impl Fn(&str, Option<&str>) -> Result<Command> + Sync,
    execute: impl Fn(Command) -> Result<ExitCode> + Sync,
    link_objects: impl FnOnce(Vec<String>) -> Result<ExitCode>,
) -> Result<ExitCode> {
    let OneStep {
        sources: srcs,
        compile,
        deps,
    } = step;
    let tmp = tempfile::tempdir()?;
    let mut objects = args.to_vec();
    for (n, &(i, _)) in srcs.iter().enumerate() {
        objects[i] = tmp
            .path()
            .join(format!("{n}.o"))
            .into_os_string()
            .into_string()
            .map_err(|_| anyhow::anyhow!("temporary object path must be UTF-8"))?;
    }
    // Preserve linker order regardless of which translation unit finishes first.
    let queue = std::sync::Mutex::new(srcs.iter());
    let failure = std::sync::OnceLock::new();
    let worker = || {
        while failure.get().is_none() {
            let Some(&(i, language)) = queue.lock().unwrap().next() else {
                break;
            };
            let result = command(&args[i], language).and_then(|mut cmd| {
                cmd.args(&compile);
                deps.add_defaults(&mut cmd, &args[i]);
                if let Some(lang) = language {
                    cmd.args(["-x", lang]);
                }
                cmd.args(["-c", &args[i], "-o", &objects[i]]);
                execute(cmd)
            });
            if !matches!(result, Ok(code) if code == ExitCode::SUCCESS) {
                let _ = failure.set(result);
            }
        }
    };
    // A parent jobserver already schedules its own compiler invocations.
    // Multiple inputs may write the same depfile. Match Clang's input order.
    if srcs.len() == 1
        || deps.enabled
        || std::env::var_os(crate::env_vars::CARGO_MAKEFLAGS).is_some()
        || std::env::var_os(crate::env_vars::MAKEFLAGS).is_some()
        || args.iter().any(|a| {
            a == "-" || a.starts_with("-MF") || a.starts_with("-MJ") || a.starts_with("-save-temps")
        })
    {
        worker();
    } else {
        let jobs = std::thread::available_parallelism().map_or(1, usize::from);
        std::thread::scope(|scope| {
            for _ in 1..jobs.min(srcs.len()) {
                scope.spawn(worker);
            }
            worker();
        });
    }
    if let Some(result) = failure.into_inner() {
        return result;
    }
    link_objects(link_args(objects))
}

/// A clang command for the target. With a macOS SDK from `SDKROOT`, the
/// SDK's frameworks and its own headers (such as `libDER`, which
/// `Security.h` includes) come after the header pack's.
fn compile_command(
    config: &CompileSettings<'_>,
    clang: &Clang,
    cxx: bool,
    assembly: bool,
) -> Result<Command> {
    if let Some(sdk) = config.sdkroot
        && !sdk.is_dir()
    {
        anyhow::bail!(
            "SDKROOT={} is not a directory. {MACOS_SDK_HINT}",
            sdk.display()
        );
    }
    if assembly && !matches!(config.target.libc, Libc::Android(_)) {
        return Ok(clang.assembler_command(config.target));
    }
    let mut cmd = if matches!(config.target.libc, Libc::Android(_)) {
        let mut cmd = clang.command();
        if let Some(root) = config.android_root {
            cmd.args(if cxx {
                cross_sysroot::libcxx::android_flags(clang, config.target, root)?
            } else {
                cross_sysroot::android::portable_flags(config.target, root)
            });
            if !cxx && let Some(dir) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(dir);
            }
        } else {
            if cxx {
                cmd.arg("--driver-mode=g++");
            }
            cmd.arg(format!("--target={}", config.target.clang_triple()));
        }
        cmd
    } else {
        clang.compile_command(config.target, cxx && config.libstdcxx.is_none())?
    };
    if cxx && let Some(lib) = config.libstdcxx {
        cmd.arg("-nostdinc++");
        for dir in &lib.includes {
            cmd.arg("-isystem").arg(dir);
        }
    }
    if let Some(prefix) = config.native_prefix {
        cmd.arg("-isystem").arg(prefix.join("include"));
    }
    if let Some(sdk) = config.sdkroot {
        cmd.arg("-iframework")
            .arg(sdk.join("System/Library/Frameworks"))
            .arg("-idirafter")
            .arg(sdk.join("usr/include"));
    }
    Ok(cmd)
}

fn link<'a>(
    config: &Config,
    locked: bool,
    args: &[String],
    cxx: bool,
    compiler: impl Fn() -> Result<&'a Clang>,
    runtime_root: Option<&Path>,
    runtime: Option<PathBuf>,
) -> Result<ExitCode> {
    let mut extra_lib_dirs = Vec::new();
    let query = query::Query::find(&config.target, config.portable_android, args);
    let (linker, note) = link::select_linker(&config.target, args);
    if matches!(query, Some(query::Query::Linker)) {
        return query::print_linker(config, &linker, link::is_relocatable(args));
    }
    if let Some(query::Query::Tool(tool)) = query {
        return query::print_tool(&config.target.spec(), tool);
    }
    if matches!(query, Some(query::Query::Sysroot)) {
        let wasi = config.target_libdir().join("self-contained");
        return query::print_root(
            config
                .sdkroot
                .as_deref()
                .or(config.sysroot.as_deref())
                .or_else(|| (config.target.libc == Libc::Wasi).then_some(wasi.as_path())),
        );
    }
    // ELF links default to libc++ even when build scripts request -lstdc++.
    let elf = config.target.is_elf() || config.portable_android;
    let opaque_cxx = cxx && link::has_opaque_inputs(args);
    let stdcxx = (elf && (opaque_cxx || matches!(query, Some(query::Query::File("libstdc++.a")))))
        || link::requested_libraries(args).any(|lib| lib == "stdc++");
    // MSVC targets link Microsoft's C++ library, which the objects name.
    let msvc = config.target.libc == Libc::Msvc;
    let libcxx = requests_libcxx(args, &config.target)
        || matches!(query, Some(query::Query::File("libc++.a" | "libc++abi.a")) if !msvc);
    if config.libstdcxx.is_some() && libcxx {
        anyhow::bail!("cannot mix libc++ and libstdc++ in one link");
    }
    let partial = link::is_relocatable(args);
    // An opaque input can request libc++ even when automatic linkage is off.
    let implicit = cxx
        && !matches!(query, Some(query::Query::Builtins))
        && !args::groups(args).any(|(_, group)| group[0] == "-nostdlib++");
    let default_cxx = if elf || config.target.libc == Libc::Wasi {
        (implicit && !partial && link::defaults(args).1) || opaque_cxx
    } else {
        implicit
    };
    let mut cxx_archive = config.libstdcxx.as_ref().map(|lib| lib.archive.clone());
    if !msvc && cxx_archive.is_none() && (libcxx || default_cxx || (elf && stdcxx)) {
        let dir = cross_sysroot::libcxx::prepare_for_driver(
            compiler()?,
            &config.target,
            config
                .sysroot
                .as_deref()
                .filter(|_| config.portable_android),
        )?;
        cxx_archive = Some(dir.join("libc++.a"));
        extra_lib_dirs.push(dir);
    }
    let rust_libdir = config.target_libdir();
    let (stubs, late_lib_dirs) = if partial && elf && config.sysroot.is_none() && !stdcxx {
        Default::default()
    } else {
        config.stub_lib_dirs_in(runtime_root, cxx_archive.as_deref().filter(|_| stdcxx))?
    };
    extra_lib_dirs.extend(stubs);
    let android_runtime = runtime_root
        .filter(|_| config.portable_android)
        .map(|root| root.join(cross_sysroot::android::runtime_key(&config.target)))
        .filter(|dir| dir.join("libportable_personality.a").is_file());
    let mut env = LinkEnv {
        target: &config.target,
        android_runtime: android_runtime.as_deref(),
        sysroot: config.sysroot.as_deref(),
        sdkroot: config.sdkroot.as_deref(),
        rust_libdir: &rust_libdir,
        extra_lib_dirs,
        late_lib_dirs,
        cxx: implicit,
        libstdcxx: config.libstdcxx.as_ref().map(|lib| lib.archive.as_path()),
    };
    if let Some(query) = query {
        return query.print(config, &linker, &env, args);
    }
    let mut plan = linker.plan(&env, args)?;
    if locked
        && msvc
        && let Some(prefix) = &config.native_prefix
    {
        // Check the translated MSVC arguments exactly as lld-link sees them.
        crate::native_prefix::check_msvc_link(prefix, &plan.body)?;
    }
    if let Some(name) = link::powerpc_profiler(&config.target, args)
        && rust_libdir.join(name).is_file()
    {
        let tc = Toolchain::with_rustc(config.rust_sysroot.join("bin/rustc"))?;
        let archive =
            cross_sysroot::profiler::cached(&tc, &config.target)?.join("libprofiler_builtins.rlib");
        plan.body
            .push(format!("--remap-inputs=*{name}={}", archive.display()));
    }
    // rust-mingw ships only the import libraries Rust's standard library
    // needs; generate the others the link names from mingw-w64's definitions.
    if config.target.libc == Libc::Mingw {
        let known = env.late_lib_dirs.len();
        for name in link::missing_libs(&plan.body) {
            if name == "dxguid" {
                env.late_lib_dirs
                    .push(cross_sysroot::mingw_dxguid(compiler()?, &config.target)?);
            } else if let Some(dir) =
                cross_sysroot::mingw_import_lib(&config.rust_lld, &config.target, &name)?
            {
                env.late_lib_dirs.push(dir);
            }
        }
        if env.late_lib_dirs.len() > known {
            plan = linker.plan(&env, args)?;
        }
    }
    // Keep this archive last and lazy. rustc passes -nodefaultlibs even for
    // normal final links; the user and sysroot providers must win first.
    if !args::no_stdlib(args)
        && let Some(runtime) = config.link_runtime(runtime_root, &plan.body, runtime)
    {
        plan.body.push(runtime.display().to_string());
    }
    if let Some(note) = note {
        eprintln!("cargo-portable: note: {note}");
    }
    let mut cmd = query::linker_command(config, &linker, link::is_relocatable(&plan.body))?;
    diagnostics::trace_args(cmd.get_program(), plan.args());
    cmd.args(&plan.prefix);
    let capture = if config.target.libc == Libc::Darwin && (locked || config.sdkroot.is_none()) {
        Some(DarwinOutput::capture(&mut cmd, &mut plan.body)?)
    } else {
        None
    };
    let evidence = crate::link_evidence::Capture::start(&mut cmd, &linker, &plan.body)?;
    let _rsp = plan.append_body(&mut cmd)?;
    if msvc {
        return msvc::exec_link(cmd, config, &linker);
    }
    let code = exec_lld(cmd, config, &env.extra_lib_dirs);
    if let Some(capture) = capture {
        let prefix = config.native_prefix.as_deref().filter(|_| locked);
        let replay = capture.finish(config, prefix, matches!(code, Ok(ExitCode::SUCCESS)));
        if code.is_ok() {
            replay?;
        }
    }
    if let Some(evidence) = evidence
        && matches!(code, Ok(ExitCode::SUCCESS))
    {
        evidence.finish(&config.target)?;
    }
    code
}

// Let ld64 choose the output (including its install name and signature).
// Never infer it from -o, a caller's dependency file, or a timestamp.
struct DarwinOutput {
    stdout: std::fs::File,
    reports: Vec<(tempfile::TempPath, Option<String>)>,
}

impl DarwinOutput {
    fn capture(cmd: &mut Command, args: &mut [String]) -> Result<Self> {
        let stdout = tempfile::tempfile()?;
        cmd.stdout(stdout.try_clone()?);
        let default = tempfile::NamedTempFile::new()?.into_temp_path();
        cmd.arg("-dependency_info").arg(&default);
        let mut reports = vec![(default, None)];
        // ld64 writes only the last effective request. Forward only the
        // report it actually produced, never an option-shaped value.
        let mut it = args.iter_mut();
        while let Some(arg) = it.next() {
            if arg == "-dependency_info" {
                let dest = it.next().context("missing -dependency_info path")?;
                let path = tempfile::NamedTempFile::new()?.into_temp_path();
                let original = std::mem::replace(
                    dest,
                    path.to_str()
                        .context("non-UTF-8 temporary path")?
                        .to_owned(),
                );
                reports.push((path, Some(original)));
            } else if link::link_operands(arg) > 0 {
                it.nth(link::link_operands(arg) - 1);
            }
        }
        Ok(Self { stdout, reports })
    }

    fn finish(mut self, config: &Config, prefix: Option<&Path>, success: bool) -> Result<()> {
        let mut check = Ok(());
        let mut stdout_is_image = false;
        let mut report = None;
        for (path, destination) in self.reports {
            let records = std::fs::read(path)?;
            // Queries and intermediate LTO operations don't produce records.
            if records.is_empty() {
                continue;
            }
            if let Some(dest) = destination.as_deref()
                && dest != "-"
                && let Err(err) = std::fs::write(dest, &records)
            {
                // A sidecar write failure must never prevent validation.
                eprintln!("cargo-portable: warning: writing dependency info to {dest}: {err}");
            }
            // Each record contains an opcode and a NUL-terminated string.
            let output = records
                .split(|&b| b == 0)
                .find_map(|r| r.strip_prefix(&[0x40]));
            stdout_is_image = output == Some(b"-");
            if success {
                let output = std::str::from_utf8(
                    output.context("missing output in linker dependency info")?,
                )?;
                let on_disk = !stdout_is_image && Path::new(output).is_file();
                if let Some(prefix) = prefix {
                    check = crate::native_prefix::check_darwin_link(prefix, &records);
                }
                // An explicit SDK opts out of the generated SDK's import audit,
                // not the locked prefix's provider checks.
                if check.is_ok() && config.sdkroot.is_none() {
                    if stdout_is_image {
                        check = crate::macho::check_link(self.stdout.try_clone()?, &config.target);
                    } else if on_disk {
                        check = std::fs::File::open(output)
                            .with_context(|| format!("reading {output}"))
                            .and_then(|file| crate::macho::check_link(file, &config.target));
                    }
                }
                if on_disk && let Err(err) = &check {
                    std::fs::remove_file(output)
                        .with_context(|| format!("{err}; removing {output}"))?;
                }
            }
            if destination.as_deref() == Some("-") {
                report = Some(records);
            }
            break;
        }
        // Replay diagnostics and requested reports even on rejection, but
        // never publish a rejected -o - image.
        let mut stdout = std::io::stdout().lock();
        if !stdout_is_image || (success && check.is_ok()) {
            self.stdout.rewind()?;
            std::io::copy(&mut self.stdout, &mut stdout)?;
        }
        if let Some(records) = report {
            stdout.write_all(&records)?;
        }
        check
    }
}

#[cfg(test)]
mod tests {
    use super::diagnostics::{is_lto_bitcode_error, is_static_glibc_error, missing_sdk_header};
    use super::wasi::build_wasm_ld_command;
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn preserves_user_profile_remaps() {
        let target = Target::parse("x86_64-unknown-linux-gnu").unwrap();
        let flags = s(&[
            "--remap-inputs=*libprofiler_builtins-1234.rlib=/custom/libprofiler_builtins.rlib",
        ]);
        let mut args = flags.clone();
        normalize(&target, &mut args, &mut None).unwrap();
        assert_eq!(args, flags);
    }

    #[test]
    fn deployment_flags_as_operands_survive_normalization() {
        let t = Target::parse("aarch64-apple-darwin.13.0").unwrap();
        let mut args = s(&[
            "-MT",
            "-mmacosx-version-min=11.0",
            "-mmacos-version-min=12.0",
            "-c",
            "x.c",
        ]);
        normalize(&t, &mut args, &mut None).unwrap();
        assert_eq!(args, s(&["-MT", "-mmacosx-version-min=11.0", "-c", "x.c"]));
    }

    #[test]
    fn solarish_drops_only_noexecstack() {
        let flags = s(&["-Wa,--noexecstack", "-Wa,-L,--noexecstack,-g", "a.s"]);
        for spec in [
            "x86_64-unknown-illumos",
            "x86_64-pc-solaris",
            "x86_64-unknown-linux-gnu",
        ] {
            let t = Target::parse(spec).unwrap();
            let mut args = flags.clone();
            normalize(&t, &mut args, &mut None).unwrap();
            if spec.ends_with("gnu") {
                assert_eq!(args, flags);
            } else {
                assert_eq!(args, s(&["-Wa,-L,-g", "a.s"]));
            }
        }
    }

    #[test]
    fn stdin_uses_the_target_linker_unless_compile_only() {
        let args = s(&["-x", "c", "-", "-lz", "-o", "app"]);
        assert!(!is_compile_only(&args));
        let step = one_step(&args);
        assert_eq!(step.sources, [(2, Some("c"))]);
        assert!(step.compile.is_empty());
        assert!(!is_compile_only(&s(&["-xc", "-", "-v"])));
        assert!(is_compile_only(&s(&["-x", "c", "-", "-E"])));
        assert!(is_compile_only(&s(&["-x", "c", "-", "-c"])));
        assert!(one_step(&s(&["main.o", "-o", "-"])).sources.is_empty());
    }

    #[test]
    fn only_forwarded_include_flags_override_the_elf_interpreter() {
        let target = Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
        let env = LinkEnv {
            target: &target,
            android_runtime: None,
            sysroot: Some(Path::new("/sr")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
            libstdcxx: None,
        };
        let translate = |flags: &[&str]| {
            let mut args = s(&[
                "-Iinc",
                "-I",
                "headers.c",
                "--target",
                "other-triple",
                "main.o",
            ]);
            args.extend(s(flags));
            assert!(one_step(&args).sources.is_empty());
            let out = link::Linker::RustLld
                .plan(&env, &link_args(args))
                .unwrap()
                .body;
            assert!(!out.iter().any(|a| matches!(
                a.as_str(),
                "-Iinc" | "headers.c" | "--target" | "other-triple"
            )));
            out
        };
        let default = "--dynamic-linker=/lib/ld-linux-aarch64.so.1";
        assert!(translate(&[]).iter().any(|a| a == default));
        for flags in [
            &["-Wl,-I,/custom loader"][..],
            &["-Xlinker", "-I", "-Xlinker", "/custom loader"],
        ] {
            let out = translate(flags);
            assert!(out.windows(2).any(|w| w == ["-I", "/custom loader"]));
            assert!(!out.iter().any(|a| a == default));
        }
    }

    #[test]
    fn onestep_separates_two_token_compile_and_link_flags() {
        let args = s(&[
            "main.c",
            "-B",
            "tools.c",
            "-I",
            "inc",
            "-D",
            "FOO=1",
            "-F",
            "/Frameworks",
            "-L",
            "/lib/dir",
            "-l",
            "m",
            "-framework",
            "Security",
            "-target",
            "wrong-triple",
            "--target=also-wrong",
            "-O2",
            "-o",
            "app",
        ]);
        let OneStep {
            sources, compile, ..
        } = one_step(&args);
        assert_eq!(sources, [(0, None)]);
        assert_eq!(
            compile,
            s(&[
                "-B",
                "tools.c",
                "-I",
                "inc",
                "-D",
                "FOO=1",
                "-F",
                "/Frameworks",
                "-O2"
            ])
        );

        let mut linked = args.clone();
        linked[0] = "0.o".into();
        let link = link_args(linked);
        assert!(!link.contains(&"-B".into()) && !link.contains(&"tools.c".into()));
        assert!(!link.contains(&"-I".into()) && !link.contains(&"inc".into()));
        assert!(!link.contains(&"-D".into()) && !link.contains(&"FOO=1".into()));
        assert!(link.contains(&"-L".into()) && link.contains(&"/lib/dir".into()));
        assert!(link.contains(&"-l".into()) && link.contains(&"m".into()));
        assert!(link.contains(&"-framework".into()) && link.contains(&"Security".into()));
        assert!(link.contains(&"-F".into()) && link.contains(&"/Frameworks".into()));
    }

    #[test]
    fn only_linking_clang_needs_linker_selection() {
        let args = s(&["-fuse-ld=mold", "--ld-path=lld", "-MT", "--ld-path=value"]);
        assert_eq!(clang_args(&args, false), ["-MT", "--ld-path=value"]);
        assert_eq!(clang_args(&args, true), args);
    }

    #[test]
    fn cmake_object_link_drops_include_paths_but_keeps_linker_values() {
        let args = s(&[
            "-Xclang",
            "-fno-pch-timestamp",
            "-isysroot",
            "SDK dir",
            "-isysroot/other",
            "-idirafter",
            "khronos",
            "-iprefixinclude/",
            "-iwithprefixafter",
            "-iwithprefixbeforefirst",
            "-iwithsysroot",
            "looks-like-source.c",
            "-iwithsysroot/SDK Headers",
            "-isystem-after",
            "-shared",
            "-iwithprefixbefore",
            "before.c",
            "-iquote/dir",
            "-iframework/Frameworks",
            "-includeconfig.h",
            "-imacrosmacros.h",
            "-include-pch",
            "prefix.c",
            "-iframeworkwithsysroot",
            "SDK frameworks",
            "src.c.o",
            "-Xlinker",
            "-includefoo",
            "-o",
            "app",
        ]);
        let step = one_step(&args);
        assert!(step.sources.is_empty());
        assert!(step.compile.contains(&"-shared"));
        assert!(!step.compile.contains(&"-includefoo"));
        assert_eq!(
            link_args(args),
            s(&["src.c.o", "-Xlinker", "-includefoo", "-o", "app"])
        );
    }

    #[test]
    fn gcc_queries_go_to_clang() {
        // libbpf's Makefile reads $(CC) -dumpmachine.
        for q in ["-dumpmachine", "-dumpversion", "-print-file-name=libc.so"] {
            assert!(is_compile_only(&s(&[q])), "{q}");
        }
        assert!(!is_compile_only(&s(&["x.o", "-o", "x"])));
    }

    #[test]
    fn requests_libcxx_handles_joined_and_split_flags() {
        let t = Target::parse("x86_64-unknown-linux-gnu").unwrap();
        assert!(requests_libcxx(&s(&["foo.o", "-lc++", "-lc"]), &t));
        assert!(requests_libcxx(&s(&["foo.o", "-lc++abi"]), &t));
        assert!(requests_libcxx(&s(&["foo.o", "-l", "c++", "-l", "c"]), &t));
        assert!(requests_libcxx(&s(&["foo.o", "-l", "c++abi"]), &t));
        for forwarded in [
            &["-Wl,-l,c++"][..],
            &["-Wl,--library=c++"],
            &["-l:libc++.a"],
            &["-Wl,-l,:libc++abi.a"],
            &["-Xlinker", "-lc++"],
        ] {
            assert!(requests_libcxx(&s(forwarded), &t), "{forwarded:?}");
        }
        assert!(!requests_libcxx(
            &s(&["foo.o", "-lc", "-l", "c", "-lm"]),
            &t
        ));
        assert!(!requests_libcxx(&s(&["foo.o", "-l"]), &t));
        // rustc's unwinder on OpenBSD.
        let obsd = Target::parse("x86_64-unknown-openbsd").unwrap();
        assert!(!requests_libcxx(&s(&["foo.o", "-lc++abi", "-lc"]), &obsd));
        assert!(requests_libcxx(&s(&["foo.o", "-lc++", "-lc++abi"]), &obsd));
    }

    #[test]
    fn build_wasm_ld_command_handles_flavor_libcxx_and_components() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let bin = dir.join("bin");
        let gcc_ld = bin.join("gcc-ld");
        std::fs::create_dir_all(&gcc_ld).unwrap();
        let rust_lld = bin.join("rust-lld");
        std::fs::write(&rust_lld, "").unwrap();

        let make_cfg = |spec: &str| Config {
            target: cross_sysroot::Target::parse(spec).unwrap(),
            portable_android: false,
            sysroot: None,
            native_prefix: None,
            libstdcxx: None,
            sdkroot: None,
            rust_sysroot: dir.to_owned(),
            rust_lld: rust_lld.clone(),
            clang: None,
            #[cfg(feature = "embedded-clang")]
            embedded: None,
        };
        let os = |v: &[&str]| -> Vec<OsString> { v.iter().map(OsString::from).collect() };
        let args_of = |cmd: &Command| -> Vec<String> {
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };

        // rustc-style invocation (leading -flavor wasm) without C++.
        let cfg1 = make_cfg("wasm32-wasip1");
        let cmd = build_wasm_ld_command(&cfg1, &os(&["-flavor", "wasm", "a.o", "-l", "c"]), None);
        assert_eq!(Path::new(cmd.get_program()), rust_lld);
        assert_eq!(args_of(&cmd), s(&["-flavor", "wasm", "a.o", "-l", "c"]));

        // rustc-style invocation with C++ inserts -L right after -flavor wasm.
        let libcxx = Path::new("/cache/libcxx");
        let cmd = build_wasm_ld_command(
            &cfg1,
            &os(&["-flavor", "wasm", "a.o", "-l", "c++"]),
            Some(libcxx),
        );
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-l", "c++"])
        );

        // Direct invocation without leading -flavor wasm prepends it.
        let cmd = build_wasm_ld_command(&cfg1, &os(&["a.o", "-lc++"]), Some(libcxx));
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-lc++"])
        );

        // Don't silently fall back to a core module if the component linker is missing.
        let wcld = bin.join(if cfg!(windows) {
            "wasm-component-ld.exe"
        } else {
            "wasm-component-ld"
        });
        let cfg3 = make_cfg("wasm32-wasip3");
        let cmd = build_wasm_ld_command(&cfg3, &os(&["a.o"]), None);
        assert_eq!(Path::new(cmd.get_program()), wcld);

        std::fs::write(&wcld, "").unwrap();
        let cfg2 = make_cfg("wasm32-wasip2");
        let cmd = build_wasm_ld_command(
            &cfg2,
            &os(&["-flavor", "wasm", "a.o", "-l", "c++"]),
            Some(libcxx),
        );
        assert_eq!(Path::new(cmd.get_program()), wcld);
        assert_eq!(
            args_of(&cmd),
            s(&["-flavor", "wasm", "-L", "/cache/libcxx", "a.o", "-l", "c++"])
        );
        let path_env = cmd
            .get_envs()
            .find_map(|(k, v)| (k == "PATH").then_some(v?))
            .expect("PATH should be set with gcc-ld");
        let first = std::env::split_paths(path_env).next().unwrap();
        assert_eq!(first, gcc_ld);
    }

    #[test]
    fn onestep_keeps_flto_for_compile_and_strips_it_for_link() {
        let args = s(&[
            "-flto=thin",
            "-O2",
            "foo.c",
            "-Wl,-plugin-opt=O2,-plugin-opt=mcpu=generic",
            "--thinlto-jobs=4",
            "--lto-O2",
            "-o",
            "foo",
        ]);
        let OneStep {
            sources, compile, ..
        } = one_step(&args);
        assert_eq!(sources, [(2, None)]);
        assert_eq!(compile, s(&["-flto=thin", "-O2"]));

        let mut linked = args.clone();
        linked[2] = "0.o".into();
        let link_in = link_args(linked);
        assert!(link_in.contains(&"-flto=thin".into()));

        let target = cross_sysroot::Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap();
        let env = LinkEnv {
            target: &target,
            android_runtime: None,
            sysroot: Some(Path::new("/sr")),
            sdkroot: None,
            rust_libdir: Path::new("/rust/lib"),
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
            libstdcxx: None,
        };
        let lld = link::Linker::RustLld.plan(&env, &link_in).unwrap().body;
        assert!(!lld.iter().any(|a| a.starts_with("-flto")));
        assert!(lld.contains(&"-plugin-opt=O2".into()));
        assert!(lld.contains(&"-plugin-opt=mcpu=generic".into()));
        assert!(lld.contains(&"--thinlto-jobs=4".into()));
        assert!(lld.contains(&"--lto-O2".into()));
    }

    #[test]
    fn detects_static_glibc_links() {
        assert!(is_static_glibc_error(
            "rust-lld: error: unable to find library -lutil\nrust-lld: error: unable to find library -lc\n"
        ));
        assert!(is_static_glibc_error(
            "rust-lld: error: unable to find library -lgcc_eh"
        ));
        assert!(!is_static_glibc_error(
            "rust-lld: error: unable to find library -lcrypto"
        ));
        assert!(!is_static_glibc_error(
            "rust-lld: error: undefined symbol: foo"
        ));
    }

    #[test]
    fn finds_missing_sdk_headers() {
        assert_eq!(
            missing_sdk_header(
                "\x1b[0;1;31mfatal error: \x1b[0m\x1b[1m'Cocoa/Cocoa.h' file not found\x1b[0m"
            ),
            Some("Cocoa/Cocoa.h")
        );
        assert_eq!(
            missing_sdk_header(
                "src/notify.m:1:9: fatal error: 'Cocoa/Cocoa.h' file not found\n    1 | #import <Cocoa/Cocoa.h>"
            ),
            Some("Cocoa/Cocoa.h")
        );
        assert_eq!(
            missing_sdk_header("x.c:2:10: fatal error: 'CoreText/CoreText.h' file not found"),
            Some("CoreText/CoreText.h")
        );
        assert_eq!(
            missing_sdk_header("x.c:2:10: fatal error: 'sys/syscall.h' file not found"),
            Some("sys/syscall.h")
        );
        assert_eq!(
            missing_sdk_header("x.c:2:10: fatal error: 'mach/mach_vm.h' file not found"),
            Some("mach/mach_vm.h")
        );
        assert_eq!(
            missing_sdk_header("x.c:2:10: fatal error: 'config.h' file not found"),
            None
        );
    }

    #[test]
    fn detects_lto_bitcode_errors_without_false_positives() {
        assert!(is_lto_bitcode_error(
            "rust-lld: error: foo.o: Failed to parse bitcode: Invalid record"
        ));
        assert!(is_lto_bitcode_error(
            "LLVM ERROR: Unsupported stack probing method"
        ));
        assert!(is_lto_bitcode_error(
            "rust-lld: error: Unknown attribute kind (99)"
        ));
        assert!(is_lto_bitcode_error("rust-lld: error: Malformed block"));
        assert!(!is_lto_bitcode_error(
            "rust-lld: error: undefined symbol: foo"
        ));
        assert!(!is_lto_bitcode_error(
            "rust-lld: error: unable to find library -lbar"
        ));
    }

    #[test]
    fn thinlto_bitcode_links_with_rust_lld() {
        let Ok(tc) = cross_sysroot::Toolchain::detect() else {
            return;
        };
        let rust_lld = tc.rust_lld();
        if !rust_lld.is_file() {
            return;
        }
        // Prefer `zig clang` when available because it emits standard upstream
        // LLVM bitcode without Apple-specific attributes.
        let has_zig = Command::new("zig")
            .arg("version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !has_zig {
            return;
        }

        // Pick an installed musl target so linking needs no network downloads.
        let candidate = [
            ("aarch64-unknown-linux-musl", "aarch64-linux-musl"),
            ("x86_64-unknown-linux-musl", "x86_64-linux-musl"),
        ]
        .into_iter()
        .find(|(triple, _)| {
            tc.target_libdir(triple)
                .join("self-contained/crt1.o")
                .is_file()
        });
        let Some((triple, zig_target)) = candidate else {
            return;
        };

        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let src = dir.join("main.c");
        let obj = dir.join("main.o");
        let bin = dir.join("main");
        std::fs::write(
            &src,
            "int add_one(int x) { return x + 1; }\nint main(void) { return add_one(0) - 1; }\n",
        )
        .unwrap();

        let cc_out = Command::new("zig")
            .args([
                "clang",
                &format!("--target={zig_target}"),
                "-flto=thin",
                "-O2",
                "-c",
            ])
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(
            cc_out.status.success(),
            "zig clang -flto=thin failed: {}",
            String::from_utf8_lossy(&cc_out.stderr)
        );

        // Confirm the object is genuine LLVM IR bitcode (raw or Darwin/ELF wrapper).
        let magic = std::fs::read(&obj).unwrap();
        assert!(
            magic.starts_with(b"BC\xc0\xde") || magic.starts_with(b"\xde\xc0\x17\x0b"),
            "expected LLVM bitcode object, got magic {:02x?}",
            &magic[..magic.len().min(4)]
        );

        let target = cross_sysroot::Target::parse(triple).unwrap();
        let rust_libdir = tc.target_libdir(triple);
        let env = LinkEnv {
            target: &target,
            android_runtime: None,
            sysroot: None,
            sdkroot: None,
            rust_libdir: &rust_libdir,
            extra_lib_dirs: vec![],
            late_lib_dirs: vec![],
            cxx: false,
            libstdcxx: None,
        };
        let plan = link::Linker::RustLld
            .plan(
                &env,
                &s(&[
                    "-flto=thin",
                    "-Wl,-plugin-opt=O2,-plugin-opt=mcpu=generic",
                    &obj.display().to_string(),
                    "-o",
                    &bin.display().to_string(),
                ]),
            )
            .unwrap();
        let link_out = cross_sysroot::toolchain::lld_command(&rust_lld)
            .args(plan.args())
            .output()
            .unwrap();
        assert!(
            link_out.status.success(),
            "rust-lld ThinLTO link failed:\nargs: {plan:?}\nstderr: {}",
            String::from_utf8_lossy(&link_out.stderr)
        );
        let elf = std::fs::read(&bin).unwrap();
        assert!(elf.starts_with(b"\x7fELF"), "expected linked ELF binary");
    }
}
