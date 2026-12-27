use super::*;

#[test]
fn standalone_cargo_config_is_lazy_but_required_before_downloads_and_links() {
    let Some(clang) = cross_sysroot::toolchain::which_versioned("clang") else {
        return;
    };
    let tmp = TempDir::new("driver-config");
    let dir = tmp.path();
    fs::create_dir(dir.join(".cargo")).unwrap();
    fs::create_dir(dir.join("parts")).unwrap();
    for name in ["linux", "libcxx", "libcxx18"] {
        fs::write(dir.join("parts").join(name), []).unwrap();
    }
    let config = dir.join(".cargo/config.toml");
    fs::write(&config, "[broken").unwrap();
    fs::write(dir.join("probe.c"), "int value;").unwrap();
    let target = "x86_64-unknown-linux-gnu";
    let command = |driver: &str, target: &str| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir)
            .env("CLANG", &clang)
            .env_remove("RUSTC")
            .env_remove("CARGO_BUILD_RUSTC")
            .env_remove("CARGO_NET_OFFLINE")
            .env_remove("CARGO_PORTABLE_DATA")
            .env_remove("CARGO_PORTABLE_ANDROID_SYSROOT")
            .env("CARGO_PORTABLE_ANDROID_BACKEND", "portable")
            .env("CARGO_PORTABLE_DATA_URL", "http://127.0.0.1:1")
            .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"))
            .args([driver, "--target", target]);
        cmd
    };
    let error = |cmd: &mut Command, expected: &str| {
        let out = cmd.output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains(expected),
            "{out:?}"
        );
        assert!(!stderr.contains("downloading"), "{stderr}");
    };
    let compile = ["-c", "probe.c", "-o", "probe.o"];
    let cc = cross_sysroot::clang::Clang::new(clang.clone()).unwrap();
    let linux = cross_sysroot::Target::parse(target).unwrap();
    if !cc
        .assembler_command(&linux)
        .current_dir(dir)
        .args(compile)
        .status()
        .unwrap()
        .success()
    {
        eprintln!("skipping standalone compile: missing x86-64 backend");
        return;
    }
    for driver in ["cc", "c++"] {
        if driver == "c++" && cc.check_cxx_version(&linux).is_err() {
            continue;
        }
        fs::remove_file(dir.join("probe.o")).unwrap();
        let out = command(driver, target)
            .env("CARGO_PORTABLE_DATA", dir)
            .args(compile)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(dir.join("probe.o").is_file());
        error(command(driver, target).args(compile), "invalid config");
        error(
            command(driver, target).arg("--offline").args(compile),
            "offline;",
        );
    }
    error(
        command("cc", target)
            .env("CARGO_NET_OFFLINE", "true")
            .args(compile),
        "offline;",
    );
    error(
        command("cc", target).args(["--offline", "--", "-c"]),
        "invalid config",
    );
    fs::write(&config, "include=['policy.toml']").unwrap();
    fs::write(
        dir.join(".cargo/policy.toml"),
        "net.offline=true\nbuild.rustc='./selected-rustc'",
    )
    .unwrap();
    for triple in [target, "aarch64-linux-android.28"] {
        error(command("cc", triple).args(compile), "offline;");
    }
    error(
        command("cc", target).args(["--offline", "-print-prog-name=ld"]),
        "selected-rustc",
    );
}

