#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::process::Command;

#[test]
fn standalone_linker_recovers_from_damaged_rustc_metadata() {
    let tc = cross_sysroot::Toolchain::detect().unwrap();
    if !tc
        .sysroot
        .join("lib/rustlib/multirust-channel-manifest.toml")
        .is_file()
        || !tc
            .sysroot
            .parent()
            .is_some_and(|p| p.ends_with("toolchains"))
    {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut cc = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
    cc.env_clear()
        .env("RUSTUP_HOME", tc.sysroot.ancestors().nth(2).unwrap())
        .env("RUSTC", tc.sysroot.join("bin/rustc"))
        .env("CARGO_PORTABLE_CACHE_DIR", tmp.path())
        .args([
            "cc",
            "--offline",
            "-target",
            "aarch64-macos",
            "-print-prog-name=ld",
        ]);
    let first = cc.output().unwrap();
    assert!(first.status.success(), "{first:?}");
    let metadata = fs::read_dir(tmp.path().join("rustc"))
        .unwrap()
        .map(|e| e.unwrap().path().join("metadata.json"))
        .find(|p| p.is_file())
        .unwrap();
    let original = fs::read(&metadata).unwrap();
    fs::write(&metadata, "truncated").unwrap();
    let recovered = cc.output().unwrap();
    assert!(recovered.status.success(), "{recovered:?}");
    assert_eq!(first.stdout, recovered.stdout);
    assert_eq!(fs::read(metadata).unwrap(), original);
}

#[test]
fn standalone_linker_tracks_rustup_and_custom_compiler_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut cc = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
    cc.current_dir(root)
        .env_remove("LD_LIBRARY_PATH")
        .env_remove("DYLD_FALLBACK_LIBRARY_PATH")
        .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"))
        .args([
            "cc",
            "--offline",
            "-target",
            "aarch64-macos",
            "-print-prog-name=ld",
        ]);
    let first = cc.output().unwrap();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(cc.output().unwrap().stdout, first.stdout);
    // A stale probe must not hide an unavailable override, even when the
    // rustup proxy and working directory are unchanged.
    if let Some(rustup) = cross_sysroot::toolchain::which("rustup")
        && let Ok(manager) = rustup.metadata()
        && let Ok(proxy) = rustup.with_file_name("rustc").metadata()
        && (manager.dev(), manager.ino()) == (proxy.dev(), proxy.ino())
    {
        cc.env(
            "RUSTC",
            std::path::absolute(rustup.with_file_name("rustc")).unwrap(),
        );
        let out = cc.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        // Adding a project override after warming the default must still
        // reach rustup. An explicit toolchain takes precedence over that file.
        cc.env_remove("RUSTUP_TOOLCHAIN");
        let default = cc.output().unwrap();
        if default.status.success() {
            fs::write(root.join("rust-toolchain.toml"), "[invalid").unwrap();
            let invalid = cc.output().unwrap();
            assert!(!invalid.status.success(), "{invalid:?}");
        }
        cc.env("RUSTUP_TOOLCHAIN", "missing-portable-test-toolchain");
        let out = cc.output().unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("missing-portable-test-toolchain"),
            "{out:?}"
        );
        cc.env_remove("RUSTUP_TOOLCHAIN");
    }
    // A multicall launcher may choose a different rustc than rustup does.
    let launcher = root.join("bin/rustc");
    fs::create_dir(launcher.parent().unwrap()).unwrap();
    fs::write(
        &launcher,
        r#"#!/bin/sh
case $1 in
    which) touch "$ROOT.called";;
    -vV) printf 'host: example-host\nrelease: 1.90.0\n';;
    --print=sysroot) echo "$ROOT";;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    fs::hard_link(&launcher, launcher.with_file_name("rustup")).unwrap();
    cc.env("CARGO_HOME", root);
    for name in ["one", "two"] {
        let dir = root.join(name);
        let out = cc
            .env("RUSTC", &launcher)
            .env("ROOT", &dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(!dir.with_extension("called").exists());
        assert!(
            std::path::Path::new(String::from_utf8(out.stdout).unwrap().trim()).starts_with(dir)
        );
    }
}

#[test]
fn standalone_build_std_inherits_project_offline_policy_outside_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let project = root.join("project");
    fs::create_dir_all(project.join(".cargo")).unwrap();
    fs::create_dir_all(project.join("bin")).unwrap();
    fs::create_dir_all(project.join("lib/rustlib/src/rust/library")).unwrap();
    fs::write(project.join("lib/rustlib/src/rust/library/Cargo.lock"), "").unwrap();
    fs::write(
        project.join(".cargo/config.toml"),
        "net.offline=true\nbuild.rustc='./bin/rustc'",
    )
    .unwrap();
    for (tool, script) in [
        (
            "rustc",
            r#"case "$1" in
            -vV) printf 'host: test-host\nrelease: 1.99.0-nightly\n';;
            --print=sysroot) pwd;;
            --print=target-list) echo x86_64-unknown-openbsd;;
            *) exit 1;;
        esac"#,
        ),
        ("cargo", r#"echo "offline=$CARGO_NET_OFFLINE" >&2; exit 1"#),
    ] {
        let exe = project.join("bin").join(tool);
        fs::write(&exe, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for setting in [None, Some("false")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        cmd.current_dir(&project)
            .env_clear()
            .env("CARGO_PORTABLE_CACHE_DIR", root.join("cache"));
        if let Some(value) = setting {
            cmd.env("CARGO_NET_OFFLINE", value);
        }
        let out = cmd
            .args(["cc", "-target", "x86_64-openbsd", "input.o"])
            .output()
            .unwrap();
        let expected = format!("offline={}", setting.unwrap_or("true"));
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(&expected),
            "{out:?}"
        );
    }
}

