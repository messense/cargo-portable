use std::path::PathBuf;

use super::*;
use crate::cargo_config;

fn tools(triple: &str, linker: &str, root: Option<&str>) -> RustTarget {
    RustTarget {
        target: cargo_portable::Target::parse(triple).unwrap(),
        linker: linker.into(),
        sysroot: root.map(PathBuf::from),
    }
}

fn pair(root: &str) -> [RustTarget; 2] {
    [
        tools("aarch64-unknown-linux-gnu", "/wrap/cc", Some(root)),
        tools("x86_64-unknown-linux-gnu", "/other/cc", None),
    ]
}

#[test]
fn linker_in_rustflags_keys_host_and_cross_builds() {
    let host = "x86_64-unknown-linux-gnu";
    let tc = Toolchain {
        rustc: PathBuf::from("rustc"),
        sysroot: PathBuf::from("/rust"),
        target_root: None,
        host: host.into(),
        release: "1.100.0".into(),
        commit_date: None,
    };
    let target = tools(host, "/wrap/cc", None);
    let mut env = vec![(
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER".into(),
        "/wrap/cc".into(),
    )];
    linker_in_rustflags(
        &tc,
        &[target],
        &CargoConfig::default(),
        "build",
        &[],
        &mut env,
    )
    .unwrap();
    assert!(
        !env.iter()
            .any(|(k, _)| k == "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER")
    );
    let rf = env
        .iter()
        .find_map(|(k, v)| (k == "CARGO_ENCODED_RUSTFLAGS").then_some(v.as_str()))
        .unwrap();
    let parts: Vec<&str> = rf.split('\x1f').collect();
    assert_eq!(parts[0], "-Clinker=/wrap/cc");
    // Cross builds also need the wrapper path in the OUT_DIR fingerprint.
    let cross = tools("aarch64-unknown-linux-gnu", "/cross/cc", None);
    let mut env = vec![(
        "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER".into(),
        "/cross/cc".into(),
    )];
    linker_in_rustflags(
        &tc,
        &[cross],
        &CargoConfig::default(),
        "test",
        &[],
        &mut env,
    )
    .unwrap();
    assert!(
        env.iter()
            .any(|(k, v)| k == "CARGO_ENCODED_RUSTFLAGS" && v.starts_with("-Clinker=/cross/cc"))
    );
    assert!(
        env.iter()
            .any(|(k, v)| k == "CARGO_ENCODED_RUSTDOCFLAGS" && v.starts_with("-Clinker=/cross/cc"))
    );
}

