use super::*;
use crate::cli::audit::parse_audit;
use crate::cli::cargo::parse_cargo;
use crate::cli::{BuildOptions, CargoArgs, cargo_flag_value};
use crate::commands::cargo::external_words;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn parse_cli(args: Vec<OsString>) -> Result<CliAction> {
    super::parse_cli(args).map(|(action, _)| action)
}

#[cfg(feature = "self-update")]
#[test]
fn self_update_attestation_is_opt_out() {
    for (args, expected) in [
        (vec!["self", "update"], false),
        (
            vec!["self", "update", "--skip-attestation", "--version=1.2.3"],
            true,
        ),
    ] {
        let CliAction::SelfUpdate {
            skip_attestation, ..
        } = parse_cli(os(&args)).unwrap()
        else {
            panic!("{args:?}")
        };
        assert_eq!(skip_attestation, expected);
    }
}

#[test]
fn offline_synopses_match_command_help_and_reference() {
    let reference = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/reference/cli.md"
    ))
    .unwrap();
    for command in [
        "env",
        "sysroot",
        "prepare",
        "self update",
        "fetch-macos-sdk",
        "fetch-msvc-sdk",
    ] {
        let mut args: Vec<_> = command.split_whitespace().map(OsString::from).collect();
        args.push("--help".into());
        let CliAction::Help(help) = parse_cli(args).unwrap() else {
            panic!("{command}")
        };
        let prefix = format!("cargo portable {command} ");
        let usage = help
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with(&prefix))
            .unwrap();
        assert!(usage.contains("[--offline]"), "{command}");
        assert!(USAGE.lines().any(|line| line.trim() == usage), "{usage}");
        assert!(reference.lines().any(|line| line == usage), "{usage}");
    }
}

#[test]
fn offline_flags_respect_operands_and_command_boundaries() {
    let target = "--target=x86_64-unknown-linux-gnu";
    for (command, flag) in [
        ("fetch-macos-sdk", "--version"),
        ("fetch-macos-sdk", "--catalog-url"),
        ("fetch-msvc-sdk", "--crt-version"),
        ("fetch-msvc-sdk", "--sdk-version"),
    ] {
        let err = parse_cli(os(&[command, flag, "--offline"])).unwrap_err();
        assert_eq!(err.to_string(), format!("{flag} needs a value"));
    }
    let (action, offline) =
        super::parse_cli(os(&["env", target, "--manifest-path", "--offline"])).unwrap();
    assert!(!offline);
    assert!(
        matches!(action, CliAction::Env { manifest_path: Some(p), .. } if p.as_os_str() == "--offline")
    );
    for command in ["env", "sysroot", "prepare"] {
        assert!(
            super::parse_cli(os(&[command, "--offline", target]))
                .unwrap()
                .1
        );
    }
    assert!(
        !super::parse_cli(os(&["run", target, "--", "--offline"]))
            .unwrap()
            .1
    );
    let (action, offline) = super::parse_cli(os(&["build", target, "--frozen"])).unwrap();
    assert!(offline && matches!(action, CliAction::Cargo(args) if args.rest == os(&["--frozen"])));
}

#[test]
fn audit_rejects_duplicate_and_empty_options() {
    for (option, value) in [
        ("--target", "aarch64-unknown-linux-gnu"),
        ("--sysroot", "dir"),
    ] {
        for (args, reason) in [
            (
                os(&["audit", option, value, &format!("{option}=other"), "app"]),
                "only once",
            ),
            (
                os(&["audit", &format!("{option}="), "app"]),
                "needs a value",
            ),
            (os(&["audit", option, "--", "app"]), "needs a value"),
        ] {
            let err = parse_cli(args).unwrap_err().to_string();
            assert!(err.contains(option) && err.contains(reason), "{err}");
        }
    }
}

#[test]
fn audit_separator_makes_all_remaining_arguments_paths() {
    assert!(
        matches!(parse_audit(os(&["--", "-app", "--json"])).unwrap(),
        CliAction::Audit { files, json: false, .. } if files == [PathBuf::from("-app"), PathBuf::from("--json")])
    );
    assert_eq!(
        parse_audit(os(&["--diff", "--", "-old", "--help"])).unwrap(),
        CliAction::AuditDiff {
            previous: "-old".into(),
            current: "--help".into(),
            json: false
        }
    );
}

