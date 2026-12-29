use super::*;
use crate::commands::native::Request;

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
        let selected = solve(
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
fn environment_only_module_does_not_add_a_provider() -> Result<()> {
    let requests = crate::commands::native::manifest::requests(&serde_json::json!({
        "targets": ["aarch64-unknown-linux-gnu"],
        "modules": {"foo": "*", "bar": []}
    }))?;
    let result = complete(
        arm(),
        &requests["aarch64-unknown-linux-gnu.2.17"],
        |name| {
            Ok(match name {
                "foo" | "bar" => vec![record(name, "a", &[])],
                _ => vec![],
            })
        },
        |pins| {
            if pins.len() == 1 {
                Err(missing("bar"))
            } else {
                Ok(())
            }
        },
        |pin| {
            Ok(BTreeSet::from([pin
                .filename
                .split('-')
                .next()
                .unwrap()
                .into()]))
        },
    );
    assert!(result.err().unwrap().to_string().contains("bar"));
    Ok(())
}

#[test]
fn module_only_requests_verify_providers_and_follow_missing_requirements() -> Result<()> {
    let request: Request = serde_json::from_value(serde_json::json!({
        "pkg-config": ["alsa >= 1", "libxml-2.0"]
    }))?;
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
            Ok(BTreeSet::from([match pin.filename.as_str() {
                "alsa-lib-1-a.conda" => "alsa".into(),
                "libxml2-devel-1-a.conda" => "libxml-2.0".into(),
                "zlib-1-a.conda" => "zlib".into(),
                _ => "unrelated".into(),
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
    let request = Request {
        packages: vec![],
        modules: vec!["foo".into()],
        ..Default::default()
    };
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
                    BTreeSet::from(["foo".into()])
                } else {
                    BTreeSet::new()
                })
            },
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains(expected), "{error:#}");
    }
}