#[test]
fn linker_in_rustflags_passes_source_std_sysroot_once() {
    if ["CARGO_ENCODED_RUSTFLAGS", "RUSTFLAGS"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
    {
        return;
    }
    let tc = Toolchain {
        rustc: PathBuf::from("rustc"),
        sysroot: PathBuf::from("/rust"),
        target_root: None,
        host: "x86_64-unknown-linux-gnu".into(),
        release: "1.100.0-nightly".into(),
        commit_date: None,
    };
    // What `eval "$(cargo portable env)"` leaves for the next build.
    let config = CargoConfig::for_test(
        r#"target.aarch64_be-unknown-linux-gnu.rustflags="--sysroot=/std -Copt-level=1""#,
    );
    let mut target = tools(
        "aarch64_be-unknown-linux-gnu",
        "/wrap/cc",
        Some("/source std"),
    );
    let mut env = vec![
        (
            "CARGO_TARGET_AARCH64_BE_UNKNOWN_LINUX_GNU_LINKER".into(),
            "/wrap/cc".into(),
        ),
        (
            "CARGO_TARGET_AARCH64_BE_UNKNOWN_LINUX_GNU_RUSTFLAGS".into(),
            "--sysroot=/std".into(),
        ),
    ];
    let mut spaced = env.clone();
    spaced[1].1 = "--sysroot=/source std".into();
    linker_in_rustflags(
        &tc,
        std::slice::from_ref(&target),
        &source_config(),
        "build",
        &[],
        &mut spaced,
    )
    .unwrap();
    assert_eq!(
        spaced,
        [(
            "CARGO_ENCODED_RUSTFLAGS".into(),
            "-Clinker=/wrap/cc\x1f--sysroot=/source std".into()
        )]
    );
    let fallback = env[1].clone();
    target.sysroot = Some("/std".into());
    linker_in_rustflags(&tc, &[target], &config, "build", &[], &mut env).unwrap();
    assert!(env.contains(&fallback));
    let rf = env
        .iter()
        .find_map(|(k, v)| (k == "CARGO_ENCODED_RUSTFLAGS").then_some(v.as_str()))
        .unwrap();
    let parts: Vec<&str> = rf.split('\x1f').collect();
    assert_eq!(
        parts,
        ["-Clinker=/wrap/cc", "--sysroot=/std", "-Copt-level=1"]
    );
}

// Don't let ambient coverage flags trigger profiler builds against fake roots.
fn source_config() -> CargoConfig {
    CargoConfig::for_test(
        r#"
        build.rustflags = ""
        build.rustdocflags = "--cfg marker"
        target.aarch64-unknown-linux-gnu.rustflags = ""
        target.aarch64-unknown-linux-gnu.rustdocflags = ""
        target.x86_64-unknown-linux-gnu.rustflags = ""
    "#,
    )
}

#[test]
fn multi_target_source_preserves_build_rustdocflags() {
    if cargo_config::global_flags("RUSTDOCFLAGS").is_some()
        || cargo_config::global_flags("RUSTFLAGS").is_some()
    {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = pair("/source std");
    let config = source_config();
    let prefix = cargo_target_prefix(&targets[0].target.triple);
    let mut env = vec![
        (
            format!("{prefix}_RUSTFLAGS"),
            "--sysroot=/source std".into(),
        ),
        (format!("{prefix}_LINKER"), "/wrap/cc".into()),
    ];
    let overrides = linker_in_rustflags(&tc, &targets, &config, "doc", &[], &mut env).unwrap();
    let expected = r#"target."aarch64-unknown-linux-gnu".rustdocflags=["--sysroot=/source std","--cfg","marker"]"#;
    assert!(
        overrides.contains(&OsString::from(expected)),
        "{overrides:?}"
    );
}

#[test]
fn custom_doc_linker_keeps_both_source_sysroots() {
    if cargo_config::global_flags("RUSTDOCFLAGS").is_some()
        || cargo_config::global_flags("RUSTFLAGS").is_some()
    {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let mut targets = pair("/source");
    targets[1].sysroot = Some("/other".into());
    let config = CargoConfig::for_test(
        r#"
        build.rustflags = ""
        target.aarch64-unknown-linux-gnu.rustflags = ""
        target.aarch64-unknown-linux-gnu.rustdocflags = ["-Clinker=custom"]
        target.x86_64-unknown-linux-gnu.rustflags = ["-Clinker=rust-linker"]
        target.x86_64-unknown-linux-gnu.rustdocflags = ["-Clinker=doc-linker"]
    "#,
    );
    let prefix = cargo_target_prefix(&targets[0].target.triple);
    let other = cargo_target_prefix(&targets[1].target.triple);
    for cmd in ["doc", "test"] {
        let mut env = vec![
            (format!("{prefix}_RUSTFLAGS"), "--sysroot=/source".into()),
            (format!("{prefix}_LINKER"), "/wrap/cc".into()),
            (format!("{other}_RUSTFLAGS"), "--sysroot=/other".into()),
            (format!("{other}_LINKER"), "/other/cc".into()),
        ];
        linker_in_rustflags(&tc, &targets, &config, cmd, &[], &mut env).unwrap();
        assert_eq!(
            env,
            [
                (format!("{other}_RUSTFLAGS"), "--sysroot=/other".into()),
                (format!("{other}_LINKER"), "/other/cc".into()),
                (
                    format!("{prefix}_RUSTFLAGS"),
                    "-Clinker=/wrap/cc --sysroot=/source".into()
                ),
                (format!("{prefix}_RUSTDOCFLAGS"), "--sysroot=/source".into()),
                (format!("{other}_RUSTDOCFLAGS"), "--sysroot=/other".into()),
            ]
        );
    }
}

#[test]
fn multi_target_source_replaces_setup_flags() {
    if cargo_config::global_flags("RUSTFLAGS").is_some() {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = pair("/source");
    let prefix = cargo_target_prefix(&targets[0].target.triple);
    let key = format!("{prefix}_RUSTFLAGS");
    let mut env = vec![
        (key.clone(), "--sysroot=/source".into()),
        (format!("{prefix}_LINKER"), "/wrap/cc".into()),
    ];
    linker_in_rustflags(&tc, &targets, &source_config(), "build", &[], &mut env).unwrap();
    assert_eq!(
        env,
        [
            (key, "-Clinker=/wrap/cc --sysroot=/source".into()),
            (
                "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS".into(),
                "-Clinker=/other/cc".into()
            )
        ]
    );
}

#[test]
fn env_checks_all_targets_before_using_encoded_flags() {
    if cargo_config::global_flags("RUSTFLAGS").is_some() {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = pair("/source std");
    let config = CargoConfig::for_test(
        r#"target.aarch64-unknown-linux-gnu.rustflags="--cfg first"
           target.x86_64-unknown-linux-gnu.rustflags="--cfg other""#,
    );
    let prefix = cargo_target_prefix(&targets[0].target.triple);
    let mut vars = vec![
        (format!("{prefix}_LINKER"), "/wrap dir/cc".into()),
        (
            format!("{prefix}_RUSTFLAGS"),
            "--sysroot=/source std".into(),
        ),
    ];
    let err = rustflags_env(&tc, &targets, &config, &mut vars).unwrap_err();
    assert!(err.to_string().contains("run env separately"));
    rustflags_env(&tc, &targets[..1], &config, &mut vars).unwrap();
    assert_eq!(
        vars,
        [
            (format!("{prefix}_LINKER"), "/wrap dir/cc".into()),
            (
                "CARGO_ENCODED_RUSTFLAGS".into(),
                "--cfg\x1ffirst\x1f--sysroot=/source std".into()
            ),
        ]
    );
}
