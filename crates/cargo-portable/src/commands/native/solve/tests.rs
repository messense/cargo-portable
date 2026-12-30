use super::*;
use crate::commands::native::Request;
use cross_sysroot::native::{DevelopmentInput, MissingDevelopment};
use serde_json::json;

fn modules<const N: usize>(names: [&str; N]) -> ArchiveInputs {
    names
        .into_iter()
        .map(|name| format!("lib/pkgconfig/{name}.pc"))
        .collect()
}

fn request(modules: serde_json::Value) -> Request {
    crate::commands::native::manifest::requests(&json!({
        "targets": ["aarch64-unknown-linux-gnu"], "modules": modules
    }))
    .unwrap()
    .into_values()
    .next()
    .unwrap()
}

fn arm() -> Platform {
    Platform::for_target(&cross_sysroot::Target::parse("aarch64-unknown-linux-gnu").unwrap())
        .unwrap()
}

fn record(name: &str, build: &str, deps: &[&str]) -> RepoDataRecord {
    let file = format!("{name}-1-{build}.conda");
    serde_json::from_value(serde_json::json!({
        "name": name, "version": "1", "build": build, "build_number": 0,
        "subdir": "linux-aarch64", "depends": deps, "size": 10, "sha256": "ab".repeat(32),
        "fn": file, "url": format!("{CHANNEL}/linux-aarch64/{file}"), "channel": CHANNEL,
    }))
    .unwrap()
}

fn missing(module: &str) -> anyhow::Error {
    MissingModules(BTreeMap::from([(
        module.to_owned(),
        format!("app → {module}"),
    )]))
    .into()
}

#[test]
fn loads_only_selected_dependencies_and_backtracks_when_they_conflict() -> Result<()> {
    let pins = complete(
        arm(),
        &request(json!({"app":{"package":"app"}})),
        |name| {
            Ok(match name {
                "app" => {
                    let mut latest = record(name, "new", &["runtime >=2"]);
                    latest.package_record.build_number = 2;
                    let mut current = record(name, "current", &["runtime", "helper"]);
                    current.package_record.build_number = 1;
                    vec![record(name, "old", &["obsolete"]), current, latest]
                }
                "runtime" => vec![record(name, "a", &[])],
                "helper" => vec![record(name, "a", &["runtime"])],
                _ => panic!("unexpected shard {name}"),
            })
        },
        |_| Ok(()),
        |_| Ok(modules(["app"])),
    )?;
    assert_eq!(
        pins.iter().map(|p| p.filename.as_str()).collect::<Vec<_>>(),
        [
            "app-1-current.conda",
            "helper-1-a.conda",
            "runtime-1-a.conda"
        ]
    );
    Ok(())
}

#[test]
fn split_inputs_require_the_exact_provider_and_exclude_tool_dependencies() -> Result<()> {
    let shared = DevelopmentInput::Include("lib/demo/include".into());
    let resolve = |dependency: &str, competing: bool| {
        complete(
            arm(),
            &request(json!({"demo":{"package":"libdemo"}, "client":{"package":"client"}})),
            |name| {
                Ok(match name {
                    "libdemo" | "client" | "python" => vec![record(name, "a", &[])],
                    "demo" => vec![record(name, "b", &[dependency, "python"])],
                    "client-devel" if competing => vec![record(name, "b", &["client ==1 a"])],
                    _ => vec![],
                })
            },
            |pins| {
                if !pins.iter().any(|p| p.filename == "demo-1-b.conda") {
                    return Err(MissingDevelopment(BTreeMap::from([
                        ("client-1-a.conda".into(), BTreeSet::from([shared.clone()])),
                        (
                            "libdemo-1-a.conda".into(),
                            BTreeSet::from([
                                shared.clone(),
                                DevelopmentInput::Library("lib/libdemo.so".into()),
                            ]),
                        ),
                    ]))
                    .into());
                }
                Ok(())
            },
            |p| {
                Ok(match p.filename.as_str() {
                    "libdemo-1-a.conda" => modules(["demo"]),
                    "client-1-a.conda" => modules(["client"]),
                    _ => ["lib/demo/include/nested/demo.h", "lib/libdemo.so"]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                })
            },
        )
    };
    let pins = resolve("libdemo ==1 a", false)?;
    assert_eq!(pins.len(), 3);
    assert!(resolve("libdemo >=1", false).is_err());
    assert!(resolve("libdemo ==1 other", false).is_err());
    assert!(
        resolve("libdemo ==1 a", true)
            .err()
            .unwrap()
            .to_string()
            .contains("ambiguous")
    );
    Ok(())
}

