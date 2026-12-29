use super::*;
use crate::commands::native::Request;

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
fn completes_transitive_modules_only_from_exact_builds() -> Result<()> {
    let request = Request {
        packages: vec!["libfoo".into(), "bar".into()],
        modules: vec!["app".into()],
    };
    let pins = complete(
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
    };
    let solve = |request: &Request| {
        complete(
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
    };
    let result = complete(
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
    };
    for (count, expected) in [
        (0, "no exact companion for app → foo"),
        (2, "ambiguous providers"),
        (17, "16 archives"),
    ] {
        let result = complete(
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
