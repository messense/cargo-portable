use std::path::Path;

use anyhow::{Context, Result};

use super::{LinkArg, LinkArgs, LinkEnv, defaults, is_driver_only, read_response};

pub(super) fn plugin_lto(args: &[String]) -> bool {
    LinkArgs::new(args).any(|arg| plugin_option(arg.as_str()).is_some())
}

fn plugin_option(arg: &str) -> Option<&str> {
    arg.strip_prefix("-plugin-opt=")
        .or_else(|| arg.strip_prefix("--plugin-opt="))
}

/// Translate a linker flag for `rust-lld -flavor darwin`.
///
/// `rustc -C linker-plugin-lto` emits GNU gold-style `-plugin-opt=...` flags
/// even on macOS; `ld64.lld` rejects `-plugin-opt=` and expects its own LTO
/// option spellings (`--lto-O<n>`, `-mcpu <cpu>`, `-mllvm <opt>`, etc.).
fn push_darwin_arg(out: &mut Vec<String>, arg: String) {
    if let Some(opt) = plugin_option(&arg) {
        if matches!(opt, "O0" | "O1" | "O2" | "O3") {
            out.push(format!("--lto-{opt}"));
        } else if let Some(cpu) = opt.strip_prefix("mcpu=") {
            out.push("-mcpu".into());
            out.push(cpu.into());
        } else if opt == "emit-llvm" {
            out.push("--lto-emit-llvm".into());
        } else if let Some(jobs) = opt.strip_prefix("jobs=") {
            out.push(format!("--thinlto-jobs={jobs}"));
        } else if let Some(dir) = opt.strip_prefix("cache-dir=") {
            out.push("-cache_path_lto".into());
            out.push(dir.into());
        } else if let Some(policy) = opt.strip_prefix("cache-policy=") {
            out.push(format!("--thinlto-cache-policy={policy}"));
        } else if opt.starts_with('-') {
            out.push("-mllvm".into());
            out.push(opt.into());
        } else {
            out.push(arg);
        }
        return;
    }
    out.push(arg);
}

// Expand once, before interpreting any linker options. Pass the same tokens
// to ld64. Literal @rpath, @loader_path etc. are not response files.
fn expand_darwin_args(args: Vec<String>) -> Result<Vec<String>> {
    fn expand(args: Vec<String>, expanded: &mut Vec<String>, depth: u32) -> Result<()> {
        anyhow::ensure!(depth <= 32, "too many nested linker response files");
        for arg in args {
            // Process substitution (e.g. @/dev/fd/63) is a pipe. Leaving it
            // to ld64 would let it introduce unseen dependency requests.
            if let Some(file) = arg.strip_prefix('@')
                && Path::new(file).exists()
            {
                expand(read_response(file)?, expanded, depth + 1)?;
            } else {
                expanded.push(arg);
            }
        }
        Ok(())
    }
    if !args.iter().any(|arg| arg.starts_with('@')) {
        return Ok(args);
    }
    let mut expanded = Vec::with_capacity(args.len());
    expand(args, &mut expanded, 0)?;
    Ok(expanded)
}

pub(super) fn args(env: &LinkEnv, args: &[String]) -> Result<Vec<String>> {
    let sdk = env
        .sdkroot
        .or(env.sysroot)
        .context("no macOS SDK: set SDKROOT")?;
    platform_args(
        args,
        sdk,
        env.target.arch(),
        "macos",
        env.target.macos_deployment_target(),
        Some(env),
        env.cxx,
    )
}

pub(super) fn ios_platform(target: &crate::apple::Target) -> &'static str {
    if target.platform.triple == crate::ios::DEVICE {
        "ios"
    } else {
        "ios-simulator"
    }
}

pub(super) fn arch_name(cpu: &str) -> &str {
    if cpu == "aarch64" { "arm64" } else { cpu }
}

pub(crate) fn ios_args(
    target: &crate::apple::Target,
    sdk: &Path,
    args: &[String],
    cxx: bool,
) -> Result<Vec<String>> {
    platform_args(
        args,
        sdk,
        target.platform.arch(),
        ios_platform(target),
        target.version.to_string(),
        None,
        cxx,
    )
}