#[test]
fn target_support_depends_on_the_command() {
    for (spec, commands) in [
        (
            "x86_64-unknown-linux-gnu",
            "build check cc c++ env sysroot prepare audit",
        ),
        (
            "universal2-apple-darwin.12.0",
            "build check env sysroot prepare audit",
        ),
        ("aarch64-apple-ios.15.0", "build cc c++ prepare audit"),
        ("aarch64-apple-tvos.15.0", "build prepare audit"),
        ("wasm32-unknown-unknown", "build check cc c++ prepare"),
        ("wasm32v1-none", "build check prepare"),
        ("x86_64-fortanix-unknown-sgx", "build prepare"),
    ] {
        for cmd in [
            "build", "check", "cc", "c++", "env", "sysroot", "prepare", "audit",
        ] {
            let mut args = os(&[cmd, "--target", spec]);
            if cmd == "audit" {
                args.push("app".into());
            }
            let result = parse_cli(args);
            assert_eq!(
                result.is_ok(),
                commands.split_whitespace().any(|c| c == cmd),
                "{cmd} {spec}: {result:?}"
            );
        }
    }
}

#[test]
fn prepare_rust_only_targets_use_the_underlying_triple() {
    let wasm = "--target=wasm32-unknown-unknown";
    assert!(
        matches!(parse_cli(os(&["prepare", wasm, wasm, "--target=aarch64-apple-ios.15.0", "--target=x86_64-unknown-linux-gnu"])).unwrap(),
        CliAction::Prepare { rust_only, targets, .. } if rust_only == ["wasm32-unknown-unknown", "aarch64-apple-ios"] && targets.len() == 1)
    );
    for option in ["--cxx", "--compiler-rt"] {
        assert!(parse_cli(os(&["prepare", wasm, option])).is_err());
    }
}

#[test]
fn recursive_audit_requires_an_explicit_target_and_root() {
    let target = "--target=aarch64-unknown-linux-gnu.2.17";
    assert!(parse_audit(os(&["--recursive", target, "app"])).is_err());
    assert!(parse_audit(os(&["--recursive", "--sysroot=root", "app"])).is_err());
    assert!(parse_audit(os(&[target, "--sysroot=root", "app"])).is_err());
    assert!(parse_audit(os(&["--recursive", target, "--sysroot=root", "app"])).is_ok());
    assert!(
        parse_audit(os(&[
            "--recursive",
            "--target=x86_64-pc-windows-msvc",
            "--sysroot=root",
            "app.exe"
        ]))
        .is_err()
    );
}

#[test]
fn sgx_audit_distinguishes_inspection_from_target_validation() {
    let err = parse_audit(os(&["--target", crate::cli::FORTANIX_SGX, "app"])).unwrap_err();
    assert!(err.to_string().contains("omit --target"));
}

#[test]
fn audit_targets_include_musl_and_bsd() {
    for (target, ok) in [
        ("x86_64-unknown-linux-gnu.2.17", true),
        ("x86_64-unknown-linux-musl", true),
        ("i686-unknown-freebsd.14", true),
        ("x86_64-unknown-netbsd", true),
        ("aarch64-apple-darwin", true),
        ("x86_64-pc-windows-msvc", true),
        ("aarch64-linux-android.24", true),
        ("wasm32-wasip1", false),
    ] {
        let target = format!("--target={target}");
        assert_eq!(parse_audit(os(&[&target, "app"])).is_ok(), ok, "{target}");
        assert_eq!(
            parse_cargo("build", os(&["--audit", &target]), &mut false).is_ok(),
            ok,
            "{target}"
        );
    }
}

#[test]
fn finds_cargo_flag_values_before_double_dash() {
    let args = os(&["--locked", "--target-dir", "/t", "--", "--target-dir=x"]);
    assert_eq!(
        cargo_flag_value(&args, "--target-dir"),
        Some(OsStr::new("/t"))
    );
    let args = os(&["--target-dir=/t", "--root", "r"]);
    assert_eq!(
        cargo_flag_value(&args, "--target-dir"),
        Some(OsStr::new("/t"))
    );
    let args = os(&["--", "--target-dir", "/t"]);
    assert_eq!(cargo_flag_value(&args, "--target-dir"), None);
    assert_eq!(
        cargo_flag_value(&os(&["--target-dir"]), "--target-dir"),
        None
    );
}

#[test]
fn parse_cli_handles_prefix_and_missing_subcommand() {
    assert_eq!(parse_cli(os(&[])).unwrap(), CliAction::UsageError);
    assert_eq!(parse_cli(os(&["portable"])).unwrap(), CliAction::UsageError);
    assert_eq!(
        parse_cli(os(&["portable", "--version"])).unwrap(),
        CliAction::Version
    );
    assert!(parse_cli(os(&["portable", "--unknown"])).is_err());
    let err = parse_cli(os(&["portable", "+nightly", "build"])).unwrap_err();
    assert!(
        err.to_string().contains("`cargo +nightly portable build`"),
        "{err}"
    );
}

