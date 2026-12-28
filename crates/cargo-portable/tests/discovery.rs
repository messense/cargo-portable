use std::process::Command;

fn portable() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
    cmd.arg("portable");
    cmd
}

#[test]
fn linked_sbom_requires_one_final_checksum_even_when_the_digest_matches() {
    use cargo_portable::cross_sysroot::data::hex_sha256;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("image");
    std::fs::write(&image, b"image").unwrap();
    let coverage = json!({"name":"cargo-portable:coverage", "value":"linked-runtime-sections"});
    let mut report = json!({"metadata": {
        "component":{"hashes":[{"alg":"SHA-256", "content":hex_sha256(b"image")}]},
        "properties":[coverage]
    }});
    for valid in [true, false] {
        // The second digest covers the first checksum, so checking only the
        // final property would accept both reports.
        let digest = hex_sha256(&serde_json::to_vec(&report).unwrap());
        report["metadata"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"cargo-portable:report_sha256", "value":digest}));
        let bytes = serde_json::to_vec(&report).unwrap();
        std::fs::write(dir.path().join("image.cdx.json"), &bytes).unwrap();
        let out = portable()
            .args(["sbom", "--artifact"])
            .arg(&image)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), valid, "{out:?}");
        assert_eq!(out.stdout, if valid { bytes } else { vec![] });
    }
}

#[test]
fn runtime_sbom_requires_verified_inputs_and_reports_archive_members() {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("empty cache");
    let target = "x86_64-unknown-linux-gnu.2.28";
    let export = || {
        portable()
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .args(["sbom", "--runtime", "--target", target])
            .output()
            .unwrap()
    };
    let cold = export();
    assert!(!cold.status.success() && cold.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&cold.stderr).contains("cargo portable prepare"),
        "{cold:?}"
    );
    assert!(!cache.exists());
    if cargo_portable::Toolchain::detect()
        .unwrap()
        .check_target_installed("x86_64-unknown-linux-gnu")
        .is_err()
    {
        return;
    }
    let prepared = portable()
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["sysroot", "--offline", "--target", target])
        .output()
        .unwrap();
    assert!(prepared.status.success(), "{prepared:?}");
    let root = std::path::PathBuf::from(String::from_utf8(prepared.stdout).unwrap().trim());
    let out = export();
    assert!(out.status.success(), "{out:?}");
    let bom: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(bom["bomFormat"], "CycloneDX");
    assert_eq!(bom["specVersion"], "1.6");
    assert_eq!(bom["metadata"]["lifecycles"][0]["phase"], "pre-build");
    assert!(bom.get("dependencies").is_none());
    let files = bom["components"].as_array().unwrap();
    let file = |name: &str| files.iter().find(|f| f["name"] == name).unwrap();
    assert_eq!(file("sysroot/libc.so")["scope"], "excluded");
    let archive = file("sysroot/libc_nonshared.a");
    let path = root.join("libc_nonshared.a");
    assert_eq!(
        archive["hashes"][0]["content"],
        cargo_portable::cross_sysroot::data::hex_sha256(&std::fs::read(&path).unwrap())
    );
    assert_eq!(archive["components"][0]["licenses"][0]["expression"], "MIT");
    // Member ordinals enter SBOM identities, so rustc completion order must not leak through.
    let members = archive["components"].as_array().unwrap();
    assert!(members.len() > 1);
    assert!(
        members
            .iter()
            .map(|m| m["name"].as_str().unwrap())
            .is_sorted()
    );
    assert_eq!(out.stdout, export().stdout);
    std::fs::write(path, b"changed").unwrap();
    let changed = export();
    assert!(!changed.status.success() && changed.stdout.is_empty());
}

#[test]
fn musl_sbom_without_cached_evidence_leaves_licenses_unresolved() {
    use cross_sysroot::{Target, Toolchain};
    let target = Target::parse("x86_64-unknown-linux-musl").unwrap();
    let probe = Toolchain::probe_read_only().unwrap();
    if probe
        .toolchain()
        .check_target_installed(&target.triple)
        .is_err()
    {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("cache");
    let prepared = portable()
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["sysroot", "--offline", "--target", &target.triple])
        .output()
        .unwrap();
    assert!(prepared.status.success(), "{prepared:?}");
    let out = portable()
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["sbom", "--runtime", "--target", &target.triple])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let bom: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let libc = bom["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "self-contained/libc.a")
        .unwrap();
    assert!(libc.get("licenses").is_none());
    let strict = portable()
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .args(["sbom", "--runtime", "--strict", "--target", &target.triple])
        .output()
        .unwrap();
    assert!(!strict.status.success() && strict.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&strict.stderr);
    assert!(stderr.contains("inventory gap: Rust musl"), "{stderr}");
    assert!(!cache.join("provenance").exists());
}