#[test]
fn macos_floor_selects_compatible_openssl() -> Result<()> {
    // Reduced osx-64 shard records. Older builds omit the __osx constraint.
    let openssl = |version: &str, build: &str, deps: &[&str]| {
        let file = format!("openssl-{version}-{build}.conda");
        serde_json::from_value(serde_json::json!({
            "name": "openssl", "version": version, "build": build, "build_number": 0,
            "subdir": "osx-64", "depends": deps, "fn": file,
            "url": format!("{CHANNEL}/osx-64/{file}"), "channel": CHANNEL,
        }))
    };
    let old = openssl("3.3.0", "hd75f5a5_0", &[])?;
    let new = openssl("3.6.5", "h332eb6d_0", &["__osx >=11.0"])?;
    for (floor, expected) in [("10.12", &old), ("11.0", &new)] {
        let target = cross_sysroot::Target::parse(&format!("x86_64-apple-darwin.{floor}"))?;
        let selected = solve_once(
            Platform::for_target(&target)?,
            vec![&old, &new],
            vec!["openssl >=3,<4".parse()?],
            &[],
        )?;
        assert_eq!(selected, std::slice::from_ref(expected));
    }
    Ok(())
}

#[test]
fn package_bounds_apply_to_probes_and_shared_provider_selection() -> Result<()> {
    let resolve = |declarations| {
        complete(
            arm(),
            &request(declarations),
            |name| {
                if name != "freetype" {
                    return Ok(vec![]);
                }
                let mut newer = record(name, "new", &[]);
                newer.package_record.version = "2".parse()?;
                Ok(vec![record(name, "old", &[]), newer])
            },
            |_| Ok(()),
            |_| Ok(modules(["freetype2", "alias"])),
        )
    };
    for modules in [
        json!({"freetype2":">=1,<2"}),
        json!({"freetype2":"*","alias":{"package":"freetype","version":"<2"}}),
        json!({"freetype2":"*","alias":"<2"}),
        json!({"freetype2":{"package":"freetype"},"alias":"<2"}),
    ] {
        let pins = resolve(modules)?;
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].filename, "freetype-1-old.conda");
    }
    assert!(resolve(json!({"freetype2":">=2","alias":"<2"})).is_err());
    assert!(
        resolve(json!({"freetype2":"<2","alias":{"package":"freetype","version":">=2"}})).is_err()
    );
    Ok(())
}

#[test]
fn module_only_requests_verify_providers_and_follow_missing_requirements() -> Result<()> {
    let request = request(json!({"alsa":">=1", "libxml-2.0":"*"}));
    let pins = complete(
        arm(),
        &request,
        |name| {
            Ok(match name {
                "alsa" | "alsa-lib" | "libxml2-devel" | "zlib" => vec![record(name, "a", &[])],
                _ => vec![],
            })
        },
        |pins| {
            if pins.iter().any(|p| p.filename == "zlib-1-a.conda") {
                Ok(())
            } else {
                Err(missing("zlib"))
            }
        },
        |pin| {
            Ok(modules([match pin.filename.as_str() {
                "alsa-lib-1-a.conda" => "alsa",
                "libxml2-devel-1-a.conda" => "libxml-2.0",
                "zlib-1-a.conda" => "zlib",
                _ => "unrelated",
            }]))
        },
    )?;
    assert_eq!(
        pins.iter().map(|p| p.filename.as_str()).collect::<Vec<_>>(),
        [
            "alsa-lib-1-a.conda",
            "libxml2-devel-1-a.conda",
            "zlib-1-a.conda"
        ]
    );
    Ok(())
}

#[test]
fn discovery_rejects_ambiguous_or_unverified_candidates() {
    let request = request(json!({"foo":"*"}));
    for (has_module, corrupt, expected) in [
        (true, false, "ambiguous providers"),
        (true, true, "package hash"),
        (false, false, "no verified provider"),
    ] {
        let error = complete(
            arm(),
            &request,
            |name| {
                Ok(match name {
                    "foo" | "libfoo" => vec![record(name, "a", &[])],
                    _ => vec![],
                })
            },
            |_| panic!("unverified selection"),
            |pin| {
                if corrupt && pin.filename.starts_with("libfoo-") {
                    anyhow::bail!("package hash mismatch");
                }
                Ok(if has_module {
                    modules(["foo"])
                } else {
                    modules([])
                })
            },
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains(expected), "{error:#}");
    }
}

#[test]
fn unsatisfiable_providers_do_not_make_discovery_ambiguous() -> Result<()> {
    for dependency in ["runtime >=2", "missing", "helper"] {
        let pins = complete(
            arm(),
            &request(json!({"demo":"*"})),
            |name| {
                Ok(match name {
                    "demo" => vec![record(name, "a", &[dependency])],
                    "helper" => vec![record(name, "a", &["runtime >=2"])],
                    "runtime" | "libdemo" => vec![record(name, "a", &[])],
                    _ => vec![],
                })
            },
            |_| Ok(()),
            |_| Ok(modules(["demo"])),
        )?;
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].filename, "libdemo-1-a.conda");
    }
    Ok(())
}

