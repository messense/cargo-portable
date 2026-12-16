use std::process::Command;

fn portable() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
    cmd.arg("portable");
    cmd
}

#[test]
fn discovery_help_and_invalid_arguments() {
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
fn catalog_survives_missing_compiler() {
    let out = portable()
        .args(["targets", "--json"])
        .env("RUSTC", "missing/rustc")
        .output()
        .unwrap();
    assert!(out.status.success());
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert!(rows.iter().all(|r| r.get("installed").unwrap().is_null()));
    let row = |name: &str| rows.iter().find(|r| r["target"] == name).unwrap();
    assert_eq!(
        row("riscv64gc-unknown-linux-gnu")["mappings"][0]["clang"],
        "riscv64-unknown-linux-gnu"
    );
    assert_eq!(
        row("loongarch64-unknown-linux-gnu")["mappings"][0]["baseline"],
        "glibc 2.36"
    );
    assert_eq!(
        row("universal2-apple-darwin")["mappings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        !rows
            .iter()
            .any(|r| r["target"] == "riscv64gc-unknown-linux-musl")
    );
}

#[cfg(unix)]
#[test]
fn checks_selected_toolchain_without_preparing_a_build() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("portable-doctor-{}", std::process::id()));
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
  -vV) printf 'host: test-host\nrelease: 1.99.0\n';;
  --print=sysroot) pwd;;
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
            .current_dir(&dir)
            .args(args)
            .env("RUSTC", &rustc)
            .env("CLANG", dir.join("missing-clang"))
            .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"))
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
    let old = run(
        &["doctor", "--target=aarch64-unknown-linux-gnu.2.16"],
        false,
    );
    assert!(old.contains("[blocker]") && old.contains("2.17"));
    let windows = run(&["doctor", "--target=i686-pc-windows-msvc"], false);
    assert!(windows.contains("rustup target add i686-pc-windows-msvc"));
    assert!(windows.contains("fetch-msvc-sdk --arch i686"));
    let mac = run(&["doctor", "--target=universal2-apple-darwin"], false);
    assert!(mac.contains("macOS 11.0") && mac.contains("rustup target add x86_64-apple-darwin"));
    assert!(!dir.join("cache").exists() && !dir.join("target").exists());
    fs::write(dir.join("cache"), "not a directory").unwrap();
    fs::remove_file(lld).unwrap();
    let broken = run(&["doctor", "--target=aarch64-unknown-linux-gnu"], false);
    assert!(broken.contains("cannot run rust-lld") && broken.contains("CARGO_PORTABLE_CACHE_DIR"));
    fs::remove_dir_all(dir).unwrap();
}
