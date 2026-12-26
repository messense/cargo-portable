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
        check_difference(&module);
    }
}

fn check_difference(module: &Path) {
    assert!(fs::read(module).unwrap().starts_with(b"\0asm\x01\0\0\0"));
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
        assert!(out.status.success(), "{module:?}: {out:?}");
    }
}

#[cfg(unix)]
#[test]
fn wasm_tool_queries_skip_unusable_candidates() {
    let dir = TempDir::new("wasm-tools");
    let root = dir.path();
    std::os::unix::fs::symlink(root.join("missing"), root.join("llvm-ar-22")).unwrap();
    fs::write(root.join("llvm-ar-21"), "not executable").unwrap();
    let usable = root.join("llvm-ar-20");
    std::os::unix::fs::symlink(cargo_portable_bin(), &usable).unwrap();
    for target in ["wasm32-freestanding", "wasm32-wasip1"] {
        let out = Command::new(cargo_portable_bin())
            .env("PATH", root)
            .args(["cc", "--target", target, "-print-prog-name=ar"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            Path::new(String::from_utf8(out.stdout).unwrap().trim()),
            usable
        );
    }
}

#[test]
fn standalone_freestanding_c() {
    let dir = TempDir::new("wasm cc");
    let root = dir.path();
    let triple = "wasm32-unknown-unknown";
    let Ok(clang) = cross_sysroot::clang::for_triple_driver(triple, None, |_, _| {}) else {
        eprintln!("skipping: no clang");
        return;
    };
    if !clang
        .command()
        .current_dir(root)
        .args(["-target", triple, "-c", "-x", "c", "-", "-o", "empty.o"])
        .output()
        .unwrap()
        .status
        .success()
    {
        eprintln!("skipping: clang lacks wasm32 backend");
        return;
    }
    fs::write(
        root.join("diff.c"),
        r#"
        #include <stdint.h>
        #include <stddef.h>
        #if __STDC_HOSTED__ || !defined(__wasm32__) || defined(__wasi__) || __has_include(<stdio.h>)
        #error expected freestanding wasm32 without libc
        #endif
        int32_t difference(int32_t a, int32_t b) { return a - b; }
    "#,
    )
    .unwrap();
    fs::write(root.join("stdio.h"), "#error host header").unwrap();
    let cc = |target: &str| {
        let mut cmd = Command::new(cargo_portable_bin());
        cmd.current_dir(root)
            .env("CPATH", root)
            .env("C_INCLUDE_PATH", root)
            .args(["cc", "--offline", "--target", target]);
        cmd
    };
    for (mode, file) in [("-E", "diff.i"), ("-S", "diff.s"), ("-c", "diff.o")] {
        let out = cc("wasm32-freestanding")
            .args([mode, "diff.c", "-o", file])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(root.join(file).metadata().unwrap().len() > 0);
    }
    let out = cc(triple)
        .args(["-include", "-Lnot-a-library", "-print-search-dirs"])
        .output()
        .unwrap();
    assert!(
        out.status.success() && !String::from_utf8_lossy(&out.stdout).contains("not-a-library"),
        "{out:?}"
    );
    for (tool, args) in [
        ("ar", &["rcs", "diff.a", "diff.o"][..]),
        ("ranlib", &["diff.a"]),
        ("nm", &["diff.o"]),
    ] {
        let out = cc(triple)
            .arg(format!("-print-prog-name={tool}"))
            .output()
            .unwrap();
        if cross_sysroot::toolchain::which_versioned(&format!("llvm-{tool}")).is_none() {
            assert!(
                !out.status.success()
                    && String::from_utf8_lossy(&out.stderr).contains(&format!("llvm-{tool}")),
                "{out:?}"
            );
            continue;
        }
        assert!(out.status.success(), "{out:?}");
        if tool == "ranlib" && !root.join("diff.a").exists() {
            continue;
        }
        let out = Command::new(String::from_utf8(out.stdout).unwrap().trim())
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        if tool == "nm" {
            assert!(String::from_utf8_lossy(&out.stdout).contains("difference"));
        }
    }
    let out = cc(triple)
        .env("CLANG", root.join("no-clang"))
        .args(["diff.o", "-Wl,--export=difference", "-o", "object.wasm"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    check_difference(&root.join("object.wasm"));
    let out = cc("wasm32-freestanding")
        .args([
            "-O2",
            "diff.c",
            "-nostdlib",
            "-Wl,--no-entry",
            "-Xlinker",
            "--export=difference",
            "-o",
            "source.wasm",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    check_difference(&root.join("source.wasm"));
    fs::write(root.join("empty.c"), "int x;").unwrap();
    let out = cc(triple)
        .args(["-Werror", "-nostdinc", "empty.c", "-r", "-o", "partial.o"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = cc(triple)
        .args(["partial.o", "-o", "empty.wasm"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let out = cc(triple)
        .args(["diff.o", "-Wl,--entry=missing", "-o", "bad.wasm"])
        .output()
        .unwrap();
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("missing"),
        "{out:?}"
    );
    let out = cc(triple)
        .args(["diff.o", "-lc", "-o", "bad.wasm"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
}

#[test]
fn freestanding_c_is_standalone_only() {
    for flags in [["-c", "example.cpp"], ["-xc++", "example.c"]] {
        let out = Command::new(cargo_portable_bin())
            .args(["cc", "--target=wasm32-freestanding"])
            .args(flags)
            .output()
            .unwrap();
        assert!(
            !out.status.success()
                && String::from_utf8_lossy(&out.stderr).contains("only C and assembly"),
            "{out:?}"
        );
    }
    for (command, target) in [
        ("build", "wasm32-freestanding"),
        ("c++", "wasm32-freestanding"),
        ("cc", "wasm32v1-none"),
    ] {
        let out = Command::new(cargo_portable_bin())
            .args([command, "--target", target])
            .output()
            .unwrap();
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("wasm32"),
            "{out:?}"
        );
    }
}

#[test]
fn freestanding_wasm_rejects_other_abis_and_native_options() {
    for args in [
        &["build", "--target=wasm32-unknown-emscripten"][..],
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