#[test]
#[cfg(all(
    feature = "embedded-clang",
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu"))
))]
fn standalone_sysroot_embedded_clang_uses_project_rustc() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("lib/rustlib/aarch64-unknown-linux-ohos/lib")).unwrap();
    fs::create_dir(dir.join("parts")).unwrap();
    fs::write(dir.join("parts/ohos"), []).unwrap();
    fs::create_dir(dir.join(".cargo")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "build.rustc='./selected'").unwrap();
    let exe = dir.join("selected");
    fs::write(
        &exe,
        r#"#!/bin/sh
case "$1" in
    -vV) printf 'host: test-host\nrelease: 1.99.0\nLLVM version: 19.1.7\n';;
    --print=sysroot) pwd;;
    *) exit 1;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
    // No system fallback. OpenHarmony needs Clang during sysroot setup,
    // before the compiler driver can supply its initial Rust probe.
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-portable"))
        .current_dir(dir)
        .env_clear()
        .env("PATH", dir)
        .env("CARGO_PORTABLE_CACHE_DIR", dir.join("cache"))
        .env("CARGO_PORTABLE_DATA", dir)
        .args(["cc", "-target", "aarch64-linux-ohos", "input.o"])
        .output()
        .unwrap();
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("selected rustc uses LLVM 19.1.7"),
        "{out:?}"
    );
}

