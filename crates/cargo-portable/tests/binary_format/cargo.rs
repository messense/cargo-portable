use super::*;
#[cfg(unix)]
use object::{Architecture, Endianness, Object as _, read::elf::ElfFile64};

#[test]
fn wasi_commands_use_the_expected_binary_format() {
    let tmp = TempDir::new("wasi");
    let module = b"\0asm\x01\0\0\0";
    let component = b"\0asm\x0d\0\x01\0";
    for (triple, header) in [
        ("wasm32-wasip1", module),
        ("wasm32-wasip1-threads", module),
        ("wasm32-wasip2", component),
        ("wasm32-wasip3", component),
    ] {
        if target_installed(triple) {
            let wasm = fs::read(build_hello(triple, tmp.path(), &[])).unwrap();
            assert_eq!(&wasm[..8], header, "{triple}");
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn cargo_runner_executes_run_and_test_and_respects_overrides() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new("runner");
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\n[package]\nname='probe'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nplug={path='plug'}\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("plug/src")).unwrap();
    fs::write(
        dir.join("plug/Cargo.toml"),
        "[package]\nname='plug'\nversion='0.1.0'\nedition='2024'\n[lib]\ncrate-type=['dylib']\n",
    )
    .unwrap();
    fs::write(dir.join("plug/src/lib.rs"), "pub fn answer() -> u32 { 42 }").unwrap();
    fs::write(dir.join("src/main.rs"), r#"
fn main() {
    assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), ["two words", "--runner", "--runtime", ""]);
    std::process::exit(37);
}
#[test] fn selected() {
    assert_eq!(plug::answer(), 42);
    if let Ok(root) = std::env::var("CHECK_CHILD") {
        let child = std::process::Command::new("/bin/sh")
            .args(["-c", "echo $LD_LIBRARY_PATH"]).output().unwrap();
        assert!(child.status.success());
        assert!(!String::from_utf8_lossy(&child.stdout).contains(&root));
    }
}
#[test] fn other() { panic!() }
"#).unwrap();

    // Execute natively through a stand-in so CI needs neither QEMU nor binfmt.
    let shim = dir.join("qemu-x86_64");
    fs::write(
        &shim,
        r#"#!/bin/sh
test "$QEMU_LD_PREFIX/lib64/ld-linux-x86-64.so.2" -ef "${EXPECTED_ROOT:-/}/lib64/ld-linux-x86-64.so.2" || exit 9
echo via-qemu
echo "guest=$QEMU_SET_ENV" >&2
if test -n "$CHECK_CHILD"; then
    paths=${QEMU_SET_ENV#*LD_LIBRARY_PATH=}
    first=${paths%%:*}
    test -d "$first" && test ! -e "$first/libgcc_s.so.1" || exit 10
    case "$paths" in *,*) exit 13;; esac
    test "$QEMU_LD_PREFIX$first/libgcc_s.so.1" -ef "$CHECK_CHILD/lib/x86_64-linux-gnu/libgcc_s.so.1" || exit 11
    test ! -e "$QEMU_LD_PREFIX$first/libz.so.1" || exit 12
    export LD_LIBRARY_PATH="$paths"
fi
exec "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(dir.to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let command = |cmd: &str| {
        let mut c = Command::new(cargo_portable_bin());
        c.current_dir(dir)
            .env("PATH", &path)
            .env_remove("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER")
            .args([
                cmd,
                "--target=x86_64-unknown-linux-gnu.2.17",
                "--runner",
                "qemu",
            ]);
        c
    };
    let missing = command("run")
        .env("CARGO_PORTABLE_CACHE_DIR", dir.join("empty cache"))
        .arg("--offline")
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(
        error.contains("offline")
            && error.contains("--runtime")
            && error.contains("x86_64-unknown-linux-gnu.2.17"),
        "{error}"
    );
    let invalid = command("run").arg("--runtime=src").output().unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("ld-linux-x86-64.so.2"));

    let run = command("run")
        .args([
            "--runtime=/",
            "--config=target.'cfg(windows)'.runner='wine'",
            "--",
            "two words",
            "--runner",
            "--runtime",
            "",
        ])
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(37), "{run:?}");
    assert_eq!(run.stdout, b"via-qemu\n");
    fs::create_dir_all(dir.join("native libs/lib64")).unwrap();
    let root = dir.join("root");
    fs::create_dir_all(root.join("lib64")).unwrap();
    fs::write(root.join("lib64/ld-linux-x86-64.so.2"), "").unwrap();
    for base in ["lib", "usr/lib"] {
        fs::create_dir_all(root.join(base).join("x86_64-linux-gnu")).unwrap();
    }
    for name in ["libgcc_s.so.1", "libz.so.1"] {
        fs::write(root.join("lib/x86_64-linux-gnu").join(name), "").unwrap();
    }
    let test = command("test")
        .env("EXPECTED_ROOT", &root)
        .env("CHECK_CHILD", &root)
        .env_remove("QEMU_UNSET_ENV")
        .env("QEMU_SET_ENV", "FOO=bar")
        .arg("--target-dir=target,comma")
        .args(["--native-prefix", "native libs"])
        .args(["--runtime", "root", "--", "--exact", "selected"])
        .output()
        .unwrap();
    assert!(test.status.success(), "{test:?}");
    let stderr = String::from_utf8_lossy(&test.stderr);
    assert!(
        stderr.lines().any(|line| {
            line.strip_prefix("guest=FOO=bar,LD_LIBRARY_PATH=")
                .and_then(|paths| paths.split(':').nth(1))
                .is_some_and(|path| Path::new(path) == dir.join("native libs/lib64"))
        }),
        "{stderr}"
    );
    let stdout = String::from_utf8_lossy(&test.stdout);
    assert!(
        stdout.contains("via-qemu") && stdout.contains("1 passed"),
        "{stdout}"
    );

    let configured = command("test")
        .env_remove("QEMU_SET_ENV")
        .env_remove("QEMU_UNSET_ENV")
        .args([
            "--runtime=/",
            "--native-prefix=native libs",
            "--config=env.QEMU_SET_ENV='LD_LIBRARY_PATH=/custom'",
            "--",
            "--exact",
            "selected",
        ])
        .output()
        .unwrap();
    assert!(configured.status.success(), "{configured:?}");
    assert!(
        String::from_utf8_lossy(&configured.stderr)
            .lines()
            .any(|line| line == "guest=LD_LIBRARY_PATH=/custom")
    );

    fs::create_dir_all(dir.join("bad,prefix/lib")).unwrap();
    let mut custom = command("test");
    custom
        .args([
            "--runtime=/",
            "--native-prefix=bad,prefix",
            "--",
            "--exact",
            "selected",
        ])
        .env_remove("QEMU_SET_ENV")
        .env_remove("QEMU_UNSET_ENV");
    let invalid = custom.output().unwrap();
    assert!(!invalid.status.success());
    assert!(
        String::from_utf8_lossy(&invalid.stderr)
            .contains("unsupported character in QEMU library path")
    );
    for (set, unset) in [
        ("LD_LIBRARY_PATH=/custom", "OTHER"),
        ("FOO=bar", "LD_LIBRARY_PATH"),
    ] {
        let output = custom
            .env("QEMU_SET_ENV", set)
            .env("QEMU_UNSET_ENV", unset)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line == format!("guest={set}"))
        );
    }

    // A lexical parent of the manifest path need not be an ancestor of the crate.
    fs::write(dir.join("src/pixi.toml"), "").unwrap();
    let missing = command("test")
        .args([
            "--pixi",
            "--manifest-path=src/../Cargo.toml",
            "--runtime=/",
            "--offline",
        ])
        .output()
        .unwrap();
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr)
            .trim_end()
            .ends_with(&format!("no pixi.toml at or above {}", dir.display())),
        "{missing:?}"
    );

    // A detached Pixi prefix need not live under .pixi/envs or have the platform's name.
    fs::write(dir.join("pixi.toml"), "").unwrap();
    fs::write(dir.join("pixi.lock"), "").unwrap();
    let pixi = dir.join("pixi");
    fs::write(&pixi, r#"#!/bin/sh
set -eu
test "$PIXI_OFFLINE" = true
case "$1" in
info) echo '{"environments_info":[{"name":"default","prefix":"host","platforms":[{"name":"host","subdir":"linux-64"},{"name":"arm","subdir":"linux-aarch64"}]},{"name":"deps","prefix":"detached prefix","platforms":[{"name":"x64","subdir":"linux-64"}]}]}' ;;
install)
    case " $* " in *' --locked '*) ;; *) exit 1;; esac
    case " $* " in *' --environment deps '*) ;; *) exit 2;; esac
    case " $* " in *' --platform x64 '*) ;; *) exit 3;; esac
    mkdir -p 'detached prefix/lib' ;;
