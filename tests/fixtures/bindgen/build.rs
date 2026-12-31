use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=src/helper.c");

    cc::Build::new()
        .file("src/helper.c")
        .compile("bindgen_helper");

    let mut builder = bindgen::Builder::default();
    if env::var_os("EXPECT_BUNDLED_LIBCLANG").is_some() {
        // Intrinsics depend on the driver's exact builtin header version.
        builder = builder.header_contents(
            "builtins.h",
            r#"
            #include <stdlib.h>
            #if defined(__x86_64__)
            #include <immintrin.h>
            #elif defined(__aarch64__)
            #include <arm_neon.h>
            #endif
        "#,
        );
    }
    let bindings = builder
        .header("wrapper.h")
        .allowlist_type("BindgenPair")
        .allowlist_type("HeaderProbe")
        .allowlist_function("header_probe_size")
        .allowlist_function("bindgen_sum")
        .allowlist_function("bindgen_ptr_size")
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("bindgen failed to generate bindings");

    // A system installation on a release runner must not mask a broken bundle.
    println!("cargo:rerun-if-env-changed=EXPECT_BUNDLED_LIBCLANG");
    if env::var_os("EXPECT_BUNDLED_LIBCLANG").is_some() {
        let dir = PathBuf::from(env::var_os("LIBCLANG_PATH").expect("automatic LIBCLANG_PATH"));
        let loaded = clang_sys::get_library().expect("bindgen loaded libclang");
        assert_eq!(
            loaded.path().parent().unwrap().canonicalize().unwrap(),
            dir.canonicalize().unwrap()
        );
    }

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    bindings
        .write_to_file(out.join("bindings.rs"))
        .expect("failed to write bindings.rs");
}