#[test]
fn build_sbom_requires_a_target_before_double_dash() {
    for cmd in ["build", "b"] {
        let err = parse_cli(os(&[
            cmd,
            "--sbom",
            "--",
            "--target=x86_64-unknown-linux-gnu",
        ]))
        .unwrap_err();
        assert!(err.to_string().contains("--target"));
        assert!(matches!(
            parse_cli(os(&[cmd, "--", "--sbom"])).unwrap(),
            CliAction::CargoPassthrough { .. }
        ));
    }
}

#[test]
fn runtime_sbom_requires_one_explicit_target() {
    let target = "--target=x86_64-unknown-linux-gnu";
    for args in [
        &["sbom", "--runtime"][..],
        &["sbom", "--runtime", target, target],
        &["sbom", "--runtime", target, "--rust-std-provenance=a"],
        &["sbom", "--runtime", target, "--rust-src-provenance=b"],
        &["sbom", "--runtime", target, "--unknown"],
        &["sbom", "--runtime=true", target],
        &["sbom", "--target", "--runtime"],
    ] {
        assert!(parse_cli(os(args)).is_err(), "{args:?}");
    }
    assert!(matches!(
        parse_cli(os(&["sbom", target])).unwrap(),
        CliAction::Cargo(_)
    ));
    assert!(matches!(
        parse_cli(os(&["sbom", "--", "--runtime"])).unwrap(),
        CliAction::CargoPassthrough { .. }
    ));
    assert_eq!(
        parse_cli(os(&["sbom", "--help"])).unwrap(),
        parse_cli(os(&["help", "sbom"])).unwrap()
    );
}

#[test]
fn parse_cli_passes_installed_subcommands_to_cargo() {
    assert_eq!(
        parse_cli(os(&["portable", "update", "-p", "serde"])).unwrap(),
        CliAction::CargoPassthrough {
            help: false,
            subcommand: "update".into(),
            args: os(&["-p", "serde"]),
        }
    );
    let action = parse_cli(os(&[
        "portable",
        "nextest",
        "run",
        "--target",
        "x86_64-unknown-linux-gnu.2.17",
        "--release",
    ]))
    .unwrap();
    assert_eq!(
        action,
        CliAction::Cargo(CargoArgs {
            build: BuildOptions::default(),
            subcommand: "nextest".into(),
            targets: vec![Target::parse("x86_64-unknown-linux-gnu.2.17").unwrap()],
            rest: os(&["run", "--release"]),
            universal: false,
            native_prefix: None,
            manifest_path: None,
            user_message_format: None,
            runner: None,
        })
    );
    assert_eq!(
        parse_cli(os(&["portable", "nextest", "run"])).unwrap(),
        CliAction::CargoPassthrough {
            help: false,
            subcommand: "nextest".into(),
            args: os(&["run"])
        }
    );
    assert_eq!(
        parse_cli(os(&["portable", "help", "nextest"])).unwrap(),
        CliAction::CargoPassthrough {
            help: true,
            subcommand: "nextest".into(),
            args: os(&["--help"]),
        }
    );
    assert_eq!(external_words(&os(&["run", "--release", "x"])), 1);
    assert_eq!(external_words(&os(&["llvm-cov", "nextest"])), 2);
    assert_eq!(external_words(&os(&["--open"])), 0);
}

#[test]
fn parse_cli_limits_runners_to_run_and_test() {
    for cmd in ["run", "r", "test", "t"] {
        let CliAction::Cargo(CargoArgs {
            runner,
            rest,
            native_prefix,
            ..
        }) = parse_cli(os(&[
            cmd,
            "--target=aarch64-unknown-linux-gnu",
            "--runtime=real root",
            "--runner=qemu",
            "--pixi=arm64",
            "--",
            "--runtime",
            "--runner=wine",
            "--pixi",
        ]))
        .unwrap()
        else {
            panic!()
        };
        assert!(runner.is_some());
        assert_eq!(
            native_prefix,
            Some(crate::cli::NativePrefix::Pixi {
                subdir: "linux-aarch64",
                name: Some("arm64".into())
            })
        );
        assert_eq!(rest, os(&["--", "--runtime", "--runner=wine", "--pixi"]));
    }
    for target in [
        "aarch64-unknown-linux-musl",
        "x86_64-apple-darwin",
        "x86_64-unknown-hurd-gnu",
        "universal2-apple-darwin",
        "sparc64-unknown-linux-gnu",
        "wasm32-unknown-unknown",
    ] {
        let err = parse_cli(os(&["test", "--target", target, "--pixi"])).unwrap_err();
        assert!(
            err.to_string()
                .contains("--pixi requires one supported Linux glibc target"),
            "{target}: {err}"
        );
    }
    for extra in [
        "--pixi",
        "--pixi=",
        "--native-prefix=deps",
        "--target=i686-unknown-linux-gnu",
    ] {
        assert!(
            parse_cli(os(&[
                "test",
                "--target=aarch64-unknown-linux-gnu",
                "--pixi",
                extra
            ]))
            .is_err()
        );
    }
    let CliAction::Cargo(CargoArgs { runner, rest, .. }) = parse_cli(os(&[
        "nextest",
        "run",
        "--target=wasm32-wasip1",
        "--runner",
        "custom",
    ]))
    .unwrap() else {
        panic!()
    };
    assert!(runner.is_none());
    assert_eq!(rest, os(&["run", "--runner", "custom"]));

    for extra in [
        &["--runner"][..],
        &["--runner=wine"],
        &["--runner=unknown"],
        &["--runtime=root"],
        &["--runner=wasmtime", "--runtime=root"],
        &["--runner=wasmtime", "--target=wasm32-wasip2"],
        &["--runner=wasmtime", "--runner=wasmtime"],
    ] {
        let mut args = os(&["run", "--target=wasm32-wasip1"]);
        args.extend(os(extra));
        assert!(parse_cli(args).is_err(), "{extra:?}");
    }
}