*) exit 4;;
esac
"#).unwrap();
    fs::set_permissions(&pixi, fs::Permissions::from_mode(0o755)).unwrap();
    let prefix = dir.join("detached prefix");
    let sysroot = prefix.join("x86_64-conda-linux-gnu/sysroot");
    fs::create_dir_all(sysroot.join("lib64")).unwrap();
    fs::create_dir_all(prefix.join("conda-meta")).unwrap();
    fs::create_dir_all(prefix.join("lib")).unwrap();
    fs::write(sysroot.join("lib64/ld-linux-x86-64.so.2"), "").unwrap();
    fs::write(sysroot.join("lib64/libc.so.6"), "").unwrap();
    fs::write(prefix.join("lib/libgcc_s.so.1"), "").unwrap();
    let record = prefix.join("conda-meta/sysroot_linux-64-2.17-build.json");
    let metadata = r#"{"name":"sysroot_linux-64","version":"2.17","files":["x86_64-conda-linux-gnu/sysroot/lib64/libc.so.6"]}"#;
    fs::write(&record, metadata).unwrap();
    let mut discovered = command("test");
    discovered
        .env("PIXI_EXE", &pixi)
        .env("EXPECTED_ROOT", &sysroot)
        .env("CARGO_PORTABLE_CACHE_DIR", dir.join("empty cache"))
        .env_remove("QEMU_SET_ENV")
        .env_remove("QEMU_UNSET_ENV")
        .args(["--pixi", "--offline", "--", "--exact", "selected"]);
    let installed = discovered.output().unwrap();
    assert!(installed.status.success(), "{installed:?}");
    assert!(
        String::from_utf8_lossy(&installed.stderr).contains(&format!(":{}/lib:", prefix.display()))
    );

    // An explicit root still wins over a complete installed sysroot.
    let auto = command("test")
        .env("PIXI_EXE", pixi)
        .env_remove("QEMU_SET_ENV")
        .env_remove("QEMU_UNSET_ENV")
        .args([
            "--pixi",
            "--offline",
            "--runtime=/",
            "--",
            "--exact",
            "selected",
        ])
        .output()
        .unwrap();
    assert!(auto.status.success(), "{auto:?}");
    assert!(
        String::from_utf8_lossy(&auto.stderr)
            .contains(&format!(":{}/detached prefix/lib", dir.display())),
        "{auto:?}"
    );

    // Neither an incompatible nor an incomplete package may mask a cache miss.
    let check_fallback = |cmd: &mut Command| {
        let fallback = cmd.output().unwrap();
        assert!(!fallback.status.success());
        assert!(
            String::from_utf8_lossy(&fallback.stderr)
                .contains("cannot provision QEMU runtime for x86_64-unknown-linux-gnu.2.17"),
            "{fallback:?}"
        );
    };
    fs::write(&record, metadata.replace("2.17", "2.28")).unwrap();
    check_fallback(&mut discovered);
    fs::write(&record, metadata).unwrap();
    fs::remove_file(prefix.join("lib/libgcc_s.so.1")).unwrap();
    check_fallback(&mut discovered);

    let env = command("r")
        .env(
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER",
            "echo from-env",
        )
        .output()
        .unwrap();
    assert!(
        env.status.success() && env.stdout.starts_with(b"from-env "),
        "{env:?}"
    );
    let inline = command("t")
        .args([
            "--config",
            "target.x86_64-unknown-linux-gnu.runner=['echo','inline']",
        ])
        .output()
        .unwrap();
    assert!(
        inline.status.success() && inline.stdout.starts_with(b"inline "),
        "{inline:?}"
    );
    let matching = command("run")
        .args([
            "--config",
            "target.'cfg(all(unix, not(windows)))'.runner=['echo','match']",
        ])
        .output()
        .unwrap();
    assert!(
        matching.status.success() && matching.stdout.starts_with(b"match "),
        "{matching:?}"
    );
    fs::create_dir(dir.join(".cargo")).unwrap();
    fs::write(
        dir.join(".cargo/config.toml"),
        "[target.'cfg(unix)']\nrunner = ['echo', 'configured']\n",
    )
    .unwrap();
    let file = command("run").output().unwrap();
    assert!(
        file.status.success() && file.stdout.starts_with(b"configured "),
        "{file:?}"
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[test]
fn doctests_use_the_pinned_linker_and_invocation_config() {
    let tmp = TempDir::new("doctest");
    let dir = tmp.path();
    fs::create_dir(dir.join(".cargo")).unwrap();
    fs::create_dir_all(dir.join("nested/.cargo")).unwrap();
    fs::create_dir(dir.join("nested/src")).unwrap();
    fs::write(dir.join(".cargo/config.toml"), "include=['release.toml']\n").unwrap();
    fs::write(
        dir.join(".cargo/release.toml"),
        "[build]\nrustflags=['--cfg','production']\nrustdocflags=['--cfg','docs_enabled']\n\
         [target.x86_64-unknown-linux-gnu]\nlinker='unused-linker'\n",
    )
    .unwrap();
    fs::write(
        dir.join("nested/.cargo/config.toml"),
        "[build]\nrustflags=['--cfg','preview']\n",
    )
    .unwrap();
    fs::write(
        dir.join("nested/Cargo.toml"),
        "[workspace]\n[package]\nname='meter'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(dir.join("nested/src/lib.rs"), r#"
#![allow(unexpected_cfgs)]
#[cfg(all(not(doc), any(not(production), not(from_cli), not(from_env), preview)))]
compile_error!("wrong config");
#[cfg(all(doc, not(docs_enabled)))]
compile_error!("lost rustdoc flags");
/// ```
/// std::fs::copy(std::env::current_exe().unwrap(), std::env::var_os("SAVE_TEST").unwrap()).unwrap();
/// ```
pub fn example() {}
"#).unwrap();
    let spec = "x86_64-unknown-linux-gnu.2.17";
    let saved = dir.join("doctest");
    let out = Command::new(cargo_portable_bin())
        .current_dir(dir)
        .args([
            "test",
            "--target",
            spec,
            "--doc",
            "--config",
            "build.rustflags=['--cfg','from_cli']",
            "--manifest-path",
            "nested/Cargo.toml",
        ])
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTDOCFLAGS")
        .env_remove("CARGO_ENCODED_RUSTDOCFLAGS")
        .env("CARGO_BUILD_RUSTFLAGS", "--cfg from_env")
        .env("SAVE_TEST", &saved)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        stderr
            .matches("overriding the configured linker for x86_64-unknown-linux-gnu")
            .count(),
        1,
        "{stderr}"
    );
    let (ok, stdout, stderr) = audit(spec, &saved);
    assert!(ok, "{stdout}{stderr}");
}

#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn host_build_scripts_keep_the_host_linker() {
    // gettid is available to modern hosts, but not in the 2.17 sysroot.
    let glibc = Command::new("getconf")
        .arg("GNU_LIBC_VERSION")
        .output()
        .unwrap();
    if String::from_utf8_lossy(&glibc.stdout).trim() < "glibc 2.30" {
        return;
    }
    let tmp = TempDir::new("host-linker");
    let dir = tmp.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\n[package]\nname='host-linker'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(
        dir.join("build.rs"),
        r#"
        unsafe extern "C" { fn gettid() -> i32; }
        fn main() {
            assert!(unsafe { gettid() } > 0);
        }
    "#,
    )
    .unwrap();
    let arm = "aarch64-unknown-linux-gnu";
    for args in [
        &["build", "--config", "net.offline=true"][..],
        &["test", "--no-run", "--target", arm],
    ] {
        if args.contains(&arm) && !target_installed(arm) {
            continue;
        }
        let out = Command::new(cargo_portable_bin())
            .current_dir(dir)
            .args(args)
            .args(["--target", "x86_64-unknown-linux-gnu.2.17"])
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTDOCFLAGS")
            .env_remove("CARGO_ENCODED_RUSTDOCFLAGS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
}

#[test]
fn multi_target_build_keys_script_outputs_by_linker() {
    let arm = "aarch64-unknown-linux-gnu";
    let x86 = "x86_64-unknown-linux-gnu";
    if !target_installed(arm) || !target_installed(x86) {
        return;
    }
    let dir = TempDir::new("multi-pin");
    if dir.path().as_os_str().as_encoded_bytes().contains(&b' ') {
        return; // Target rustflags cannot encode this linker path.
    }
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::create_dir(dir.path().join(".cargo")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\n[package]\nname='pins'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    fs::write(
        dir.path().join(".cargo/config.toml"),
        "[build]\nrustflags=['--cfg','fallback']\n[target.aarch64-unknown-linux-gnu]\nrustflags=['--cfg','arm_only']\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("src/main.rs"),
        r#"#[cfg(target_arch="aarch64")]
           const _: () = assert!(cfg!(arm_only) && cfg!(extra) && !cfg!(fallback));
           #[cfg(target_arch="x86_64")]
           const _: () = assert!(cfg!(fallback) && !cfg!(arm_only) && !cfg!(extra));
           fn main() {}"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("build.rs"),
        "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }",
    )
    .unwrap();
    let build = |pin: &str| {
        let out = Command::new(cargo_portable_bin())
            .current_dir(dir.path())
            .args(["build", "--message-format=json", "--target", x86])
            .arg(format!("--target={arm}.{pin}"))
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("CARGO_BUILD_RUSTFLAGS")
            .env_remove("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_BUILD_DIR")
            .env(
                "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
                "--cfg extra",
            )
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let messages: Vec<serde_json::Value> = serde_json::Deserializer::from_slice(&out.stdout)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let script_dir = |triple: &str| {
            messages
                .iter()
                .filter_map(|m| m["out_dir"].as_str())
                .map(PathBuf::from)
                .find(|p| p.iter().any(|part| part == triple))
                .unwrap()
        };
        (script_dir(arm), script_dir(x86))
    };
    let old = build("2.34");
    let new = build("2.17");
    assert_ne!(old.0, new.0);
    assert_eq!(old.1, new.1);
    assert_eq!(old, build("2.34"));
}

#[cfg(unix)]
#[test]
fn nested_workspace_cross_build_uses_target_headers_and_prefixed_compiler() {
    use std::os::unix::fs::PermissionsExt;

    let triple = "aarch64-unknown-linux-gnu";
    let target = cargo_portable::Target::parse(triple).unwrap();
    if !target_installed(triple)
        || cargo_portable::Toolchain::detect().unwrap().host == triple
        || cross_sysroot::clang::find(&target).is_err()
    {
        return;
    }
    let tmp = TempDir::new("nested");
    let shadow_bin = tmp.path().join("shadow-bin");
    fs::create_dir_all(&shadow_bin).unwrap();
    let shadow_gcc = shadow_bin.join(format!("{triple}-gcc"));
    fs::write(
        &shadow_gcc,
        "#!/bin/sh\necho \"shadowed cross-gcc ran\" >&2\nexit 42\n",
    )
    .unwrap();
    fs::set_permissions(&shadow_gcc, fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![shadow_bin];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    let path_env = std::env::join_paths(paths).unwrap();
    // The outer project's lockfile says nothing about this first build.
    fs::write(tmp.path().join("Cargo.lock"), "version = 4\n").unwrap();
    let dir = tmp.path().join("inner");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\n[package]\nname='inner'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    fs::write(
        dir.join("probe.c"),
        "#include <features.h>\n_Static_assert(__GLIBC_MINOR__ == 17, \"wrong glibc\");\n",
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        r#"
        fn main() {
            std::env::var("BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu").unwrap();
            // Like configure --host=$TARGET, look up the compiler by name.
            // Like CMake, repeat the include path when linking objects.
            assert!(std::process::Command::new("sh")
                .args(["-ec", "
                    $TARGET-gcc -isystem/usr/include -c probe.c -o probe.o
                    $TARGET-gcc -isystem /usr/include -idirafter src -shared probe.o -o probe.so
                "])
                .status().unwrap().success());
        }
    "#,
    )
    .unwrap();
    let out = Command::new(cargo_portable_bin())
        .args([
            "portable",
            "build",
            "--target",
            &format!("{triple}.2.17"),
            "--manifest-path",
        ])
        .arg(dir.join("Cargo.toml"))
        .env("PATH", &path_env)
        .env("CARGO_TARGET_DIR", tmp.path().join("target"))
        .env_remove("CARGO_PORTABLE_BINDGEN")
        .env_remove("BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_gnu")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = fs::read(dir.join("probe.o")).unwrap();
    let elf = ElfFile64::<Endianness>::parse(&*bytes).unwrap();
    assert_eq!(elf.architecture(), Architecture::Aarch64);
}