#[test]
fn offline_config_applies_before_header_downloads() {
    let triple = "x86_64-unknown-linux-gnu";
    if !target_installed(triple) {
        return;
    }
    let tmp = TempDir::new("offline-config");
    let dir = tmp.path();
    fs::create_dir(dir.join(".cargo")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "include=['policy.toml']\n").unwrap();
    fs::write(dir.join(".cargo/policy.toml"), "[net]\noffline = true\n").unwrap();
    let command = || {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(dir)
            .env_remove("CARGO_PORTABLE_DATA")
            .env_remove("CARGO_NET_OFFLINE")
            .env("CARGO_PORTABLE_DATA_URL", "http://127.0.0.1:1")
            .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"));
        cmd
    };
    let missing = format!("missing {} offline", cross_sysroot::data::asset("linux"));
    let out = command()
        .args(["prepare", "--target", triple])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains(&missing),
        "{out:?}"
    );

    for config in [
        "net.offline=true",
        ".cargo/config.toml",
        "include=['.cargo/config.toml']",
    ] {
        let out = command()
            .env("CARGO_NET_OFFLINE", "false")
            .env("CARGO_PORTABLE_BINDGEN", "1")
            .args([
                "build",
                "--target",
                triple,
                "--config",
                config,
                "--manifest-path",
            ])
            .arg(hello_manifest())
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&missing),
            "{out:?}"
        );
    }

    // Model a configure script that discards the compiler's stderr.
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname='probe'\nversion='0.1.0'\n[workspace]\n",
    )
    .unwrap();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "").unwrap();
    fs::write(
        dir.join("build.rs"),
        r#"
fn main() {
    let cc = std::env::var("CC_x86_64_unknown_linux_gnu").unwrap();
    let out = std::process::Command::new(cc).args(["-c", "probe.c"]).output().unwrap();
    assert!(out.status.success(), "configure failed");
}
"#,
    )
    .unwrap();
    fs::write(dir.join("probe.c"), "#include <stdio.h>\n").unwrap();
    let out = command()
        .env("CARGO_PORTABLE_BINDGEN", "0")
        .args(["build", "--target", triple])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("configure failed"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&missing) && stderr.contains("cargo portable prepare"),
        "{stderr}"
    );
}

#[test]
fn embedded_headers_control_cold_offline_prepare() {
    for (target, part, header) in [
        ("x86_64-unknown-linux-gnu", "linux", "generic-glibc/stdio.h"),
        ("aarch64-apple-darwin", "darwin", "any-darwin-any/stdio.h"),
    ] {
        if !target_installed(target) {
            continue;
        }
        let tmp = TempDir::new("offline-headers");
        let out = Command::new(cargo_portable_bin())
            .env_remove("CARGO_PORTABLE_DATA")
            .env_remove("CARGO_PORTABLE_DATA_URL")
            .env_remove("CARGO_PORTABLE_DATA_UNVERIFIED")
            .env_remove("SDKROOT")
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
            .args(["prepare", "--offline", "--target", target])
            .output()
            .unwrap();
        if cfg!(feature = "embedded-headers") {
            assert!(out.status.success(), "{out:?}");
            assert!(
                fs::read_dir(tmp.path().join("data"))
                    .unwrap()
                    .any(|entry| { entry.unwrap().path().join("include").join(header).is_file() })
            );
        } else {
            assert!(!out.status.success(), "{out:?}");
            let missing = format!("missing {} offline", cross_sysroot::data::asset(part));
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(&missing),
                "{out:?}"
            );
        }
    }
}