#[test]
fn direct_providers_choose_compatible_builds_and_recheck_ownership() -> Result<()> {
    let resolve = |provider: serde_json::Value, old_has_module: bool| {
        let request = request(json!({"openssl":provider,"libpq":"*"}));
        complete(
            arm(),
            &request,
            |name| {
                Ok(match name {
                    "openssl" => {
                        let mut newer = record(name, "new", &[]);
                        newer.package_record.build_number = 1;
                        vec![record(name, "old", &[]), newer]
                    }
                    "libpq" => vec![record(name, "a", &["openssl 1 old"])],
                    _ => vec![],
                })
            },
            |pins| {
                if pins.iter().any(|p| p.filename.starts_with("libpq-")) {
                    Ok(())
                } else {
                    Err(missing("libpq"))
                }
            },
            |pin| {
                Ok(match pin.filename.as_str() {
                    "libpq-1-a.conda" => modules(["libpq"]),
                    "openssl-1-old.conda" if !old_has_module => modules([]),
                    _ => modules(["openssl"]),
                })
            },
        )
    };
    for provider in [json!("*"), json!({"package":"openssl"})] {
        let pins = resolve(provider.clone(), true)?;
        assert_eq!(
            pins.iter().map(|p| p.filename.as_str()).collect::<Vec<_>>(),
            ["libpq-1-a.conda", "openssl-1-old.conda"]
        );
        let error = resolve(provider, false)
            .err()
            .expect("accepted a different provider");
        assert!(
            error.to_string().contains("openssl-1-old.conda"),
            "{error:#}"
        );
    }
    Ok(())
}

#[test]
fn inferred_dependency_cannot_replace_a_selected_runtime() {
    let request = request(json!({"app":"*"}));
    let error = complete(
        arm(),
        &request,
        |name| {
            Ok(match name {
                "app" => vec![record(name, "a", &["runtime"])],
                "runtime" => {
                    let mut newer = record(name, "new", &[]);
                    newer.package_record.build_number = 1;
                    vec![record(name, "old", &[]), newer]
                }
                "helper" => vec![record(name, "a", &["runtime 1 old"])],
                _ => vec![],
            })
        },
        |pins| {
            assert!(pins.iter().any(|p| p.filename == "runtime-1-new.conda"));
            Err(missing("helper"))
        },
        |_| Ok(modules(["app", "helper"])),
    )
    .err()
    .unwrap();
    assert!(error.to_string().contains("app → helper"), "{error:#}");
}

#[test]
fn explicit_providers_do_not_spend_discovery_probes() -> Result<()> {
    let req = request(
        (0..17)
            .map(|i| {
                let name = format!("demo{i}");
                (name.clone(), json!({"package":name}))
            })
            .collect(),
    );
    let pins = complete(
        arm(),
        &req,
        |name| Ok(vec![record(name, "a", &[])]),
        |_| Ok(()),
        |pin| Ok(modules([pin.filename.strip_suffix("-1-a.conda").unwrap()])),
    )?;
    assert_eq!(pins.len(), 17);
    Ok(())
}

#[test]
fn module_discovery_stops_at_the_archive_budget() {
    let request = request((0..17).map(|i| (format!("demo{i}"), json!("*"))).collect());
    let error = complete(
        arm(),
        &request,
        |name| Ok(vec![record(name, "a", &[])]),
        |_| panic!("published a partial result"),
        |_| Ok(modules([])),
    )
    .err()
    .unwrap();
    assert!(error.to_string().contains("16 archives"), "{error:#}");
}

#[test]
fn transitive_requirements_can_add_packages_with_explicit_providers() -> Result<()> {
    for provider in [json!({"package":"openssl"}), json!("*")] {
        let req = request(json!({"app":{"package":"app"},"openssl":provider}));
        let pins = complete(
            arm(),
            &req,
            |name| {
                Ok(match name {
                    "app" | "openssl" | "extra" => vec![record(name, "a", &[])],
                    "zlib" => vec![record(name, "a", &["extra"])],
                    _ => vec![],
                })
            },
            |pins| {
                if !pins.iter().any(|p| p.filename == "openssl-1-a.conda") {
                    return Err(missing("openssl"));
                }
                if !pins.iter().any(|p| p.filename == "zlib-1-a.conda") {
                    return Err(missing("zlib"));
                }
                Ok(())
            },
            |p| Ok(modules([p.filename.split('-').next().unwrap()])),
        )?;
        assert!(pins.iter().any(|p| p.filename == "extra-1-a.conda"));
    }
    Ok(())
}

#[test]
fn swapped_explicit_providers_fail_even_if_the_environment_has_both_modules() {
    let request = request(json!({"foo":{"package":"bar"},"bar":{"package":"foo"}}));
    let result = complete(
        arm(),
        &request,
        |name| Ok(vec![record(name, "a", &[])]),
        |_| Ok(()),
        |p| Ok(modules([p.filename.split('-').next().unwrap()])),
    );
    assert!(
        result
            .err()
            .unwrap()
            .to_string()
            .contains("foo-1-a.conda does not provide bar")
    );
}