#[test]
fn parse_cli_preserves_double_dash_and_trailing_args() {
    let action = parse_cli(os(&[
        "portable",
        "test",
        "--release",
        "--target",
        "aarch64-unknown-linux-gnu.2.28",
        "--native-prefix=deps",
        "--",
        "--target",
        "x",
        "--native-prefix",
        "--help",
    ]))
    .unwrap();
    assert_eq!(
        action,
        CliAction::Cargo(CargoArgs {
            build: BuildOptions::default(),
            subcommand: "test".into(),
            targets: vec![Target::parse("aarch64-unknown-linux-gnu.2.28").unwrap()],
            rest: os(&[
                "--release",
                "--",
                "--target",
                "x",
                "--native-prefix",
                "--help"
            ]),
            universal: false,
            native_prefix: Some(crate::cli::NativePrefix::Directory("deps".into())),
            manifest_path: None,
            user_message_format: None,
            runner: None,
        })
    );
}

#[test]
fn parse_cli_extracts_message_format_both_forms() {
    let spaced = parse_cli(os(&[
        "build",
        "--target=universal2-apple-darwin",
        "--message-format",
        "json",
    ]))
    .unwrap();
    assert_eq!(
        spaced,
        CliAction::Cargo(CargoArgs {
            build: BuildOptions::default(),
            subcommand: "build".into(),
            targets: vec![
                Target::parse("aarch64-apple-darwin").unwrap(),
                Target::parse("x86_64-apple-darwin").unwrap(),
            ],
            rest: os(&["--message-format", "json"]),
            universal: true,
            native_prefix: None,
            manifest_path: None,
            user_message_format: Some("json".into()),
            runner: None,
        })
    );

    let eq_short = parse_cli(os(&[
        "build",
        "--target=universal2-apple-darwin",
        "--message-format=short",
    ]))
    .unwrap();
    match eq_short {
        CliAction::Cargo(CargoArgs {
            rest,
            user_message_format,
            ..
        }) => {
            assert_eq!(rest, os(&["--message-format=short"]));
            assert_eq!(user_message_format.as_deref(), Some("short"));
        }
        other => panic!("expected Cargo, got {other:?}"),
    }

    let eq_json = parse_cli(os(&[
        "build",
        "--target=universal2-apple-darwin",
        "--message-format=json-diagnostic-rendered-ansi",
    ]))
    .unwrap();
    match eq_json {
        CliAction::Cargo(CargoArgs {
            rest,
            user_message_format,
            ..
        }) => {
            assert_eq!(
                rest,
                os(&["--message-format=json-diagnostic-rendered-ansi"])
            );
            assert_eq!(
                user_message_format.as_deref(),
                Some("json-diagnostic-rendered-ansi")
            );
        }
        other => panic!("expected Cargo, got {other:?}"),
    }
}

#[test]
fn only_prepare_can_use_two_pins_for_one_triple() {
    for (old, new) in [
        (
            "--target=aarch64-unknown-linux-gnu.2.17",
            "--target=aarch64-unknown-linux-gnu.2.28",
        ),
        (
            "--target=x86_64-unknown-freebsd.14",
            "--target=x86_64-unknown-freebsd.15",
        ),
    ] {
        for cmd in ["build", "check", "test", "cc", "c++", "env"] {
            let err = parse_cli(os(&[cmd, new, old])).unwrap_err();
            assert!(err.to_string().contains("conflicting deployment targets"));
            assert!(parse_cli(os(&[cmd, old, old])).is_ok());
        }
        assert!(matches!(parse_cli(os(&["prepare", old, new])).unwrap(),
            CliAction::Prepare { targets, .. } if targets.len() == 2));
    }
}