#[test]
fn standalone_offline_links_only_require_target_std_for_runtime_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let lib = dir.join("lib/rustlib");
    fs::create_dir_all(lib.join("test-host/bin")).unwrap();
    let targets = [
        "wasm32-wasip1",
        "aarch64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "aarch64-pc-windows-msvc",
        "aarch64-linux-android",
        "riscv64-linux-android",
    ];
    fs::write(
        lib.join("multirust-channel-manifest.toml"),
        targets
            .map(|t| format!("[pkg.rust-std.target.{t}]\navailable=true\n"))
            .concat(),
    )
    .unwrap();
    let compiler = dir.join("rustc");
    fs::write(
        &compiler,
        r#"#!/bin/sh
case "$1" in
    -vV) printf 'host: test-host\nrelease: 1.98.0\n';;
    --print=sysroot) pwd;;
    *) exit 1;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
    let tc = cross_sysroot::Toolchain::detect().unwrap();
    std::os::unix::fs::symlink(tc.rust_lld(), lib.join("test-host/bin/rust-lld")).unwrap();
    let driver = |cmd: &str, target: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cargo-portable"));
        c.current_dir(&dir)
            .env("RUSTC", &compiler)
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("ANDROID_NDK_HOME")
            .env_remove("SDKROOT")
            .env_remove("CARGO_PORTABLE_ANDROID_BACKEND")
            .env("CARGO_PORTABLE_MSVC_SDK", dir.join("missing-sdk"))
            .args([cmd, "--target", target]);
        c
    };
    let fails = |c: &mut Command, expected: &str| {
        let out = c.arg("input.o").output().unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{c:?}: {out:?}"
        );
    };
    fails(
        &mut driver("cc", "aarch64-pc-windows-msvc"),
        "not an MSVC SDK",
    );
    fails(
        &mut driver("cc", "aarch64-linux-android.28"),
        "ANDROID_NDK_HOME",
    );
    fails(
        driver("cc", "aarch64-linux-android.28").env("CARGO_PORTABLE_ANDROID_BACKEND", "portable"),
        "missing offline",
    );
    fails(
        &mut driver("cc", "riscv64-linux-android.35"),
        "missing offline",
    );
    fs::write(dir.join("main.c"), "int main(void) { return 0; }").unwrap();
    let compile_object = |triple: &str| {
        let target = cross_sysroot::Target::parse(triple).unwrap();
        let Ok(cc) = cross_sysroot::clang::find(&target) else {
            return false;
        };
        cc.assembler_command(&target)
            .current_dir(&dir)
            .args(["-c", "main.c", "-o", "input.o"])
            .status()
            .unwrap()
            .success()
    };
    let link = |c: &mut Command, input: &str| {
        let out = c.args([input, "-o", "output"]).output().unwrap();
        assert!(out.status.success(), "{c:?}: {out:?}");
        fs::remove_file(dir.join("output")).unwrap();
    };
    for triple in ["wasm32-wasip1", "aarch64-unknown-linux-gnu"] {
        fails(&mut driver("cc", triple), "missing offline");
        fails(driver("cc", triple).args(["-MT", "-r"]), "missing offline");
        fails(
            driver("cc", triple).args(["-r", "-Wl,-lc"]),
            "missing offline",
        );
        if !compile_object(triple) {
            eprintln!("skipping {triple}: unsupported clang backend");
            continue;
        }
        link(driver("cc", triple).arg("-r"), "input.o");
        link(driver("c++", triple).arg("-Wl,--relocatable"), "input.o");
        if triple == "wasm32-wasip1" {
            for flag in ["-nostartfiles", "-nodefaultlibs"] {
                fails(driver("cc", triple).arg(flag), "missing offline");
            }
            fails(
                driver("cc", triple).args(["-nostdlib", "-lc"]),
                "missing offline",
            );
            link(
                driver("cc", triple).args(["-nostdlib", "-Wl,--no-entry"]),
                "input.o",
            );
            link(
                driver("c++", triple).args(["-nostartfiles", "-nodefaultlibs", "-Wl,--no-entry"]),
                "input.o",
            );
            continue;
        }
        link(
            driver("cc", triple).args(["-r", "-Wl,--defsym,bar=1,-m,aarch64linux"]),
            "input.o",
        );
        // Reuse the AArch64 object. Android compiler discovery in the parent
        // would look for an NDK instead of using the child's portable backend.
        let mut android = driver("cc", "aarch64-linux-android.28");
        android
            .env("CARGO_PORTABLE_ANDROID_BACKEND", "portable")
            .arg("-r");
        link(&mut android, "input.o");

        // Only headers are usable. No startup file or library may enter this link.
        let root = dir.join("android");
        let lib = root.join("usr/lib/aarch64-linux-android");
        fs::create_dir_all(lib.join("28")).unwrap();
        fs::create_dir_all(root.join("usr/include/android")).unwrap();
        for name in [
            "android-v1",
            "usr/include/jni.h",
            "usr/include/android/log.h",
        ] {
            fs::write(root.join(name), "").unwrap();
        }
        fs::write(lib.join("libunwind.a"), "unused").unwrap();
        for name in [
            "crtbegin_so.o",
            "crtend_so.o",
            "crtbegin_dynamic.o",
            "crtend_android.o",
            "libc.so",
            "libdl.so",
            "libm.so",
            "liblog.so",
        ] {
            fs::write(lib.join("28").join(name), "unused").unwrap();
        }
        fs::write(
            dir.join("android.c"),
            "#include <android/log.h>\nint value;",
        )
        .unwrap();
        link(
            driver("cc", "aarch64-linux-android.28")
                .env("CARGO_PORTABLE_ANDROID_BACKEND", "portable")
                .env("CARGO_PORTABLE_ANDROID_SYSROOT", root)
                .arg("-r"),
            "android.c",
        );
    }
    if std::env::var_os("CARGO_PORTABLE_DATA").is_some() && compile_object("aarch64-apple-darwin") {
        link(&mut driver("c++", "aarch64-apple-darwin"), "input.o");
    } else {
        eprintln!("skipping macOS C++ link: missing packs or clang backend");
    }
}

#[test]
fn rustup_installs_only_for_the_selected_compiler() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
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
}

#[test]
fn included_config_keeps_source_sysroot_with_global_flags() {
    use cross_sysroot::{VERSION, cache};
    let triple = "mips-unknown-linux-musl";
    let temp = tempfile::Builder::new()
        .prefix("source std ")
        .tempdir()
        .unwrap();
    let dir = temp.path().canonicalize().unwrap();
    fs::create_dir_all(dir.join(".cargo")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "include=['empty.toml']").unwrap();
    fs::write(dir.join(".cargo/empty.toml"), "").unwrap();
    fs::create_dir_all(dir.join("lib/rustlib/src/rust/library")).unwrap();
    fs::write(dir.join("lib/rustlib/src/rust/library/Cargo.lock"), "").unwrap();
    // A source-built musl sysroot needs no private ABI data in its cache key.
    let release = "1.100.0-nightly";
    let vv = format!("host: test-host\nrelease: {release}\n");
    let root = dir.join(format!(
        "rust-std/{triple}-{}-v5",
        cache::hash(vv.as_bytes())
    ));
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(dir.join(format!("musl/{triple}-source-{release}-{VERSION}"))).unwrap();
    let probe = dir.join("probe");
    fs::write(
        &probe,
        r#"#!/bin/sh
case "$1" in
    -vV) printf '%s' "$VV";;
    --print=sysroot) pwd;;
    --print=target-list) echo "$TRIPLE";;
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
            .env("VV", &vv)
            .env("TRIPLE", triple)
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
            .get("CARGO_TARGET_MIPS_UNKNOWN_LINUX_MUSL_RUSTFLAGS")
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
}
