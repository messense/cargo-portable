use std::path::PathBuf;

use super::*;
use crate::cargo_config;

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
    let target = Target::parse(host).unwrap();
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
    let cross = Target::parse("aarch64-unknown-linux-gnu").unwrap();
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
    let config = CargoConfig::load(
        "build",
        &[
            "--config".into(),
            r#"target.aarch64_be-unknown-linux-gnu.rustflags=["--sysroot=/std","-Copt-level=1"]"#
                .into(),
        ],
    )
    .unwrap();
    let target = Target::parse("aarch64_be-unknown-linux-gnu").unwrap();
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
    linker_in_rustflags(&tc, &[target], &config, "build", &[], &mut env).unwrap();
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

#[test]
fn multi_target_source_preserves_build_rustdocflags() {
    if cargo_config::global_flags("RUSTDOCFLAGS").is_some()
        || cargo_config::global_flags("RUSTFLAGS").is_some()
        || std::env::var_os("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTDOCFLAGS").is_some()
    {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
        .map(|triple| Target::parse(triple).unwrap());
    let config = CargoConfig::load(
        "doc",
        &[
            "--config".into(),
            r#"build.rustdocflags="--cfg marker""#.into(),
        ],
    )
    .unwrap();
    let prefix = target_prefix(&targets[0].triple);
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
fn multi_target_source_replaces_setup_flags() {
    if cargo_config::global_flags("RUSTFLAGS").is_some()
        || std::env::var_os("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS").is_some()
        || std::env::var_os("CARGO_BUILD_RUSTFLAGS").is_some()
    {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
        .map(|triple| Target::parse(triple).unwrap());
    let prefix = target_prefix(&targets[0].triple);
    let key = format!("{prefix}_RUSTFLAGS");
    let mut env = vec![
        (key.clone(), "--sysroot=/source".into()),
        (format!("{prefix}_LINKER"), "/wrap/cc".into()),
    ];
    linker_in_rustflags(
        &tc,
        &targets,
        &CargoConfig::default(),
        "build",
        &[],
        &mut env,
    )
    .unwrap();
    assert_eq!(env, [(key, "-Clinker=/wrap/cc --sysroot=/source".into())]);
}

#[test]
fn env_checks_all_targets_before_using_encoded_flags() {
    if cargo_config::global_flags("RUSTFLAGS").is_some() {
        return;
    }
    let tc = Toolchain::detect_read_only().unwrap();
    let targets = ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"]
        .map(|triple| Target::parse(triple).unwrap());
    let config = CargoConfig::load(
        "build",
        &[
            "--config".into(),
            r#"target.aarch64-unknown-linux-gnu.rustflags="--cfg first""#.into(),
            "--config".into(),
            r#"target.x86_64-unknown-linux-gnu.rustflags="--cfg other""#.into(),
        ],
    )
    .unwrap();
    let prefix = target_prefix(&targets[0].triple);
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
