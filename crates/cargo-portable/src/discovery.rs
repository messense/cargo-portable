//! Read-only discovery. Never prepare sysroots, wrapper directories or packs here.
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};
use cargo_portable::{Libc, Target, Toolchain, UNIVERSAL2, expand_targets};
use cross_sysroot::{cache, clang, glibc, msvc_sdk, toolchain};
use serde_json::json;

fn baseline(t: &Target) -> Option<String> {
    match t.libc {
        Libc::Glibc(v) => Some(format!("glibc {v}")),
        Libc::Bsd(_, major, minor) => Some(format!("{} {major}.{minor}", t.pack_part())),
        Libc::Darwin => Some(format!("macOS {}", t.macos_deployment_target())),
        _ => None,
    }
}

pub fn list(json: bool) -> Result<ExitCode> {
    let tc = Toolchain::detect_read_only();
    if let Err(e) = &tc {
        eprintln!("Rust installation status unknown: {e:#}");
    }
    if !json {
        println!(
            "{:<36} {:<13} {:<14} CLANG TARGET",
            "SUPPORTED TARGET", "RUST STD", "BASELINE"
        );
    }
    let mut rows = Vec::new();
    for spec in Target::supported_triples().chain([UNIVERSAL2]) {
        let (targets, _) = expand_targets(&[spec])?;
        let installed = tc.as_ref().ok().map(|tc| {
            targets
                .iter()
                .all(|t| tc.check_target_installed(&t.triple).is_ok())
        });
        if json {
            let mappings: Vec<_> = targets
                .iter()
                .map(|t| {
                    json!({
                        "rust": t.triple, "clang": t.clang_triple(), "baseline": baseline(t),
                    })
                })
                .collect();
            rows.push(json!({"target": spec, "installed": installed, "mappings": mappings}));
        } else {
            let status = match installed {
                Some(true) => "installed",
                Some(false) => "not installed",
                None => "unknown",
            };
            for t in targets {
                let clang = t.clang_triple();
                let base = baseline(&t).unwrap_or_else(|| "-".into());
                print!("{spec:<36} {status:<13} {base:<14} {clang}");
                if spec != t.triple {
                    print!(" (Rust: {})", t.triple);
                }
                println!();
            }
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    }
    Ok(ExitCode::SUCCESS)
}

fn check_baseline(t: &Target) -> Result<()> {
    match t.libc {
        Libc::Glibc(_) => glibc::check_version(t)?,
        Libc::Bsd(..) => {
            let default = Target::parse(&t.triple)?;
            ensure!(
                t.bsd_version() >= default.bsd_version(),
                "{t} is too old; use {default} or later"
            );
        }
        Libc::Darwin => {
            let version = t.macos_deployment_target();
            let parts: Vec<_> = version.split('.').collect();
            ensure!(
                (1..=3).contains(&parts.len()) && parts.iter().all(|p| p.parse::<u16>().is_ok()),
                "invalid macOS deployment target `{version}`; unset MACOSX_DEPLOYMENT_TARGET or use e.g. 11.0"
            );
        }
        _ => {}
    }
    Ok(())
}

fn check_sdk(t: &Target) -> Result<()> {
    match t.libc {
        Libc::Msvc => {
            let root = msvc_sdk::locate(t)?;
            for dir in msvc_sdk::lib_dirs(&root, t)? {
                ensure!(
                    dir.is_dir(),
                    "missing {}; fix CARGO_PORTABLE_MSVC_SDK or run `cargo portable fetch-msvc-sdk --arch {}`",
                    dir.display(),
                    t.arch()
                );
            }
            println!("[ok] MSVC SDK: {}", root.display());
        }
        Libc::Darwin => match std::env::var_os("SDKROOT").map(PathBuf::from) {
            Some(root) => {
                ensure!(
                    root.join("usr/lib/libSystem.tbd").is_file(),
                    "SDKROOT={} lacks usr/lib/libSystem.tbd; unset SDKROOT to use bundled stubs or point it to a macOS SDK",
                    root.display()
                );
                println!("[ok] macOS SDK: {}", root.display());
            }
            None => println!(
                "[optional] Using bundled macOS stubs. For a full SDK, set SDKROOT to the path from `cargo portable fetch-macos-sdk`."
            ),
        },
        Libc::Mingw => println!("[info] The first build may download rust-mingw import libraries."),
        _ => {}
    }
    Ok(())
}

fn check_cache() -> Result<()> {
    let root = std::path::absolute(cache::root()?)?;
    for path in root.ancestors() {
        if !path.try_exists()? {
            continue;
        }
        let meta = path.metadata()?;
        ensure!(meta.is_dir(), "{} is not a directory", path.display());
        ensure!(
            !meta.permissions().readonly(),
            "{} is read-only",
            path.display()
        );
        let state = if path == root {
            "exists"
        } else {
            "not created yet"
        };
        println!("[ok] Cache: {} ({state})", root.display());
        return Ok(());
    }
    bail!("no accessible parent for {}", root.display())
}

fn check_clang(t: &Target) -> Result<()> {
    let c = clang::find(t)?;
    println!("[optional] C/C++: {} ({})", c.exe.display(), c.version()?);
    if t.libc == Libc::Msvc {
        println!("[optional] C++ uses the MSVC SDK");
    } else {
        println!("[optional] C++ pack: {}", c.libcxx_pack(t)?.name());
    }
    Ok(())
}

pub fn doctor(targets: &[Target]) -> Result<ExitCode> {
    let mut code = ExitCode::SUCCESS;
    let mut check = |result: Result<()>| {
        if let Err(e) = result {
            println!("[blocker] {e:#}");
            code = ExitCode::FAILURE;
        }
    };
    let tc = Toolchain::detect_read_only();
    match &tc {
        Ok(tc) => {
            println!(
                "[ok] rustc {} ({}), sysroot: {}",
                tc.release,
                tc.host,
                tc.sysroot.display()
            );
            let lld = tc.rust_lld();
            println!("rust-lld: {}", lld.display());
            check(
                toolchain::run(tc.lld("gnu").arg("--version"))
                    .context("cannot run rust-lld; reinstall the selected Rust toolchain"),
            );
        }
        Err(e) => check(Err(anyhow::anyhow!(
            "install the selected Rust toolchain or fix RUSTC: {e:#}"
        ))),
    }
    check(check_cache().context("set CARGO_PORTABLE_CACHE_DIR to a writable directory"));
    for t in targets {
        println!("Target: {t} (clang: {})", t.clang_triple());
        if !Target::supported_triples().any(|s| s == t.triple) {
            check(Err(anyhow::anyhow!(
                "unsupported mapping `{t}`; see `cargo portable targets`"
            )));
            continue;
        }
        if let Some(base) = baseline(t) {
            println!("Deployment baseline: {base}");
            check(check_baseline(t));
        }
        if let Ok(tc) = &tc {
            let lib = tc.target_libdir(&t.triple);
            check(tc.check_target_installed(&t.triple).and_then(|()| {
                println!("[ok] Rust standard library: {}", lib.display());
                if matches!(t.libc, Libc::Musl | Libc::Wasi) {
                    ensure!(
                        lib.join("self-contained/libc.a").is_file(),
                        "missing self-contained/libc.a; reinstall the {} Rust target",
                        t.triple
                    );
                }
                Ok(())
            }));
        }
        check(check_sdk(t));
        if let Err(e) = check_clang(t) {
            println!(
                "[optional] {e:#}; for native dependencies set CLANG to a working clang or zig"
            );
        }
    }
    Ok(code)
}