#[test]
fn prepare_expands_universal_and_cache_rejects_extra_args() {
    let args = os(&[
        "portable",
        "prepare",
        "--cxx",
        "--compiler-rt",
        "--target",
        UNIVERSAL2,
        "--target=x86_64-apple-darwin",
    ]);
    assert_eq!(
        parse_cli(args).unwrap(),
        CliAction::Prepare {
            rust_only: vec![],
            targets: vec![
                Target::parse("aarch64-apple-darwin").unwrap(),
                Target::parse("x86_64-apple-darwin").unwrap()
            ],
            compiler_rt: true,
            cxx: true
        }
    );
    assert!(parse_cli(os(&["prepare", "--cxx"])).is_err());
    assert!(parse_cli(os(&["prepare", "--accept-license"])).is_err());
    assert!(parse_cli(os(&["cache", "clean", "/"])).is_err());
    assert!(parse_cli(os(&["cache", "prune", "/"])).is_err());
    assert!(parse_cli(os(&["cache", "unknown"])).is_err());
}

#[test]
fn parse_cli_sysroot_rejects_unknown_args() {
    assert!(
        parse_cli(os(&[
            "sysroot",
            "--target",
            "x86_64-unknown-linux-musl",
            "--release",
        ]))
        .is_err()
    );
    assert!(parse_cli(os(&["sysroot", "extra"])).is_err());
    let ok = parse_cli(os(&["sysroot", "--target=x86_64-unknown-linux-musl"])).unwrap();
    assert_eq!(
        ok,
        CliAction::Sysroot {
            targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
        }
    );
}

#[test]
fn env_and_doctor_require_one_nonempty_manifest_when_given() {
    for command in [&["env"][..], &["doctor", "--project"]] {
        let parse = |flags: &[&str]| {
            let mut args = os(command);
            args.push("--target=wasm32-wasip1".into());
            args.extend(os(flags));
            parse_cli(args).unwrap_err().to_string()
        };
        assert_eq!(
            parse(&["--manifest-path=A", "--manifest-path", "B"]),
            "pass --manifest-path only once"
        );
        for flags in [
            &["--manifest-path="][..],
            &["--manifest-path", ""],
            &["--manifest-path", "--"],
        ] {
            assert_eq!(parse(flags), "--manifest-path needs a value");
        }
    }
}

#[test]
fn parse_cli_env_validates_shell_and_unknown_args() {
    for flags in [["--json", "--shell=sh"], ["--shell=fish", "--json"]] {
        let err =
            parse_cli(os(&["env", "--target=wasm32-wasip1", flags[0], flags[1]])).unwrap_err();
        assert!(
            err.to_string()
                .contains("--json cannot be used with --shell")
        );
    }
    for (name, expected) in [
        ("sh", Shell::Sh),
        ("fish", Shell::Fish),
        ("powershell", Shell::Powershell),
        ("pwsh", Shell::Powershell),
    ] {
        let action = parse_cli(os(&[
            "env",
            "--target",
            "x86_64-unknown-linux-musl",
            "--shell",
            name,
            "--cmake",
            "--manifest-path=/tmp/Cargo.toml",
        ]))
        .unwrap();
        assert_eq!(
            action,
            CliAction::Env {
                targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
                format: EnvFormat::Shell(expected),
                extras: EnvExtras {
                    cmake: true,
                    ..Default::default()
                },
                native_prefix: None,
                manifest_path: Some(PathBuf::from("/tmp/Cargo.toml")),
            }
        );
    }

    let bindgen_only = parse_cli(os(&[
        "env",
        "--target",
        "aarch64-unknown-linux-gnu.2.17",
        "--bindgen",
    ]))
    .unwrap();
    assert_eq!(
        bindgen_only,
        CliAction::Env {
            targets: vec![Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap()],
            format: EnvFormat::Shell(Shell::Sh),
            extras: EnvExtras {
                bindgen: true,
                ..Default::default()
            },
            native_prefix: None,
            manifest_path: None,
        }
    );

    let both = parse_cli(os(&[
        "env",
        "--target=aarch64-apple-darwin",
        "--cmake",
        "--meson",
        "--bindgen",
    ]))
    .unwrap();
    assert_eq!(
        both,
        CliAction::Env {
            targets: vec![Target::parse("aarch64-apple-darwin").unwrap()],
            format: EnvFormat::Shell(Shell::Sh),
            extras: EnvExtras {
                cmake: true,
                meson: true,
                bindgen: true
            },
            native_prefix: None,
            manifest_path: None,
        }
    );

    assert!(
        parse_cli(os(&[
            "env",
            "--target",
            "x86_64-unknown-linux-musl",
            "--shell",
            "zsh",
        ]))
        .is_err()
    );
    assert!(
        parse_cli(os(&[
            "env",
            "--target",
            "x86_64-unknown-linux-musl",
            "--unknown",
        ]))
        .is_err()
    );
}

