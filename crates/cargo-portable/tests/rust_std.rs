#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn rustup_installs_only_for_the_selected_compiler() {
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("portable-rustup-{}", std::process::id()));
    let root = dir.join("pinned");
    let lib = root.join("lib/rustlib");
    fs::create_dir_all(lib.join("test-host/bin")).unwrap();
    let manifest = lib.join("manifest-rustc-test-host");
    fs::write(&manifest, "file:bin/rustc\n").unwrap();
    fs::create_dir_all(dir.join(".cargo")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "include=['tools.toml']").unwrap();
    fs::write(dir.join(".cargo/tools.toml"), "build.rustc='./compiler'").unwrap();
    fs::write(
        lib.join("multirust-channel-manifest.toml"),
        "[pkg.rust-std.target.wasm32-wasip1]\navailable=true\n",
    )
    .unwrap();
    let script = |file: &str, body: &str| {
        let path = dir.join(file);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(
        "compiler",
        r#"case "$1" in
        -vV) printf 'host: test-host\nrelease: 1.98.0\n';;
        --print=sysroot) echo "$PWD/pinned";;
        *) exit 1;;
    esac"#,
    );
    script("pinned/lib/rustlib/test-host/bin/rust-lld", "exit 0");
    script("rustc", "echo wrong-compiler >&2; exit 1");
    script(
        "rustup",
        r#"test "$RUSTUP_AUTO_INSTALL" = 0
    case "$*" in
        'which --toolchain pinned rustc') echo "$MANAGED/bin/rustc";;
        'target add --toolchain pinned wasm32-wasip1')
            echo "$*" >> installs
            sleep 0.3
            mkdir -p "$MANAGED/lib/rustlib/wasm32-wasip1/lib/self-contained";;
        *) exit 1;;
    esac"#,
    );
    let run = |cmd: &str, offline: bool, managed: &std::path::Path, success: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        command
            .current_dir(&dir)
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .env("MANAGED", managed)
            .env("CARGO_HOME", dir.join("home"))
            .env_remove("CARGO_NET_OFFLINE")
            .env_remove("RUSTC")
            .env_remove("CARGO_BUILD_RUSTC")
            .args([cmd, "--target", "wasm32-wasip1"]);
        if offline {
            command.env("CARGO_NET_OFFLINE", "true");
        }
        if matches!(cmd, "cc" | "c++") {
            command.arg("foo.o");
        }
        let out = command.output().unwrap();
        assert_eq!(out.status.success(), success, "{out:?}");
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    assert!(run("doctor", false, &root, true).contains("Will run `rustup target add"));
    assert!(run("sysroot", true, &root, false).contains("missing offline"));
    assert!(run("sysroot", false, &dir, false).contains("does not match"));
    let tools = dir.join(".cargo/tools.toml");
    fs::write(&tools, "build.rustc='./compiler'\nnet.offline=true").unwrap();
    for cmd in ["cc", "c++"] {
        let error = run(cmd, false, &root, false);
        assert!(error.contains("missing offline"), "{error}");
    }
    fs::create_dir(dir.join("selected")).unwrap();
    fs::copy(dir.join("compiler"), dir.join("selected/rustc")).unwrap();
    fs::write(
        &tools,
        "env.PATH={ value='selected', relative=true, force=true }",
    )
    .unwrap();
    assert!(run("doctor", false, &root, true).contains("Will run `rustup target add"));
    let installs = dir.join("installs");
    assert!(!installs.exists());
    std::thread::scope(|scope| {
        scope.spawn(|| run("sysroot", false, &root, true));
        run("sysroot", false, &root, true);
    });
    run("sysroot", true, &root, true);
    assert_eq!(fs::read_to_string(manifest).unwrap(), "file:bin/rustc\n");
    assert!(!lib.join(".cargo-portable.lock").exists());
    assert_eq!(
        fs::read_to_string(installs).unwrap(),
        "target add --toolchain pinned wasm32-wasip1\n"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn included_config_keeps_source_sysroot_with_global_flags() {
    use cross_sysroot::{Target, VERSION, cache, glibc};
    let triple = "mips-unknown-linux-gnu";
    let dir = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("source std {}", std::process::id()));
    fs::create_dir_all(dir.join(".cargo")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "include=['empty.toml']").unwrap();
    fs::write(dir.join(".cargo/empty.toml"), "").unwrap();
    fs::create_dir_all(dir.join("lib/rustlib/src/rust/library")).unwrap();
    fs::write(dir.join("lib/rustlib/src/rust/library/Cargo.lock"), "").unwrap();
    // Stand in for a nightly with already built std and glibc stubs.
    let vv = "host: test-host\nrelease: 1.100.0-nightly\n";
    let root = dir.join(format!(
        "rust-std/{triple}-{}-v4",
        cache::hash(vv.as_bytes())
    ));
    fs::create_dir_all(&root).unwrap();
    let version = Target::parse(triple).unwrap().glibc().unwrap();
    fs::create_dir_all(dir.join(format!(
        "glibc/{triple}-{version}-{VERSION}-{}",
        cache::hash(glibc::ABILISTS)
    )))
    .unwrap();
    let probe = dir.join("probe");
    fs::write(
        &probe,
        r#"#!/bin/sh
case "$1" in
    -vV) printf '%s' "$VV";;
    --print=sysroot) pwd;;
    --print=target-list) echo mips-unknown-linux-gnu;;
    --version) echo 'clang version 20.1.8';;
    metadata) printf '{"target_directory":"%s/target","workspace_root":"%s"}' "$PWD" "$PWD";;
    check) printf '%s' "$CARGO_ENCODED_RUSTFLAGS";;
    *) exit 1;;
esac"#,
    )
    .unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o755)).unwrap();
    let run = |args: &[&str], key: &str, value: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
            .current_dir(&dir)
            .env("CARGO_PORTABLE_CACHE_DIR", &dir)
            .env("VV", vv)
            .env("RUSTC", &probe)
            .env("CARGO", &probe)
            .env("CLANG", &probe)
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env(key, value)
            .args(args)
            .args(["--offline", "--target", triple])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for (key, value) in [
        ("RUSTFLAGS", "--cfg custom"),
        ("CARGO_ENCODED_RUSTFLAGS", "--cfg\x1fcustom"),
    ] {
        let flags = run(&["check"], key, value);
        assert!(
            flags
                .split('\x1f')
                .any(|arg| arg == format!("--sysroot={}", root.display())),
            "{flags:?}"
        );
        assert!(flags.contains("--cfg\x1fcustom"), "{flags:?}");
    }
    let json = run(&["env", "--json"], "CARGO_BUILD_RUSTFLAGS", "--cfg custom");
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        report["env"]["CARGO_ENCODED_RUSTFLAGS"],
        format!("--cfg\x1fcustom\x1f--sysroot={}", root.display())
    );
    assert!(
        report["env"]
            .get("CARGO_TARGET_MIPS_UNKNOWN_LINUX_GNU_RUSTFLAGS")
            .is_none()
    );
    // The probe deliberately rejects --print=cfg. Global flags mask this table.
    fs::create_dir_all(dir.join("lib/rustlib/wasm32-wasip1/lib/self-contained")).unwrap();
    fs::write(
        dir.join(".cargo/empty.toml"),
        "[target.'cfg(unix)']\nrustflags=['--cfg','masked']",
    )
    .unwrap();
    let flags = run(
        &["check", "--target", "wasm32-wasip1"],
        "RUSTFLAGS",
        "--cfg custom",
    );
    assert!(
        flags.starts_with("--cfg\x1fcustom\x1f--sysroot="),
        "{flags:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}
