//! Standalone iOS C and C++ have no generated sysroot, Cargo wrappers or target rust-std.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, ensure};
use cross_sysroot::{Toolchain, clang};

use super::{DriverArgs, args, compile_and_link};
use crate::{apple, env_vars, ios, link, run_child};

impl DriverArgs {
    pub fn run_ios(self, target: &apple::Target) -> Result<ExitCode> {
        self.run_ios_driver(target, false)
    }

    pub fn run_ios_driver(mut self, target: &apple::Target, cxx: bool) -> Result<ExitCode> {
        let platform = target.platform;
        ensure!(ios::matches_spec(platform.triple), "expected an iOS target");
        self.normalize_cpu(platform.arch());
        let hint = if platform.triple == ios::DEVICE {
            "iPhoneOS"
        } else {
            "iPhoneSimulator"
        };
        let mut sdk = std::env::var_os(env_vars::SDKROOT)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from);
        let mut flags = Vec::new();
        let mut builtin_headers = true;
        let mut cxx_headers = cxx;
        let mut link_cxx = cxx;
        if cxx && let Some(name) = args::take_stdlib(&mut self.args) {
            ensure!(
                matches!(name.as_str(), "libc++" | "platform"),
                "iOS requires libc++, not {name}"
            );
        }
        for (_, group) in args::groups(&self.args) {
            let flag = group[0].as_str();
            // These driver options can rewrite even an explicit --target,
            // yielding 32-bit Mach-O or a different object format entirely.
            ensure!(
                !matches!(
                    flag,
                    "-m16"
                        | "-m32"
                        | "-mx32"
                        | "-maix32"
                        | "-miamcu"
                        | "-mbig-endian"
                        | "-EB"
                        | "-mabi=ilp32"
                ),
                "{flag} conflicts with {target}"
            );
            builtin_headers &= !matches!(flag, "-nostdinc" | "-nobuiltininc");
            cxx_headers &= !matches!(flag, "-nostdinc" | "-nostdinc++" | "-nostdlibinc");
            link_cxx &= flag != "-nostdlib++";
            if matches!(flag, "-isysroot" | "--sysroot") {
                sdk = Some(
                    group
                        .get(1)
                        .with_context(|| format!("{flag} needs an SDK path"))?
                        .into(),
                );
            } else if let Some(path) = flag
                .strip_prefix("--sysroot=")
                .or_else(|| flag.strip_prefix("-isysroot"))
            {
                sdk = Some(path.strip_prefix('=').unwrap_or(path).into());
            } else if flag == "-arch" {
                let arch = group.get(1).context("-arch needs an architecture")?;
                ensure!(
                    arch == platform.arch() || (arch == "arm64" && platform.arch() == "aarch64"),
                    "-arch {arch} conflicts with {target}"
                );
            } else if !(flag.starts_with("-m") && flag.contains("-version-min=")) {
                flags.extend_from_slice(group);
            }
        }
        if let Some(root) = &sdk {
            ensure!(
                root.is_dir(),
                "{} is not a directory; set SDKROOT or -isysroot to an {hint} SDK",
                root.display()
            );
        }
        let prefix = self
            .native_prefix
            .as_deref()
            .map(crate::resolve_native_prefix)
            .transpose()?;
        if let Some(dir) = &prefix
            && (!args::is_compile_only(&flags)
                || super::query::Query::driver_query(&flags).is_some())
        {
            for sub in ["lib", "lib64"] {
                flags.push(format!("-L{}", dir.join(sub).display()));
            }
        }
        if let Some(query) = super::query::Query::driver_query(&flags) {
            return query.print_ios(sdk.as_deref(), &flags);
        }
        if args::groups(&flags)
            .any(|(_, g)| matches!(g[0].as_str(), "-print-sysroot" | "--print-sysroot"))
        {
            #[allow(clippy::print_stdout)]
            {
                println!("{}", sdk.unwrap_or_default().display());
            }
            return Ok(ExitCode::SUCCESS);
        }
        ensure!(
            !cxx || sdk.is_some(),
            "C++ for {target} requires an {hint} SDK; set SDKROOT or pass -isysroot"
        );
        let compile = |clang: &clang::Clang| -> Result<_> {
            let mut cmd = clang.isolated_command();
            if cxx {
                // Clang otherwise prefers libc++ next to the host compiler.
                cmd.args(["--driver-mode=g++", "-nostdinc++"]);
            }
            cmd.arg(format!(
                "--target={}",
                platform.clang_triple_at(target.version)
            ))
            .env_remove(env_vars::SDKROOT)
            .env_remove(platform.deployment_env);
            if let Some(root) = &sdk {
                cmd.arg("-isysroot").arg(root);
                if cxx_headers {
                    let headers = root.join("usr/include/c++/v1");
                    ensure!(
                        headers.is_dir(),
                        "{hint} SDK lacks libc++ headers at {}",
                        headers.display()
                    );
                    cmd.arg("-isystem").arg(headers);
                }
            } else {
                // Keep Clang's builtin headers but never search host libc headers.
                cmd.arg("-nostdlibinc");
            }
            if builtin_headers && let Some(dir) = &clang.zig_builtins {
                cmd.arg("-isystem").arg(dir);
            }
            if let Some(dir) = &prefix {
                cmd.arg("-isystem").arg(dir.join("include"));
            }
            Ok(cmd)
        };
        if args::is_compile_only(&flags) {
            let clang = clang::for_apple_driver(platform.triple, None, crate::warn_fallback)?;
            return run_child(compile(&clang)?.args(args::clang_args(&flags, false)), true);
        }
        let sdk = sdk.as_deref().with_context(|| {
            format!("linking {target} requires an {hint} SDK; set SDKROOT or pass -isysroot")
        })?;
        if link::defaults(&flags).1 {
            ensure!(
                ["libSystem.tbd", "libSystem.dylib"]
                    .iter()
                    .any(|file| sdk.join("usr/lib").join(file).is_file()),
                "{} lacks usr/lib/libSystem.tbd; set SDKROOT or -isysroot to an {hint} SDK",
                sdk.display()
            );
        }
        let rust = Toolchain::probe_for_driver()?;
        let step = args::one_step(&flags);
        let driver = || clang::for_apple_driver(platform.triple, Some(&rust), crate::warn_fallback);
        let availability = link::defaults(&flags).1
            && !link::is_relocatable(&flags)
            && sdk.join("usr/include/dispatch/dispatch.h").is_file();
        // Stub-only SDKs have no dispatch headers. Object-only links can
        // still work without a compiler if nothing needs the helper.
        let clang = if !step.sources.is_empty() {
            Some(driver()?)
        } else if availability {
            driver().ok()
        } else {
            None
        };
        let object_only = step.sources.is_empty();
        let link = |objects: Vec<String>| {
            let args = link::darwin::ios_args(target, sdk, &objects, link_cxx)?;
            let mut cmd = rust.toolchain().lld("darwin");
            cmd.args(args);
            if availability && let Some(cc) = &clang {
                match cross_sysroot::compiler_rt::ios_availability(
                    cc,
                    &platform.clang_triple_at(target.version),
                    sdk,
                ) {
                    Ok(archive) => {
                        cmd.arg(archive);
                    }
                    Err(err) if object_only => {
                        let code = run_child(&mut cmd, false)?;
                        if code != ExitCode::SUCCESS {
                            eprintln!(
                                "cargo-portable: note: could not prepare the iOS availability helper: {err:#}"
                            );
                        }
                        return Ok(code);
                    }
                    Err(err) => return Err(err),
                }
            }
            run_child(&mut cmd, false)
        };
        if object_only {
            return link(args::link_args(flags));
        }
        let clang = clang.as_ref().context("missing clang")?;
        compile_and_link(
            &flags,
            step,
            |_, _| compile(clang),
            |mut cmd| run_child(&mut cmd, false),
            link,
        )
    }
}