#[test]
fn parse_cli_help_forms_and_cargo_passthrough() {
    assert_eq!(parse_cli(os(&["-h"])).unwrap(), CliAction::Help(USAGE));
    assert_eq!(parse_cli(os(&["--help"])).unwrap(), CliAction::Help(USAGE));
    assert_eq!(parse_cli(os(&["help"])).unwrap(), CliAction::Help(USAGE));
    assert_eq!(
        parse_cli(os(&["env", "--help"])).unwrap(),
        CliAction::Help(ENV_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["env", "-h"])).unwrap(),
        CliAction::Help(ENV_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["sysroot", "--help"])).unwrap(),
        CliAction::Help(SYSROOT_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["help", "env"])).unwrap(),
        CliAction::Help(ENV_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["help", "sysroot"])).unwrap(),
        CliAction::Help(SYSROOT_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["build", "--help"])).unwrap(),
        CliAction::CargoPassthrough {
            help: true,
            subcommand: "build".into(),
            args: os(&["--help"]),
        }
    );
    assert_eq!(
        parse_cli(os(&["build", "--release", "-h"])).unwrap(),
        CliAction::CargoPassthrough {
            help: true,
            subcommand: "build".into(),
            args: os(&["--release", "-h"]),
        }
    );
}

#[test]
fn targetless_cargo_preserves_arguments_except_metadata_versions() {
    for (cmd, args, expected) in [
        (
            "build",
            vec!["--message-format=json"],
            vec!["--message-format=json"],
        ),
        ("b", vec!["--", "--help"], vec!["--", "--help"]),
        (
            "run",
            vec!["--", "--target=custom"],
            vec!["--", "--target=custom"],
        ),
        (
            "metadata",
            vec![
                "--filter-platform",
                "aarch64-unknown-linux-gnu.2.28",
                "--filter-platform=x86_64-unknown-freebsd.14",
                "--filter-platform=thumbv8m.main-none-eabi",
                "--filter-platform=custom.json",
                "--",
                "--filter-platform=x86_64-unknown-linux-gnu.2.17",
            ],
            vec![
                "--filter-platform",
                "aarch64-unknown-linux-gnu",
                "--filter-platform=x86_64-unknown-freebsd",
                "--filter-platform=thumbv8m.main-none-eabi",
                "--filter-platform=custom.json",
                "--",
                "--filter-platform=x86_64-unknown-linux-gnu.2.17",
            ],
        ),
    ] {
        assert_eq!(
            parse_cargo(cmd, os(&args), &mut false).unwrap(),
            CliAction::CargoPassthrough {
                help: false,
                subcommand: cmd.into(),
                args: os(&expected)
            }
        );
    }
    assert!(parse_cargo("build", os(&["--target"]), &mut false).is_err());
}

#[cfg(unix)]
#[test]
fn parse_cli_preserves_non_utf8_manifest_path_and_cargo_args() {
    use std::os::unix::ffi::OsStringExt;

    let raw_path = OsString::from_vec(b"/tmp/bad\xff/Cargo.toml".to_vec());
    let raw_eq = OsString::from_vec(b"--manifest-path=/tmp/bad\xff/Cargo.toml".to_vec());
    let raw_extra = OsString::from_vec(b"arg\xff".to_vec());

    let env_action = parse_cli(vec![
        OsString::from("env"),
        OsString::from("--target=x86_64-unknown-linux-musl"),
        raw_eq.clone(),
    ])
    .unwrap();
    assert_eq!(
        env_action,
        CliAction::Env {
            targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
            format: EnvFormat::Shell(Shell::Sh),
            extras: EnvExtras::default(),
            native_prefix: None,
            manifest_path: Some(PathBuf::from(&raw_path)),
        }
    );

    let cargo_action = parse_cli(vec![
        OsString::from("build"),
        OsString::from("--target"),
        OsString::from("x86_64-unknown-linux-musl"),
        OsString::from("--manifest-path"),
        raw_path.clone(),
        raw_extra.clone(),
    ])
    .unwrap();
    assert_eq!(
        cargo_action,
        CliAction::Cargo(CargoArgs {
            build: BuildOptions::default(),
            subcommand: "build".into(),
            targets: vec![Target::parse("x86_64-unknown-linux-musl").unwrap()],
            rest: vec![
                OsString::from("--manifest-path"),
                raw_path.clone(),
                raw_extra
            ],
            universal: false,
            native_prefix: None,
            manifest_path: Some(PathBuf::from(raw_path)),
            user_message_format: None,
            runner: None,
        })
    );
}

