use super::*;

#[test]
fn missing_sdk_never_falls_back_to_host_tools() {
    let dir = TempDir::new("empty sdk");
    for (triple, var, missing) in [
        ("x86_64-unknown-fuchsia", "FUCHSIA_SDK", "libfdio.so"),
        ("armv7-unknown-linux-ohos", "OHOS_NDK_HOME", "clang"),
        ("x86_64-unknown-redox", "REDOX_TOOLCHAIN", "libc.a"),
        ("wasm32-unknown-emscripten", "PATH", "emcc"),
    ] {
        let out = Command::new(cargo_portable_bin())
            .args(["build", "--offline", "--target", triple])
            .env(var, dir.path())
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            err.contains(triple) && err.contains(var) && err.contains(missing),
            "{err}"
        );
    }
}

#[test]
fn local_sdk_links_rust_without_affecting_host_build_scripts() {
    let dir = TempDir::new("sdk build");
    let root = dir.path();
    fs::write(root.join("Cargo.toml"), "[workspace]\n[package]\nname='probe'\nversion='0.1.0'\nedition='2024'\n[[bin]]\nname='probe'\npath='main.rs'\n").unwrap();
    fs::write(
        root.join("build.rs"),
        r#"
        #[cfg(sdk_target)] compile_error!("target flags leaked to host");
        fn main() { println!("cargo:rustc-check-cfg=cfg(sdk_target)"); }
    "#,
    )
    .unwrap();
    fs::write(
        root.join("main.rs"),
        r#"
        #[cfg(not(sdk_target))] compile_error!("lost user rustflags");
        fn main() { println!("hello"); }
    "#,
    )
    .unwrap();
    for (triple, var) in [
        ("aarch64-unknown-fuchsia", "FUCHSIA_SDK"),
        ("x86_64-unknown-fuchsia", "FUCHSIA_SDK"),
        ("armv7-unknown-linux-ohos", "OHOS_NDK_HOME"),
        ("aarch64-unknown-linux-ohos", "OHOS_NDK_HOME"),
        ("x86_64-unknown-linux-ohos", "OHOS_NDK_HOME"),
        ("x86_64-unknown-redox", "REDOX_TOOLCHAIN"),
        ("wasm32-unknown-emscripten", "EMSDK"),
    ] {
        if std::env::var_os(var).is_none() || !target_installed(triple) {
            eprintln!("skipping {triple}: requires {var} and rustup target");
            continue;
        }
        let out = Command::new(cargo_portable_bin())
            .current_dir(root)
            .args([
                "build",
                "--offline",
                "--target",
                triple,
                "--target-dir",
                "out",
                "--config",
            ])
            .arg(format!("target.{triple}.rustflags=['--cfg','sdk_target']"))
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTFLAGS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{triple}: {out:?}");
        let bin = root.join("out").join(triple).join("debug/probe");
        if triple == "wasm32-unknown-emscripten" {
            assert!(bin.with_extension("js").is_file());
            assert!(
                fs::read(bin.with_extension("wasm"))
                    .unwrap()
                    .starts_with(b"\0asm")
            );
        } else {
            let data = fs::read(bin).unwrap();
            let elf = goblin::elf::Elf::parse(&data).unwrap();
            assert_ne!(elf.entry, 0);
            assert_eq!(
                elf.interpreter,
                match triple {
                    "armv7-unknown-linux-ohos" => Some("/lib/ld-musl-arm.so.1"),
                    "aarch64-unknown-linux-ohos" => Some("/lib/ld-musl-aarch64.so.1"),
                    "x86_64-unknown-linux-ohos" => Some("/lib/ld-musl-x86_64.so.1"),
                    "x86_64-unknown-redox" => None,
                    _ => Some("ld.so.1"),
                }
            );
        }
    }
}