fn platform_args(
    args: &[String],
    sdk: &Path,
    cpu: &str,
    platform: &str,
    mut min: String,
    macos: Option<&LinkEnv>,
    cxx: bool,
) -> Result<Vec<String>> {
    let (_, libs) = defaults(args);
    let mut user = Vec::new();
    let mut arch = arch_name(cpu).to_string();
    let mut it = LinkArgs::new(args);
    while let Some(arg) = it.next() {
        let a = match arg {
            LinkArg::Driver(a) => a,
            LinkArg::Linker(a) => {
                push_darwin_arg(&mut user, a.into());
                continue;
            }
        };
        if a == "-isysroot" || a == "--sysroot" || a == "-iframework" {
            // rustc's -isysroot names Xcode's SDK on macOS, whose .tbd files
            // rust-lld may not read; the SDK comes from LinkEnv instead.
            // -iframework only adds a header search path.
            it.value();
        } else if a.starts_with("--sysroot=") {
        } else if let Some(v) = a.strip_prefix("-mmacosx-version-min=") {
            if macos.is_some() {
                min = v.to_string();
            }
        } else if a == "-arch" {
            arch = it.value().map_or(arch, String::from);
        } else if a == "-l" {
            // ld64 (rust-lld -flavor darwin) only accepts joined `-l<name>`.
            if let Some(lib) = it.value() {
                user.push(format!("-l{lib}"));
            }
        } else if a == "-dynamiclib" || a == "-shared" {
            user.push("-dylib".into());
        } else if a == "-ObjC" {
            user.push(a.into());
        } else if super::link_operands(a) > 0 {
            user.push(a.into());
            for _ in 0..super::link_operands(a) {
                user.push(
                    it.value()
                        .with_context(|| format!("missing operand for {a}"))?
                        .into(),
                );
            }
        } else if matches!(
            a,
            "-pie" | "-no-pie" | "-nostdinc" | "-nostdinc++" | "-nostdlibinc" | "-nobuiltininc"
        ) || is_driver_only(a)
        {
        } else {
            push_darwin_arg(&mut user, a.into());
        }
    }
    if macos.is_none_or(|env| env.sdkroot.is_none()) {
        user = expand_darwin_args(user)?;
    }
    if macos.is_none_or(|env| env.target.macos_version.is_some()) {
        // ld64 uses the last platform version. Drop overrides after unpacking
        // -Wl and -Xlinker so only the pinned -platform_version reaches lld.
        let mut skip = 0;
        let mut keep = true;
        user.retain(|arg| {
            if skip > 0 {
                skip -= 1;
                return keep;
            }
            // ld64-only spellings can consume the generated -lSystem too.
            // Keep them out of the cross-platform compiler option table.
            skip = match arg.as_str() {
                "-map" | "-exported_symbol" | "-unexported_symbol" | "-unexported_symbols_list" => {
                    1
                }
                _ => super::link_operands(arg),
            };
            keep = !matches!(
                arg.as_str(),
                "-platform_version"
                    | "-macos_version_min"
                    | "-macosx_version_min"
                    | "-iphoneos_version_min"
                    | "-ios_version_min"
                    | "-ios_simulator_version_min"
                    | "-ios-simulator_version_min"
            );
            if macos.is_none() && matches!(arg.as_str(), "-syslibroot" | "-arch") {
                keep = false;
            }
            keep
        });
        if macos.is_none() {
            anyhow::ensure!(skip == 0, "missing operand for iOS linker option");
        }
    }
    let relocatable = super::is_relocatable(&user);
    // objc2 (e.g. via rfd) requests the framework even for dynamic class
    // lookup. Before Big Sur, load it if present without resolving any APIs.
    if macos.is_some_and(|env| env.sdkroot.is_none())
        && user.iter().any(|a| a == "UniformTypeIdentifiers")
        && sdk.join(cross_sysroot::DARWIN_WEAK_UTI).is_file()
        && !user.iter().enumerate().any(|(i, arg)| {
            let dir = match arg.as_str() {
                "-F" => user.get(i + 1).map(String::as_str),
                _ => arg.strip_prefix("-F"),
            };
            dir.is_some_and(|d| {
                Path::new(d)
                    .join("UniformTypeIdentifiers.framework")
                    .is_dir()
            })
        })
    {
        for i in 1..user.len() {
            if user[i] == "UniformTypeIdentifiers"
                && matches!(user[i - 1].as_str(), "-framework" | "-weak_framework")
            {
                user[i - 1] = "-weak_library".into();
                user[i] = sdk
                    .join(cross_sysroot::DARWIN_WEAK_UTI)
                    .display()
                    .to_string();
            }
        }
    }
    let sdk_version = cross_sysroot::darwin_sdk_version(sdk).unwrap_or_else(|_| min.clone());
    let mut out: Vec<String> = [
        "-arch",
        &arch,
        "-platform_version",
        platform,
        &min,
        &sdk_version,
    ]
    .map(String::from)
    .into();
    out.push("-syslibroot".into());
    out.push(sdk.display().to_string());
    if !relocatable {
        // rustc runs dsymutil after lld exits. Keep its native LTO objects
        // beside this output so concurrent links don't share a directory.
        if plugin_lto(args)
            && !user.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "-object_path_lto" | "--lto-emit-llvm" | "-S" | "-s"
                )
            })
            && let Some(pair) = user.windows(2).rfind(|w| w[0] == "-o")
        {
            out.push("-object_path_lto".into());
            out.push(format!("{}.lto", pair[1]));
        }
        if !user
            .iter()
            .any(|a| a == "-headerpad_max_install_names" || a == "-headerpad")
        {
            out.push("-headerpad_max_install_names".into());
        }
        out.push("-no_warn_duplicate_libraries".into());
    }
    out.extend(
        macos
            .into_iter()
            .flat_map(|env| &env.extra_lib_dirs)
            .map(|d| format!("-L{}", d.display())),
    );
    out.extend(user);
    if libs {
        if cxx {
            out.push("-lc++".into());
        }
        out.push("-lSystem".into());
    }
    Ok(out)
}

#[test]
fn darwin_preserves_literal_arguments_when_stat_fails() {
    let args = vec![
        "-rpath".to_owned(),
        format!("@loader_path/{}", "x".repeat(4096)),
    ];
    assert_eq!(expand_darwin_args(args.clone()).unwrap(), args);
}