#[test]
fn discovery_help_and_invalid_arguments() {
    let out = portable()
        .args(["doctor", "--json", "--target=invalid"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        serde_json::json!({"ok":false,"checks":[{"target":"invalid","level":"blocker",
            "check":"target","message":"unsupported target `invalid`; see `cargo portable targets`"}]})
    );
    for cmd in ["doctor", "targets"] {
        let help = portable().args([cmd, "--help"]).output().unwrap();
        assert!(help.status.success());
        assert_eq!(
            help.stdout,
            portable().args(["help", cmd]).output().unwrap().stdout
        );
        assert!(
            !portable()
                .args([cmd, "--unknown"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    for args in [
        &[][..],
        &["--target"],
        &["--target="],
        &["--target=wasm32-wasip1", "--target=wasm32-wasip2"],
        &["--target=wasm32-wasip1", "--manifest-path=Cargo.toml"],
        &["--target=wasm32-wasip1", "--project", "--native-prefix="],
    ] {
        assert!(
            !portable()
                .arg("doctor")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

#[test]
fn doctor_checks_build_deployment_versions_and_reports_invalid_apple_env_as_json() {
    let mac = "MACOSX_DEPLOYMENT_TARGET";
    for (target, env, blocker) in [
        ("x86_64-unknown-freebsd.12.4", None, true),
        ("x86_64-unknown-freebsd.13", None, true),
        ("x86_64-unknown-freebsd.14", None, false),
        ("x86_64-unknown-openbsd.7.9", None, false),
        ("x86_64-unknown-openbsd.7.7", None, true),
        ("aarch64-apple-darwin", Some((mac, "15.300")), true),
        ("aarch64-apple-darwin", Some((mac, "15")), false),
        ("aarch64-apple-darwin", Some((mac, "10.15")), false),
        ("aarch64-apple-darwin.13.0.1", Some((mac, "bad")), false),
        (
            "aarch64-apple-ios",
            Some(("IPHONEOS_DEPLOYMENT_TARGET", "bad")),
            true,
        ),
    ] {
        let out = portable()
            .args(["doctor", "--json", "--target", target])
            .envs(env)
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let checks = report["checks"].as_array().unwrap();
        let failed = checks.iter().any(|row| {
            row["level"] == "blocker" && (row["check"] == "baseline" || row["check"] == "target")
        });
        assert_eq!(failed, blocker, "{report}");
        if env == Some((mac, "15")) {
            assert!(
                checks
                    .iter()
                    .any(|row| row["message"] == "Deployment baseline: macOS 15"),
                "{report}"
            );
        }
        assert_eq!(report["ok"], out.status.success());
    }
}

#[test]
fn rust_only_targets_check_rust_without_exporting_native_tools() {
    for target in [
        "wasm32-unknown-unknown",
        "wasm32v1-none",
        "x86_64-fortanix-unknown-sgx",
        "aarch64-apple-ios.15.0",
    ] {
        let out = portable()
            .args(["doctor", "--target", target, "--json"])
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let checks = report["checks"].as_array().unwrap();
        assert!(
            checks
                .iter()
                .any(|c| c["target"] == target && c["check"] == "rust-std"),
            "{report}"
        );
        assert!(
            !checks
                .iter()
                .any(|c| c["check"] == "clang" || c["check"] == "sdk")
        );
        for command in ["env", "sysroot", "cc", "c++"] {
            if matches!(command, "cc" | "c++")
                && (cargo_portable::ios::matches_spec(target) || target == "wasm32-unknown-unknown")
            {
                assert!(checks.iter().any(|row| {
                    row["message"]
                        .as_str()
                        .is_some_and(|s| s.contains("standalone cc") && s.contains(command))
                }));
                continue;
            }
            let out = portable()
                .args([command, "--target", target])
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty());
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("Rust only"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn android_backend_selection_never_falls_back() {
    for (backend, target, expected) in [
        (None, "aarch64-linux-android.21", "ANDROID_NDK_HOME"),
        (Some("ndk"), "i686-linux-android.24", "ANDROID_NDK_HOME"),
        (
            None,
            "riscv64-linux-android.38",
            "outside portable range 35..=37",
        ),
        (
            Some("ndk"),
            "riscv64-linux-android.35",
            "requires CARGO_PORTABLE_ANDROID_BACKEND=portable",
        ),
        (
            Some("portable"),
            "x86_64-linux-android.38",
            "outside portable range",
        ),
        (
            Some("auto"),
            "aarch64-linux-android.24",
            "invalid CARGO_PORTABLE_ANDROID_BACKEND",
        ),
    ] {
        let mut cmd = portable();
        cmd.env_remove("ANDROID_NDK_HOME")
            .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
            .env_remove("CARGO_PORTABLE_ANDROID_SYSROOT");
        if let Some(name) = backend {
            cmd.env("CARGO_PORTABLE_ANDROID_BACKEND", name);
        }
        let out = cmd
            .args(["doctor", "--json", "--target", target])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let report = String::from_utf8(out.stdout).unwrap();
        assert!(report.contains(expected), "{report}");
    }
}

#[test]
fn mingw_doctor_checks_offline_sources_without_preparing_imports() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let archive = dir.path().join("local.tar.xz");
    let command = |target: &str| {
        let mut cmd = portable();
        cmd.current_dir(dir.path())
            .args(["doctor", "--json", "--target", target])
            .env("CARGO_PORTABLE_CACHE_DIR", &cache)
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("CARGO_PORTABLE_RUST_MINGW")
            .env_remove("CARGO_PORTABLE_I686_RUST_STD");
        cmd
    };
    let check = |cmd: &mut Command, level: &str, expected: &str| {
        let out = cmd.output().unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(
            report["checks"].as_array().unwrap().iter().any(|row| {
                row["check"] == "sdk"
                    && row["level"] == level
                    && row["message"].as_str().unwrap().contains(expected)
            }),
            "{report}"
        );
        assert!(!cache.exists());
    };
    let mut cmd = command("i686-pc-windows-gnu");
    check(&mut cmd, "blocker", "missing offline");
    cmd.env("CARGO_PORTABLE_RUST_MINGW", &archive);
    check(&mut cmd, "blocker", "not a file");
    std::fs::write(&archive, []).unwrap();
    check(&mut cmd, "blocker", "CARGO_PORTABLE_I686_RUST_STD");
    check(
        cmd.env("CARGO_PORTABLE_I686_RUST_STD", &archive),
        "ok",
        "locally",
    );
    let mut llvm = command("i686-pc-windows-gnullvm");
    check(&mut llvm, "blocker", "missing i686 UCRT libraries offline");
    check(
        llvm.env("CARGO_NET_OFFLINE", "1"),
        "blocker",
        "missing i686 UCRT libraries offline",
    );
    for value in ["false", "TRUE", " Yes "] {
        check(llvm.env("CARGO_NET_OFFLINE", value), "info", "LLVM-MinGW");
    }
}

#[test]
fn arm64ec_doctor_distinguishes_native_and_ec_imports() {
    let sdk = tempfile::tempdir().unwrap();
    let target = cargo_portable::Target::parse("arm64ec-pc-windows-msvc").unwrap();
    std::fs::create_dir_all(sdk.path().join("crt/include")).unwrap();
    for dir in cross_sysroot::msvc_sdk::lib_dirs(sdk.path(), &target).unwrap() {
        std::fs::create_dir_all(dir).unwrap();
    }
    let dir = sdk.path().join("sdk/lib/ucrt/aarch64");
    std::fs::write(
        dir.join("ucrt.def"),
        "LIBRARY ucrtbase.dll\nEXPORTS\nstrlen\n",
    )
    .unwrap();
    let tc = cargo_portable::Toolchain::detect().unwrap();
    for (machine, warn) in [("arm64", true), ("arm64ec", false)] {
        let out = tc
            .lld("link")
            .current_dir(&dir)
            .args([
                "/lib",
                &format!("/machine:{machine}"),
                "/def:ucrt.def",
                "/out:ucrt.lib",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let out = portable()
            .args(["doctor", "--json", "--target", &target.triple])
            .env("CARGO_PORTABLE_MSVC_SDK", sdk.path())
            .output()
            .unwrap();
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let checks = report["checks"].as_array().unwrap();
        assert!(
            checks
                .iter()
                .any(|row| row["check"] == "sdk" && row["level"] == "ok"),
            "{report}"
        );
        assert_eq!(
            checks
                .iter()
                .any(|row| row["check"] == "ucrt" && row["level"] == "warning"),
            warn,
            "{report}"
        );
    }
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn android_ndk_uses_cxx_driver_for_object_links() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("source.properties"), "Pkg.Revision = 28.0").unwrap();
    fs::create_dir(root.join("meta")).unwrap();
    fs::write(root.join("meta/platforms.json"), r#"{"min":21,"max":35}"#).unwrap();
    let host = if cfg!(target_os = "macos") {
        "darwin-x86_64"
    } else {
        "linux-x86_64"
    };
    let tools = root.join("toolchains/llvm/prebuilt").join(host);
    fs::create_dir_all(tools.join("sysroot/usr/include")).unwrap();
    fs::write(tools.join("sysroot/usr/include/jni.h"), []).unwrap();
    fs::create_dir(tools.join("bin")).unwrap();
    for name in ["llvm-ar", "llvm-ranlib"] {
        fs::write(tools.join("bin").join(name), []).unwrap();
    }
    let clang = tools.join("bin/clang");
    fs::write(&clang, "#!/bin/sh\necho 'Android clang version 20'\n").unwrap();
    fs::set_permissions(&clang, fs::Permissions::from_mode(0o755)).unwrap();
    let out = portable()
        .env("ANDROID_NDK_HOME", root)
        .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
        .args(["doctor", "--json", "--target", "aarch64-linux-android.21"])
        .output()
        .unwrap();
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains("Android clang version 20"), "{report}");
    assert!(report.contains("Android NDK C/C++"), "{report}");
    fs::write(&clang, "#!/bin/sh\necho \"$@\"\n").unwrap();
    for driver in ["cc", "c++"] {
        let out = portable()
            .env("ANDROID_NDK_HOME", root)
            .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
            .args([driver, "--target", "aarch64-linux-android.21", "hello.o"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let args = String::from_utf8(out.stdout).unwrap();
        assert!(args.contains("--target=aarch64-linux-android21"), "{args}");
        assert_eq!(args.contains("--driver-mode=g++"), driver == "c++");
    }
}

#[test]
fn android_doctor_checks_distribution_without_filling_the_cache() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let cache = dir.join("cache");
    let mut cmd = portable();
    cmd.args(["doctor", "--json", "--target", "armv7-linux-androideabi.21"])
        .env("CARGO_PORTABLE_ANDROID_BACKEND", "portable")
        .env("CARGO_PORTABLE_CACHE_DIR", &cache)
        .env_remove("CARGO_PORTABLE_ANDROID_SYSROOT")
        .env_remove("CARGO_PORTABLE_DATA")
        .env_remove("CARGO_NET_OFFLINE");
    let check = |cmd: &mut Command, expected: &str| {
        let out = cmd.output().unwrap();
        let report = String::from_utf8(out.stdout).unwrap();
        assert!(report.contains(expected), "{report}");
        assert!(!report.contains("no C++"), "{report}");
        assert!(!cache.exists());
    };
    check(&mut cmd, "will download on first use");
    check(
        cmd.env("CARGO_NET_OFFLINE", "true"),
        "missing cross-sysroot-android-20261223.tar.xz offline",
    );
    std::fs::write(dir.join("cross-sysroot-android-20261223.tar.xz"), "invalid").unwrap();
    check(
        cmd.env("CARGO_PORTABLE_DATA", dir)
            .env("CARGO_PORTABLE_DATA_UNVERIFIED", "1"),
        "has sha256",
    );
    check(
        cmd.env("CARGO_PORTABLE_ANDROID_SYSROOT", dir),
        "incomplete portable Android sysroot",
    );
}

#[test]
fn catalog_survives_missing_compiler() {
    let out = portable()
        .args(["targets", "--json"])
        .env("RUSTC", "missing/rustc")
        .env_remove("MACOSX_DEPLOYMENT_TARGET")
        .output()
        .unwrap();
    assert!(out.status.success());
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(rows.iter().all(|r| r.get("installed").unwrap().is_null()));
    let row = |name: &str| rows.iter().find(|r| r["target"] == name).unwrap();
    assert_eq!(
        row("wasm32-wasip3")["mappings"][0]["clang"],
        "wasm32-wasip3"
    );
    assert_eq!(
        row("wasm32-unknown-unknown")["mappings"][0]["clang"],
        "wasm32-unknown-unknown"
    );
    for triple in ["wasm32v1-none", "x86_64-fortanix-unknown-sgx"] {
        assert_eq!(
            row(triple),
            &serde_json::json!({"target":triple,"installed":null,
            "mappings":[{"rust":triple,"clang":null,"baseline":null}]})
        );
    }
    for (triple, clang, baseline) in [
        (
            "aarch64-unknown-illumos",
            "aarch64-unknown-solaris2.11",
            "Braich 151059",
        ),
        (
            "riscv32gc-unknown-linux-gnu",
            "riscv32-unknown-linux-gnu",
            "glibc 2.33",
        ),
        (
            "mipsisa32r6el-unknown-linux-gnu",
            "mipsel-unknown-linux-gnu",
            "glibc 2.23",
        ),
        (
            "mipsisa64r6-unknown-linux-gnuabi64",
            "mips64-unknown-linux-gnuabi64",
            "glibc 2.23",
        ),
        (
            "riscv64-linux-android.35",
            "riscv64-linux-android35",
            "Android API 35",
        ),
    ] {
        let mapping = &row(triple)["mappings"][0];
        assert_eq!(mapping["clang"], clang);
        assert_eq!(mapping["baseline"], baseline);
    }
    for (triple, baseline) in [
        ("riscv64gc-unknown-linux-gnu", "glibc 2.29"),
        ("riscv64a23-unknown-linux-gnu", "glibc 2.39"),
    ] {
        let mapping = &row(triple)["mappings"][0];
        assert_eq!(mapping["clang"], "riscv64-unknown-linux-gnu");
        assert_eq!(mapping["baseline"], baseline);
    }
    for triple in [
        "arm-linux-androideabi",
        "armv7-linux-androideabi",
        "thumbv7neon-linux-androideabi",
    ] {
        let arm = &row(&format!("{triple}.21"))["mappings"][0];
        assert_eq!(arm["rust"], triple);
        assert_eq!(arm["clang"], "armv7a-linux-androideabi21");
        assert_eq!(arm["baseline"], "Android API 21");
    }
    assert_eq!(
        row("loongarch64-unknown-linux-gnu")["mappings"][0]["baseline"],
        "glibc 2.36"
    );
    assert_eq!(
        row("universal2-apple-darwin")["mappings"],
        serde_json::json!([
            {"rust":"aarch64-apple-darwin","clang":"arm64-apple-macosx11.0","baseline":"macOS 11.0"},
            {"rust":"x86_64-apple-darwin","clang":"x86_64-apple-macosx10.12","baseline":"macOS 10.12"}
        ])
    );
    for (rust, clang) in [
        ("riscv64gc", "riscv64"),
        ("loongarch64", "loongarch64"),
        ("powerpc64", "powerpc64"),
    ] {
        assert_eq!(
            row(&format!("{rust}-unknown-linux-musl"))["mappings"][0]["clang"],
            format!("{clang}-unknown-linux-musl")
        );
    }
}

#[cfg(unix)]
#[test]
fn checks_selected_toolchain_without_preparing_a_build() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let rustlib = dir.join("lib/rustlib");
    fs::create_dir_all(rustlib.join("test-host/bin")).unwrap();
    fs::create_dir_all(rustlib.join("aarch64-unknown-linux-gnu/lib")).unwrap();
    fs::create_dir_all(rustlib.join("aarch64-apple-darwin/lib")).unwrap();
    let rustc = dir.join("rustc");
    fs::write(
        &rustc,
        r#"#!/bin/sh
test "$RUSTUP_AUTO_INSTALL" = 0 || exit 1
case "$1" in
  -vV) printf 'host: test-host\nrelease: 1.98.0\nLLVM version: 22.1.8\n';;
  --print=sysroot) pwd;;
  --print=target-list) printf 'mips-unknown-linux-gnu\ni586-unknown-linux-musl\nriscv64-linux-android\n';;
  *) exit 1;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&rustc, fs::Permissions::from_mode(0o755)).unwrap();
    let lld = rustlib.join("test-host/bin/rust-lld");
    fs::write(&lld, "#!/bin/sh\ntest \"$*\" = '-flavor gnu --version'\n").unwrap();
    fs::set_permissions(&lld, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str], success: bool| {
        let out = portable()
            .current_dir(dir)
            .args(args)
            .env("RUSTC", &rustc)
            .env("CLANG", dir.join("missing-clang"))
            .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"))
            .env_remove("CARGO_NET_OFFLINE")
            .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
            .env_remove("CARGO_PORTABLE_ANDROID_SYSROOT")
            .env_remove("CARGO_PORTABLE_DATA")
            .env_remove("CARGO_PORTABLE_RUST_MINGW")
            .env_remove("CARGO_PORTABLE_MSVC_SDK")
            .env_remove("SDKROOT")
            .env_remove("MACOSX_DEPLOYMENT_TARGET")
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(&run(&["targets", "--json"], true)).unwrap();
    let installed = |s: &str| {
        rows.iter().find(|r| r["target"] == s).unwrap()["installed"]
            .as_bool()
            .unwrap()
    };
    assert!(installed("aarch64-apple-darwin"));
    assert!(!installed("universal2-apple-darwin"));
    let good = run(
        &["doctor", "--target", "aarch64-unknown-linux-gnu.2.28"],
        true,
    );
    assert!(good.contains("glibc 2.28") && good.contains("[optional]") && good.contains("CLANG"));
    let c_only = dir.join("c-only-clang");
    fs::write(&c_only, "#!/bin/sh\necho 'clang version 20.1.8'\n").unwrap();
    fs::set_permissions(&c_only, fs::Permissions::from_mode(0o755)).unwrap();
    for target in ["x86_64-unknown-illumos", "x86_64-pc-solaris"] {
        fs::create_dir_all(rustlib.join(target).join("lib")).unwrap();
        let out = portable()
            .current_dir(dir)
            .args(["doctor", "--target", target, "--json"])
            .env("RUSTC", &rustc)
            .env("CLANG", &c_only)
            .env_remove("CARGO_PORTABLE_GXX")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains("C++ is not supported") && !text.contains("C/C++:"),
            "{text}"
        );
    }
    for (target, expected) in [
        ("powerpc64-unknown-linux-gnu", "requires mold"),
        ("sparc64-unknown-linux-gnu", "requires mold"),
        ("sparc64-unknown-netbsd", "requires mold"),
        ("sparc64-unknown-openbsd", "requires mold"),
        ("sparcv9-sun-solaris", "requires mold"),
        ("sparc-unknown-linux-gnu", "requires GNU ld"),
    ] {
        let out = portable()
            .current_dir(dir)
            .args(["build", "--audit", "--target", target])
            .env("PATH", dir)
            .env("RUSTC", &rustc)
            .env("CARGO", dir.join("missing-cargo"))
            .env_remove("CLANG")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(expected),
            "{target}: {out:?}"
        );
    }
    let mut paths = portable();
    paths
        .current_dir(dir)
        .args(["doctor", "--json", "--target=aarch64-unknown-linux-gnu"])
        .env("RUSTC", &rustc)
        .env("CLANG", dir.join("missing-clang"))
        .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"))
        .env("CMAKE_LIBRARY_PATH", "")
        .env("HOST_PKG_CONFIG_PATH", "/host");
    let variables = [
        "CPATH",
        "C_INCLUDE_PATH",
        "CPLUS_INCLUDE_PATH",
        "OBJC_INCLUDE_PATH",
        "LIBRARY_PATH",
        "COMPILER_PATH",
        "GCC_EXEC_PREFIX",
        "CMAKE_INCLUDE_PATH",
        "PKG_CONFIG_PATH",
        "PKG_CONFIG_LIBDIR",
        "PKG_CONFIG_SYSROOT_DIR",
        "CMAKE_PREFIX_PATH",
    ];
    for key in variables {
        paths
            .env(key, "/host")
            .env_remove(format!("{key}_aarch64_unknown_linux_gnu"))
            .env_remove(format!("{key}_aarch64-unknown-linux-gnu"))
            .env_remove(format!("TARGET_{key}"));
    }
    let warnings = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["ok"], true);
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["check"] == "host-search-path")
            .map(|r| {
                assert_eq!(r["level"], "warning");
                r["message"].as_str().unwrap().to_owned()
            })
            .collect::<Vec<_>>()
    };
    let ambient = warnings(&mut paths);
    for key in variables {
        assert!(
            ambient.iter().any(|m| m.contains(&format!("unset {key} "))),
            "{key}: {ambient:?}"
        );
    }
    assert!(!ambient.iter().any(|m| m.contains("CMAKE_LIBRARY_PATH")));
    let scoped = warnings(
        paths
            .env("PKG_CONFIG_PATH_aarch64_unknown_linux_gnu", "")
            .env("PKG_CONFIG_LIBDIR_aarch64-unknown-linux-gnu", "/target")
            .env("TARGET_PKG_CONFIG_SYSROOT_DIR", "/target")
            .env("TARGET_CMAKE_PREFIX_PATH", "/target")
            .env("TARGET_CPATH", "/target"),
    );
    assert!(scoped.iter().any(|m| m.starts_with("CPATH ")));
    assert!(
        !scoped
            .iter()
            .any(|m| m.starts_with("PKG_CONFIG_") || m.starts_with("CMAKE_PREFIX_PATH"))
    );
    #[cfg(all(
        feature = "embedded-clang",
        any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))
    ))]
    {
        let clang = dir.join("clang");
        fs::write(
            &clang,
            "#!/bin/sh\necho 'clang version 20.1.8 (fallback)'\n",
        )
        .unwrap();
        fs::set_permissions(&clang, fs::Permissions::from_mode(0o755)).unwrap();
        // A second probe via PATH would inspect the wrong LLVM version.
        fs::create_dir_all(dir.join(".cargo")).unwrap();
        fs::write(dir.join(".cargo/config.toml"), "build.rustc='./rustc'").unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(&clang, bin.join("clang")).unwrap();
        fs::copy(&clang, bin.join("rustc")).unwrap();
        let mut cmd = portable();
        cmd.current_dir(dir)
            .env("PATH", &bin)
            .env_remove("RUSTC")
            .env_remove("CARGO_BUILD_RUSTC")
            .env_remove("CLANG")
            .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"));
        let out = cmd
            .args(["doctor", "--target=aarch64-unknown-linux-gnu"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("(fallback)"));
        let warning = text
            .lines()
            .find_map(|line| line.strip_prefix("[warning] embedded clang unavailable: "))
            .unwrap();
        assert!(warning.contains("LLVM 23.1") && warning.contains("LLVM 22.1.8"));
        let out = cmd.env("CLANG", &clang).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("embedded clang"));
        cmd.env_remove("CLANG");
        let compatible = fs::read_to_string(&rustc)
            .unwrap()
            .replace("22.1.8", "23.1.5");
        fs::write(&rustc, compatible).unwrap();
        let library = if cfg!(target_os = "macos") {
            "libLLVM.dylib"
        } else {
            "libLLVM.so.23.1-rust-test"
        };
        fs::write(dir.join("lib").join(library), []).unwrap();
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("embedded clang 23 (archive checked, driver not run)"),
            "{text}"
        );
        assert!(text.contains("C++ pack: libcxx"));
        fs::remove_file(dir.join("lib").join(library)).unwrap();
        let out = cmd.arg("--json").output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(json["ok"], true);
        assert!(json["checks"].as_array().unwrap().iter().any(|row| {
            row["check"] == "clang"
                && row["level"] == "warning"
                && row["message"]
                    .as_str()
                    .unwrap()
                    .contains("embedded clang unavailable")
        }));
        assert!(!dir.join("cache").exists());
    }
    let old = run(
        &["doctor", "--target=aarch64-unknown-linux-gnu.2.16"],
        false,
    );
    assert!(old.contains("[blocker]") && old.contains("2.17"));
    let json: serde_json::Value = serde_json::from_str(&run(
        &[
            "doctor",
            "--target=aarch64-unknown-linux-gnu.2.16",
            "--json",
        ],
        false,
    ))
    .unwrap();
    assert_eq!(json["ok"], false);
    assert!(json["checks"].as_array().unwrap().iter().any(|row| {
        row["check"] == "baseline"
            && row["level"] == "blocker"
            && row["target"] == "aarch64-unknown-linux-gnu.2.16"
    }));
    let advisory = run(
        &[
            "doctor",
            "--target=aarch64-unknown-linux-gnu",
            "--project",
            "--manifest-path=missing.toml",
        ],
        true,
    );
    assert!(advisory.contains("[warning]") && advisory.contains("cargo metadata"));
    let windows = run(&["doctor", "--target=i686-pc-windows-msvc"], false);
    assert!(windows.contains("rustup target add i686-pc-windows-msvc"));
    assert!(windows.contains("fetch-msvc-sdk --arch i686"));
    let mac = run(&["doctor", "--target=universal2-apple-darwin"], false);
    assert!(mac.contains("macOS 11.0") && mac.contains("rustup target add x86_64-apple-darwin"));
    fs::write(
        rustlib.join("multirust-channel-manifest.toml"),
        "[pkg.rust-std.target.i586-unknown-linux-musl]\navailable = true\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join(".cargo")).unwrap();
    let config = dir.join(".cargo/config.toml");
    fs::write(&config, "[net]\noffline = true\n").unwrap();
    assert!(
        run(&["doctor", "--target=i586-unknown-linux-musl"], false).contains("missing offline")
    );
    fs::create_dir_all(rustlib.join("x86_64-pc-windows-gnu/lib")).unwrap();
    let mingw = ["doctor", "--target=x86_64-pc-windows-gnu"];
    assert!(run(&mingw, false).contains("rust-mingw for x86_64-pc-windows-gnu is missing offline"));
    assert!(!dir.join("cache").exists());
    fs::create_dir_all(dir.join(format!(
        "cache/mingw/x86_64-pc-windows-gnu-1.98.0-{}",
        cross_sysroot::VERSION
    )))
    .unwrap();
    assert!(run(&mingw, true).contains("cached"));
    fs::remove_dir_all(dir.join("cache")).unwrap();
    fs::remove_file(config).unwrap();
    fs::create_dir_all(rustlib.join("wasm32-unknown-unknown/lib")).unwrap();
    assert_eq!(
        run(
            &[
                "prepare",
                "--offline",
                "--target=wasm32-unknown-unknown",
                "--offline"
            ],
            true
        )
        .trim(),
        "prepared wasm32-unknown-unknown"
    );
    let mips = &["doctor", "--target=mips-unknown-linux-gnu"];
    assert!(run(mips, false).contains("build-std requires nightly"));
    let nightly = fs::read_to_string(&rustc)
        .unwrap()
        .replace("1.98.0", "1.98.0-nightly");
    fs::write(&rustc, nightly).unwrap();
    assert!(run(mips, false).contains("rustup component add rust-src"));
    fs::create_dir_all(rustlib.join("src/rust/library")).unwrap();
    fs::write(rustlib.join("src/rust/library/Cargo.lock"), "").unwrap();
    assert!(run(mips, true).contains("using nightly build-std"));
    assert!(
        run(&["doctor", "--target=riscv64-linux-android.35"], true)
            .contains("using nightly build-std")
    );
    assert!(
        run(&["doctor", "--target=i586-unknown-linux-musl"], false)
            .contains("rustup target add i586-unknown-linux-musl")
    );
    assert!(
        run(&["doctor", "--target=riscv32gc-unknown-linux-gnu"], false)
            .contains("does not recognize")
    );
    assert!(!dir.join("cache").exists() && !dir.join("target").exists());
    fs::write(dir.join("cache"), "not a directory").unwrap();
    fs::remove_file(lld).unwrap();
    let broken = run(&["doctor", "--target=aarch64-unknown-linux-gnu"], false);
    assert!(broken.contains("cannot run rust-lld") && broken.contains("CARGO_PORTABLE_CACHE_DIR"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn project_diagnoses_native_inputs_without_building() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for name in ["app", "pkg-config", "bindgen"] {
        let root = dir.join(name);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "").unwrap();
        let deps = if name == "app" {
            r#"[build-dependencies]
pkg-config = { path = "../pkg-config" }
bindgen = { path = "../bindgen" }
"#
        } else {
            ""
        };
        fs::write(
            root.join("Cargo.toml"),
            format!("[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2024'\n{deps}"),
        )
        .unwrap();
    }
    fs::write(
        dir.join("app/build.rs"),
        "compile_error!(\"must not run\");",
    )
    .unwrap();
    assert!(
        Command::new(env!("CARGO"))
            .current_dir(dir.join("app"))
            .args(["generate-lockfile", "--offline"])
            .status()
            .unwrap()
            .success()
    );
    fs::create_dir_all(dir.join("prefix/include")).unwrap();
    fs::create_dir_all(dir.join("prefix/lib64/pkgconfig")).unwrap();
    let lib = dir.join("prefix/lib64/libdemo.so.1");
    fs::write(dir.join("demo.c"), "int value(void) { return 1; }").unwrap();
    assert!(
        Command::new("cc")
            .current_dir(dir)
            .args(["-shared", "-nostdlib", "-fPIC", "demo.c", "-o"])
            .arg(&lib)
            .status()
            .unwrap()
            .success()
    );
    let run = |bad: bool| {
        let mut cmd = portable();
        cmd.current_dir(dir)
            .args([
                "doctor",
                "--target=x86_64-unknown-linux-gnu.2.17",
                "--project",
                "--manifest-path",
                "app/Cargo.toml",
                "--native-prefix=prefix",
                "--json",
            ])
            .env("PKG_CONFIG_x86_64-unknown-linux-gnu", "/bin/true")
            .env("PKG_CONFIG_SYSROOT_DIR_x86_64-unknown-linux-gnu", "/")
            .env("PKG_CONFIG_PATH_x86_64-unknown-linux-gnu", "")
            .env(
                "PKG_CONFIG_LIBDIR_x86_64-unknown-linux-gnu",
                if bad {
                    "missing"
                } else {
                    "prefix/lib64/pkgconfig"
                },
            )
            .env_remove("LIBCLANG_PATH");
        if bad {
            cmd.env("LIBCLANG_PATH", "missing");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(json["ok"], true);
        json["checks"].as_array().unwrap().clone()
    };
    fs::write(dir.join("prefix/lib64/pkgconfig/demo.pc"), "Name: demo\n").unwrap();
    let clean = run(false);
    assert!(
        clean.iter().all(|row| row["level"] != "warning"),
        "{clean:?}"
    );
    for check in ["pkg-config", "bindgen", "native-prefix"] {
        assert!(clean.iter().any(|row| row["check"] == check));
    }
    let mut data = fs::read(&lib).unwrap();
    data[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    fs::write(&lib, data).unwrap();
    let broken = run(true);
    for expected in ["aarch64", "PKG_CONFIG_LIBDIR", "LIBCLANG_PATH"] {
        assert!(
            broken.iter().any(|row| row["level"] == "warning"
                && row["message"].as_str().unwrap().contains(expected)),
            "{broken:?}"
        );
    }
    assert!(!dir.join("app/target").exists());
}
