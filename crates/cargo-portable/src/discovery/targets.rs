//! Supported target catalog and `cargo portable targets` rendering.

use std::process::ExitCode;

use anyhow::Result;
use cargo_portable::{Libc, Target, expand_targets};
use serde::Serialize;

use crate::cargo_config::CargoConfig;
use crate::cli::target::TargetKind;

pub(super) fn baseline(t: &Target) -> Option<String> {
    match t.libc {
        Libc::Android(api) => Some(format!("Android API {api}")),
        Libc::Ohos if t.arch() == "loongarch64" => Some("experimental".into()),
        Libc::Glibc(v) => Some(format!("glibc {v}")),
        Libc::Bsd(_, major, minor) => Some(format!("{} {major}.{minor}", t.pack_part())),
        Libc::Darwin => Some(format!("macOS {}", t.macos_deployment_target())),
        Libc::Solarish(cross_sysroot::Solarish::Illumos) if t.arch() == "aarch64" => {
            Some("Braich 151059".into())
        }
        Libc::Haiku => Some("Haiku R1/beta6".into()),
        Libc::Solarish(cross_sysroot::Solarish::Solaris) => Some("Solaris 11.4".into()),
        _ => None,
    }
}

#[derive(Serialize)]
struct Mapping {
    baseline: Option<String>,
    clang: Option<String>,
    rust: String,
}

#[derive(Serialize)]
struct TargetRow {
    installed: Option<bool>,
    mappings: Vec<Mapping>,
    target: String,
}

pub fn list(json: bool, config: Result<&CargoConfig>) -> Result<ExitCode> {
    let tc = config.and_then(CargoConfig::toolchain);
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
    for spec in TargetKind::supported_specs() {
        // Show a usable example for targets without a default API.
        let android_spec;
        let spec = if cross_sysroot::android::TRIPLES.contains(&spec) {
            let floor = cross_sysroot::android::minimum_api(spec.split('-').next().unwrap());
            android_spec = format!("{spec}.{floor}");
            &android_spec
        } else {
            spec
        };
        let kind = TargetKind::of(spec);
        let mappings: Vec<_> = match kind {
            TargetKind::Wasm(_) | TargetKind::Sgx => {
                vec![Mapping {
                    rust: spec.to_owned(),
                    clang: kind.standalone_only().then(|| spec.to_owned()),
                    baseline: None,
                }]
            }
            TargetKind::Apple(_, platform) => {
                vec![Mapping {
                    rust: spec.to_owned(),
                    clang: Some(platform.clang_triple()),
                    baseline: Some(format!("{} {}", platform.name, platform.floor)),
                }]
            }
            TargetKind::Native => expand_targets(&[spec])?
                .0
                .into_iter()
                .map(|t| Mapping {
                    baseline: baseline(&t),
                    clang: Some(t.clang_triple()),
                    rust: t.triple,
                })
                .collect(),
        };
        let installed = tc.as_ref().ok().map(|tc| {
            mappings
                .iter()
                .all(|m| tc.check_target_installed(&m.rust).is_ok())
        });
        if json {
            rows.push(TargetRow {
                target: spec.to_owned(),
                installed,
                mappings,
            });
        } else {
            let status = match installed {
                Some(true) => "installed",
                Some(false) => "not installed",
                None => "unknown",
            };
            for Mapping {
                rust,
                clang,
                baseline,
            } in mappings
            {
                let base = baseline.as_deref().unwrap_or("-");
                let clang = clang.as_deref().unwrap_or("- (Rust only)");
                print!("{spec:<36} {status:<13} {base:<14} {clang}");
                if spec != rust {
                    print!(" (Rust: {rust})");
                } else if let Some(label) = kind.list_label() {
                    print!(" ({label})");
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
