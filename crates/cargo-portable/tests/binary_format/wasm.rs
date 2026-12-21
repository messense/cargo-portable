use super::*;

#[test]
fn freestanding_wasm() {
    let dir = TempDir::new("wasm");
    let root = dir.path();
    fs::write(
        root.join("Cargo.toml"),
        r#"
        [package]
        name = "probe"
        version = "0.1.0"
        edition = "2024"
        [lib]
        path = "lib.rs"
        crate-type = ["cdylib"]
    "#,
    )
    .unwrap();
    fs::write(
        root.join("lib.rs"),
        r#"
        #![cfg_attr(target_os = "none", no_std)]
        #[cfg(target_os = "none")]
        #[panic_handler]
        fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }

        #[unsafe(no_mangle)]
        pub extern "C" fn difference(x: i32, y: i32) -> i32 { x - y }
    "#,
    )
    .unwrap();
    for triple in ["wasm32-unknown-unknown", "wasm32v1-none"] {
        if !target_installed(triple) {
            eprintln!("skipping {triple}: target not installed");
            continue;
        }
        let out = Command::new(cargo_portable_bin())
            .current_dir(root)
            .env("CLANG", root.join("no-clang"))
            .args([
                "build",
                "--offline",
                "--target",
                triple,
                "--target-dir",
                "out",
            ])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let module = root.join("out").join(triple).join("debug/probe.wasm");
        assert!(fs::read(&module).unwrap().starts_with(b"\0asm\x01\0\0\0"));
        if cross_sysroot::toolchain::which("node").is_some() {
            let out = Command::new("node")
                .arg("-e")
                .arg(
                    r#"
                const assert = require('node:assert/strict');
                const m = new WebAssembly.Module(require('node:fs').readFileSync(process.argv[1]));
                assert.deepEqual(WebAssembly.Module.imports(m), []);
                assert.equal(new WebAssembly.Instance(m).exports.difference(3, 10), -7);
            "#,
                )
                .arg(module)
                .output()
                .unwrap();
            assert!(out.status.success(), "{triple}: {out:?}");
        }
    }
}

#[test]
fn freestanding_wasm_rejects_other_abis_and_native_options() {
    for args in [
        &[
            "build",
            "--target=wasm32-unknown-emscripten",
            "--target=wasm32v1-none",
        ][..],
        &["build", "--target=wasm32v1-none.1"],
        &["build", "--target=wasm32v1-none", "--target=wasm32-wasip1"],
        &[
            "build",
            "--target=wasm32-unknown-unknown",
            "--native-prefix=foo",
        ],
        &["build", "--target=wasm32v1-none", "--audit"],
        &[
            "run",
            "--target=wasm32-unknown-unknown",
            "--runner=wasmtime",
        ],
    ] {
        let out = Command::new(cargo_portable_bin())
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("freestanding WebAssembly")
                || err.contains("unsupported target")
                || err.contains("version suffix"),
            "{args:?}: {err}"
        );
    }
}