#[test]
fn direct_providers_choose_compatible_builds_and_recheck_ownership() -> Result<()> {
    let resolve = |explicit: Option<&str>, old_has_module: bool| {
        let request = Request {
            packages: explicit.into_iter().map(String::from).collect(),
            modules: vec!["openssl".into(), "libpq".into()],
            discover: if explicit.is_some() {
                vec!["libpq".into()]
            } else {
                vec![]
            },
        };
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
                    "libpq-1-a.conda" => BTreeSet::from(["libpq".into()]),
                    "openssl-1-old.conda" if !old_has_module => BTreeSet::new(),
                    _ => BTreeSet::from(["openssl".into()]),
                })
            },
        )
    };
    for explicit in [None, Some("openssl")] {
        let pins = resolve(explicit, true)?;
        assert_eq!(
            pins.iter().map(|p| p.filename.as_str()).collect::<Vec<_>>(),
            ["libpq-1-a.conda", "openssl-1-old.conda"]
        );
    }
    assert!(resolve(Some("openssl 1 new"), true).is_err());
    let error = resolve(None, false)
        .err()
        .expect("accepted a different provider");
    assert!(
        error.to_string().contains("openssl-1-old.conda"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn inferred_dependency_cannot_replace_a_selected_runtime() {
    let request = Request {
        packages: vec![],
        modules: vec!["app".into()],
        ..Default::default()
    };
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
        |_| Ok(BTreeSet::from(["app".into(), "helper".into()])),
    )
    .err()
    .unwrap();
    assert!(error.to_string().contains("app → helper"), "{error:#}");
}

#[test]
fn module_discovery_stops_at_the_archive_budget() {
    let request = Request {
        packages: vec![],
        modules: (0..17).map(|i| format!("demo{i}")).collect(),
        ..Default::default()
    };
    let error = complete(
        arm(),
        &request,
        |name| Ok(vec![record(name, "a", &[])]),
        |_| panic!("published a partial result"),
        |_| Ok(BTreeSet::new()),
    )
    .err()
    .unwrap();
    assert!(error.to_string().contains("16 archives"), "{error:#}");
}

#[test]
fn completes_transitive_modules_only_from_exact_builds() -> Result<()> {
    let request = Request {
        packages: vec!["libfoo".into(), "bar".into()],
        modules: vec!["app".into()],
        ..Default::default()
    };
    let pins = complete(
        arm(),
        &request,
        |name| {
            Ok(match name {
                "libfoo" => vec![record(name, "a", &[])],
                "foo" => vec![
                    record(name, "b", &["libfoo 1 a", "bar"]),
                    record(name, "wrong", &["libfoo 1 other", "historical"]),
                    record(name, "loose", &["libfoo >=1"]),
                ],
                "bar" => vec![record(name, "c", &[])],
                "bar-devel" => vec![record(name, "d", &["bar ==1 c"])],
                "historical" => panic!("expanded an unselected companion build"),
                _ => vec![],
            })
        },
        |pins| {
            if !pins.iter().any(|p| p.filename == "foo-1-b.conda") {
                return Err(missing("foo2"));
            }
            if !pins.iter().any(|p| p.filename == "bar-devel-1-d.conda") {
                return Err(missing("bar-1.0"));
            }
            Ok(())
        },
        |pin| {
            Ok(BTreeSet::from([match pin.filename.as_str() {
                "foo-1-b.conda" => "foo2".into(),
                "bar-devel-1-d.conda" => "bar-1.0".into(),
                other => panic!("unexpected candidate {other}"),
            }]))
        },
    )?;
    assert_eq!(pins.len(), 4);
    assert!(pins.iter().any(|p| p.filename == "libfoo-1-a.conda"));
    Ok(())
}

#[test]
fn new_runtime_dependencies_require_explicit_opt_in() -> Result<()> {
    let mut request = Request {
        packages: vec!["libfoo".into()],
        modules: vec!["app".into()],
        ..Default::default()
    };
    let solve = |request: &Request| {
        complete(
            arm(),
            request,
            |name| {
                Ok(match name {
                    "libfoo" | "extra" => vec![record(name, "a", &[])],
                    "foo" => vec![record(name, "b", &["libfoo 1 a", "extra"])],
                    _ => vec![],
                })
            },
            |pins| {
                if pins.iter().any(|p| p.filename == "foo-1-b.conda") {
                    Ok(())
                } else {
                    Err(missing("foo2"))
                }
            },
            |_| Ok(BTreeSet::from(["foo2".into()])),
        )
    };
    let error = solve(&request)
        .err()
        .expect("automatic companion added a runtime");
    assert!(error.to_string().contains("explicitly"), "{error:#}");
    request.packages.push("foo".into());
    assert!(
        solve(&request)?
            .iter()
            .any(|p| p.filename == "extra-1-a.conda")
    );
    Ok(())
}

#[test]
fn companion_cannot_downgrade_another_runtime() {
    let request = Request {
        packages: vec!["libfoo".into(), "other".into()],
        modules: vec!["app".into()],
        ..Default::default()
    };
    let result = complete(
        arm(),
        &request,
        |name| {
            Ok(match name {
                "libfoo" => vec![record(name, "a", &[])],
                "other" => {
                    let mut newer = record(name, "new", &[]);
                    newer.package_record.build_number = 1;
                    vec![record(name, "old", &[]), newer]
                }
                "foo" => vec![record(name, "b", &["libfoo 1 a", "other 1 old"])],
                _ => vec![],
            })
        },
        |pins| {
            if pins.iter().any(|p| p.filename == "foo-1-b.conda") {
                return Ok(());
            }
            assert!(pins.iter().any(|p| p.filename == "other-1-new.conda"));
            Err(missing("foo"))
        },
        |_| Ok(BTreeSet::from(["foo".into()])),
    );
    assert!(result.is_err());
}

#[test]
fn rejects_missing_ambiguous_and_excessive_candidates() {
    let request = Request {
        packages: vec!["libfoo".into()],
        modules: vec!["app".into()],
        ..Default::default()
    };
    for (count, expected) in [
        (0, "no exact companion for app → foo"),
        (2, "ambiguous providers"),
        (17, "16 archives"),
    ] {
        let result = complete(
            arm(),
            &request,
            |name| {
                Ok(match name {
                    "libfoo" => vec![record(name, "a", &[])],
                    "foo" => (0..count)
                        .map(|i| record(name, &format!("b{i}"), &["libfoo 1 a"]))
                        .collect(),
                    _ => vec![],
                })
            },
            |_| Err(missing("foo")),
            |_| Ok(BTreeSet::from(["foo".into()])),
        );
        let err = result.err().unwrap().to_string();
        assert!(err.contains(expected), "{err}");
    }
}