#[cfg(feature = "self-update")]
#[test]
fn self_update_requires_an_official_receipt_for_this_copy() {
    let dir = TempDir::new("update");
    let receipt = dir
        .path()
        .join("cargo-portable/cargo-portable-receipt.json");
    fs::create_dir(receipt.parent().unwrap()).unwrap();
    let name = format!("cargo-portable{}", std::env::consts::EXE_SUFFIX);
    let exe = dir.path().join("bin").join(&name);
    fs::create_dir(exe.parent().unwrap()).unwrap();
    fs::copy(cargo_portable_bin(), &exe).unwrap();
    let check = |args: &[&str], message: &str| {
        let out = Command::new(&exe)
            .args(["portable", "self", "update", "--dry-run"])
            .args(args)
            .env_remove("CARGO_NET_OFFLINE")
            .env("XDG_CONFIG_HOME", dir.path())
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(message),
            "{out:?}"
        );
    };
    check(&["--offline"], "offline mode");
    check(&["--version=data-0.1.0"], "expected a release version");
    check(&[], "use your package manager");
    let mut data = serde_json::json!({
        "install_prefix": dir.path().join("different"), "binaries": [name], "version": "0.0.0",
        "source": {"release_type":"github", "owner":"other", "name":"cargo-portable", "app_name":"cargo-portable"},
        "provider": {"source":"cargo-dist", "version":"0.34.0"}
    });
    fs::write(&receipt, data.to_string()).unwrap();
    check(&[], "not from messense/cargo-portable");
    data["source"]["owner"] = "messense".into();
    fs::write(&receipt, data.to_string()).unwrap();
    check(&["--version", "v0.5.1"], "install receipt is for");
    data["install_prefix"] = serde_json::json!(dir.path());
    fs::write(&receipt, data.to_string()).unwrap();
    check(
        &["--version", env!("CARGO_PKG_VERSION")],
        "receipt version does not match",
    );
    data["version"] = env!("CARGO_PKG_VERSION").into();
    fs::write(&receipt, data.to_string()).unwrap();
    let out = Command::new(&exe)
        .env_remove("CARGO_NET_OFFLINE")
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["self", "update", "--version", env!("CARGO_PKG_VERSION")])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("already up to date"));
    assert_eq!(fs::read_to_string(&receipt).unwrap(), data.to_string());
}

#[test]
fn prepare_requires_consent_before_fetching_a_shared_msvc_sdk() {
    let tmp = TempDir::new("prepare-msvc");
    let sdk = tmp.path().join("msvc-sdk");
    fs::create_dir_all(sdk.join("old-x86_64")).unwrap();
    fs::write(sdk.join("current"), "old").unwrap();
    let consent = "CARGO_PORTABLE_ACCEPT_MSVC_LICENSE";
    let mut cmd = Command::new(cargo_portable_bin());
    cmd.args([
        "portable",
        "prepare",
        "--target",
        "x86_64-unknown-linux-gnu",
        "--target",
        "x86_64-pc-windows-msvc",
        "--target",
        "aarch64-pc-windows-msvc",
    ])
    .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
    .env("CARGO_NET_OFFLINE", "false")
    .env_remove("CARGO_PORTABLE_MSVC_SDK")
    .env_remove(consent)
    // Stop at the catalog request without contacting Microsoft.
    .env("ALL_PROXY", "http://127.0.0.1:1")
    .env("NO_PROXY", "");
    let error = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    for value in [None, Some("false"), Some("typo")] {
        if let Some(value) = value {
            cmd.env(consent, value);
        }
        let err = error(&mut cmd);
        assert!(
            err.contains(consent) && err.contains("fetch-msvc-sdk --arch aarch64"),
            "{err}"
        );
    }
    let err = error(cmd.env(consent, "true"));
    assert!(
        err.contains("fetching MSVC SDK for x86_64,aarch64")
            && err.contains("Visual Studio catalog"),
        "{err}"
    );
    let err = error(cmd.env("CARGO_PORTABLE_MSVC_SDK", tmp.path()));
    assert!(err.contains("is not an MSVC SDK"), "{err}");
    let err = error(cmd.env_remove("CARGO_PORTABLE_MSVC_SDK").arg("--offline"));
    assert!(
        err.contains("fetch-msvc-sdk --arch aarch64") && !err.contains("catalog"),
        "{err}"
    );
}

#[test]
fn offline_sdk_fetches_stop_before_http_and_keep_the_license_prompt() {
    let tmp = TempDir::new("offline-sdk");
    let error = |args: &[&str], value: &str| {
        let out = Command::new(cargo_portable_bin())
            .args(args)
            .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
            .env("CARGO_NET_OFFLINE", value)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "{args:?}");
        assert!(!stderr.contains("cargo-portable: downloading"), "{stderr}");
        stderr
    };
    assert!(error(&["fetch-msvc-sdk"], "true").contains("--accept-license"));
    for command in ["fetch-msvc-sdk", "fetch-macos-sdk"] {
        for value in ["true", "1"] {
            let stderr = error(&[command, "--list"], value);
            assert!(stderr.contains("offline mode"), "{stderr}");
        }
    }
}