#[test]
fn parse_cli_cc_takes_target_anywhere_and_keeps_driver_args() {
    assert_eq!(
        parse_cli(os(&[
            "portable",
            "c++",
            "hello.cpp",
            "-o",
            "hello.exe",
            "--target=x86_64-pc-windows-gnullvm",
            "-O2",
        ]))
        .unwrap(),
        CliAction::Cc {
            target: CcTarget::Native(Target::parse("x86_64-pc-windows-gnullvm").unwrap()),
            driver: cargo_portable::DriverArgs {
                args: ["hello.cpp", "-o", "hello.exe", "-O2"]
                    .map(String::from)
                    .into(),
                ..Default::default()
            },
            cxx: true,
        }
    );
    assert_eq!(
        parse_cli(os(&[
            "cc",
            "--target",
            "aarch64-unknown-linux-gnu.2.17",
            "-c",
            "x.c"
        ]))
        .unwrap(),
        CliAction::Cc {
            target: CcTarget::Native(Target::parse("aarch64-unknown-linux-gnu.2.17").unwrap()),
            driver: cargo_portable::DriverArgs {
                args: vec!["-c".into(), "x.c".into()],
                ..Default::default()
            },
            cxx: false,
        }
    );
    assert_eq!(
        parse_cli(os(&["cc", "--help"])).unwrap(),
        CliAction::Help(CC_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["help", "c++"])).unwrap(),
        CliAction::Help(CC_USAGE)
    );
    // With a target, --help goes to clang.
    assert!(matches!(
        parse_cli(os(&["cc", "--target=x86_64-unknown-linux-musl", "--help"])).unwrap(),
        CliAction::Cc { driver, .. } if driver.args == ["--help"]
    ));
    assert_eq!(
        parse_cli(os(&["cc", "x.c"])).unwrap(),
        parse_cli(os(&["cc", "-target", "native", "x.c"])).unwrap()
    );
    assert!(parse_cli(os(&["cc", "--target"])).is_err());
    assert!(parse_cli(os(&["cc", "--target=universal2-apple-darwin", "x.c"])).is_err());
    assert!(
        parse_cli(os(&[
            "cc",
            "--target=x86_64-unknown-linux-musl",
            "--target=aarch64-unknown-linux-musl",
            "x.c",
        ]))
        .is_err()
    );
}

#[test]
fn standalone_freestanding_wasm_drivers() {
    for command in ["cc", "c++"] {
        for target in ["wasm32-freestanding", "wasm32-unknown-unknown"] {
            assert!(matches!(
                parse_cli(os(&[command, "--target", target, "diff.cpp"])).unwrap(),
                CliAction::Cc { target: CcTarget::FreestandingWasm, cxx, .. }
                    if cxx == (command == "c++")
            ));
        }
    }
}

#[test]
fn standalone_targets_normalize_before_pin_selection() {
    for (alias, rust) in [
        ("aarch64-linux-gnu.2.17", "aarch64-unknown-linux-gnu.2.17"),
        ("x86_64-linux-musl", "x86_64-unknown-linux-musl"),
        ("aarch64-macos.13.0", "aarch64-apple-darwin.13.0"),
        ("arm64-apple-macos13.0", "aarch64-apple-darwin.13.0"),
        ("aarch64-macos-none", "aarch64-apple-darwin"),
        ("aarch64-ios", "aarch64-apple-ios"),
        ("arm64-apple-ios17.0", "aarch64-apple-ios.17.0"),
        (
            "arm64-apple-ios17.0-simulator",
            "aarch64-apple-ios-sim.17.0",
        ),
        ("x86_64-ios-simulator", "x86_64-apple-ios"),
        ("x86_64-w64-mingw32", "x86_64-pc-windows-gnu"),
        ("wasm32-wasi-musl", "wasm32-wasip1"),
        ("x86_64-freebsd.13", "x86_64-unknown-freebsd.13"),
        ("aarch64-linux-ohos", "aarch64-unknown-linux-ohos"),
        ("x86_64-windows-gnu", "x86_64-pc-windows-gnullvm"),
        ("x86-windows-gnu", "i686-pc-windows-gnullvm"),
        ("x86_64-w64-windows-gnu", "x86_64-pc-windows-gnu"),
        ("aarch64-windows-gnu", "aarch64-pc-windows-gnullvm"),
        ("aarch64-linux-android24", "aarch64-linux-android.24"),
        ("armv7a-linux-androideabi24", "armv7-linux-androideabi.24"),
        ("wasm32-wasi", "wasm32-wasip1"),
        ("wasm32-freestanding", "wasm32-unknown-unknown"),
    ] {
        let equivalent = parse_cli(os(&["cc", "--target", rust])).unwrap();
        assert_eq!(
            parse_cli(os(&["cc", "-target", alias])).unwrap(),
            equivalent
        );
        let base = rust.split('.').next().unwrap();
        for (first, second) in [(base, alias), (alias, base)] {
            assert_eq!(
                parse_cli(os(&["cc", "-target", first, "--target", second])).unwrap(),
                equivalent
            );
        }
    }
    for (pin, injected) in [
        (
            "armv7-linux-gnueabihf.2.28",
            "--target=arm-unknown-linux-gnueabihf",
        ),
        (
            "armv7-linux-musleabihf",
            "--target=arm-unknown-linux-musleabihf",
        ),
    ] {
        assert_eq!(
            parse_cli(os(&["cc", "-target", pin, injected])).unwrap(),
            parse_cli(os(&["cc", "-target", pin])).unwrap()
        );
    }
    for conflict in [
        "arm-linux-gnueabi",
        "arm-linux-gnueabihf.2.17",
        "arm-linux-musleabihf",
    ] {
        assert!(
            parse_cli(os(&[
                "cc",
                "-target",
                "armv7-linux-gnueabihf.2.28",
                "-target",
                conflict
            ]))
            .is_err()
        );
    }
    let base = "armv7a-linux-androideabi";
    let pinned = "armv7a-linux-androideabi24";
    assert!(parse_cli(os(&["cc", "-target", base])).is_err());
    for (a, b) in [(base, pinned), (pinned, base)] {
        assert_eq!(
            parse_cli(os(&["cc", "-target", a, "--target", b])).unwrap(),
            parse_cli(os(&["cc", "-target", pinned])).unwrap()
        );
    }
    assert!(
        parse_cli(os(&[
            "cc",
            "-target",
            "aarch64-macos.13.0",
            "--target=aarch64-apple-darwin.13.0.1"
        ]))
        .is_err()
    );
    assert!(
        parse_cli(os(&[
            "cc",
            "-target",
            "aarch64-linux-gnu.2.17",
            "--target=aarch64-unknown-linux-gnu.2.28"
        ]))
        .is_err()
    );
}

#[test]
fn driver_options_are_not_extracted_from_operands_or_literal_paths() {
    let args = [
        "-MT",
        "--target=wasm32-wasi",
        "-o",
        "--offline",
        "-sectcreate",
        "SEG",
        "SEC",
        "--native-prefix=dir",
        "--",
        "-target",
        "--offline",
    ];
    let mut line = os(&["cc", "-target", "x86_64-linux-musl"]);
    line.extend(os(&args));
    let CliAction::Cc {
        driver,
        target: CcTarget::Native(target),
        ..
    } = parse_cli(line).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(target.triple, "x86_64-unknown-linux-musl");
    assert_eq!(driver.args, args);
    assert!(!driver.offline);
    assert!(driver.native_prefix.is_none());
}

#[test]
fn parse_cli_fetch_macos_sdk_flags_and_help() {
    assert_eq!(
        parse_cli(os(&["fetch-macos-sdk"])).unwrap(),
        CliAction::FetchMacosSdk {
            version: None,
            catalog_url: None,
            list: false,
        }
    );
    assert_eq!(
        parse_cli(os(&[
            "portable",
            "fetch-macos-sdk",
            "--version",
            "15.4",
            "--catalog-url",
            "https://example.test/catalog.sucatalog",
            "--list",
        ]))
        .unwrap(),
        CliAction::FetchMacosSdk {
            version: Some("15.4".into()),
            catalog_url: Some("https://example.test/catalog.sucatalog".into()),
            list: true,
        }
    );
    assert_eq!(
        parse_cli(os(&[
            "fetch-macos-sdk",
            "--version=MacOSX15.4.sdk",
            "--catalog-url=https://example.test/c.sucatalog",
        ]))
        .unwrap(),
        CliAction::FetchMacosSdk {
            version: Some("MacOSX15.4.sdk".into()),
            catalog_url: Some("https://example.test/c.sucatalog".into()),
            list: false,
        }
    );
    assert_eq!(
        parse_cli(os(&["fetch-macos-sdk", "--help"])).unwrap(),
        CliAction::Help(FETCH_MACOS_SDK_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["fetch-macos-sdk", "-h"])).unwrap(),
        CliAction::Help(FETCH_MACOS_SDK_USAGE)
    );
    assert_eq!(
        parse_cli(os(&["help", "fetch-macos-sdk"])).unwrap(),
        CliAction::Help(FETCH_MACOS_SDK_USAGE)
    );
    assert!(parse_cli(os(&["fetch-macos-sdk", "--unknown"])).is_err());
    assert!(parse_cli(os(&["fetch-macos-sdk", "--version"])).is_err());
    assert!(parse_cli(os(&["fetch-macos-sdk", "--version="])).is_err());
    assert!(parse_cli(os(&["fetch-macos-sdk", "--catalog-url"])).is_err());
    assert!(parse_cli(os(&["fetch-macos-sdk", "--catalog-url="])).is_err());
}
